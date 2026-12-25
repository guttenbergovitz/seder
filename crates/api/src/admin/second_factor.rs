//! Second factor for password sign-in, and its controls on the account page (ADR 0087).
//!
//! A password-verified account with a confirmed TOTP secret gets a short-lived challenge
//! cookie instead of a session. The challenge completes with a six-digit code or a recovery
//! code. Failed attempts share the sign-in rate limiter.

use super::{
    alert, auth, csrf_valid, document, escape_html, header, internal_error, labelled_field,
    session_cookie, theme_toggle, ui, AppState, AuthenticatedSession, ButtonVariant, Deserialize,
    Extension, Form, HeaderMap, HeaderValue, Html, Icon, IntoResponse, LoginRateLimiter, Redirect,
    Response, StatusCode,
};
use crate::totp;
use std::error::Error;
use std::fmt::Write as _;

const CHALLENGE_COOKIE: &str = "seder_login_challenge";
const CHALLENGE_TTL_SECS: i64 = 300;
const CHALLENGE_PATH: &str = "/admin/login/totp";

#[derive(Deserialize)]
pub(super) struct ChallengeForm {
    code: String,
}

#[derive(Deserialize)]
pub(super) struct CodeForm {
    csrf_token: String,
    code: String,
}

#[derive(Deserialize)]
pub(super) struct DisableForm {
    csrf_token: String,
    current_password: String,
    code: String,
}

#[derive(Deserialize)]
pub(super) struct CsrfForm {
    csrf_token: String,
}

/// True when the account has a confirmed TOTP secret.
pub(super) async fn requires_second_factor(
    repository: &dyn storage::IdentityRepository,
    user_id: &str,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    Ok(repository
        .get_totp(user_id)
        .await?
        .is_some_and(|record| record.confirmed))
}

/// Ends a password-only step with a redirect to the challenge page.
pub(super) async fn begin_challenge(
    state: &AppState,
    user_id: &str,
) -> Result<Response, Box<dyn Error + Send + Sync>> {
    let token = auth::random_hex(32)?;
    let now = auth::now_unix();
    state
        .service
        .identity()
        .create_login_challenge(&auth::hash_token(&token), user_id, now + CHALLENGE_TTL_SECS)
        .await?;
    let mut response = Redirect::to(CHALLENGE_PATH).into_response();
    let cookie = challenge_cookie(&token, state.secure_cookie);
    response
        .headers_mut()
        .insert(header::SET_COOKIE, HeaderValue::from_str(&cookie)?);
    Ok(response)
}

fn challenge_cookie(token: &str, secure: bool) -> String {
    let secure_attribute = if secure { "; Secure" } else { "" };
    format!(
        "{CHALLENGE_COOKIE}={token}; Path=/admin; HttpOnly; SameSite=Strict; Max-Age={CHALLENGE_TTL_SECS}{secure_attribute}"
    )
}

fn cleared_challenge_cookie(secure: bool) -> String {
    let secure_attribute = if secure { "; Secure" } else { "" };
    format!(
        "{CHALLENGE_COOKIE}=; Path=/admin; HttpOnly; SameSite=Strict; Max-Age=0{secure_attribute}"
    )
}

fn challenge_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == CHALLENGE_COOKIE)
        .map(|(_, value)| value.to_string())
        .filter(|value| !value.is_empty())
}

pub(super) async fn challenge_page(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
) -> Response {
    let Some(token) = challenge_token(&headers) else {
        return Redirect::to("/admin/login").into_response();
    };
    match state
        .service
        .identity()
        .get_login_challenge(&auth::hash_token(&token), auth::now_unix())
        .await
    {
        Ok(Some(_)) => Html(challenge_html(&state, None)).into_response(),
        Ok(None) => Redirect::to("/admin/login").into_response(),
        Err(error) => internal_error(error),
    }
}

pub(super) async fn challenge(
    Extension(state): Extension<AppState>,
    peer: crate::client_ip::Peer,
    headers: HeaderMap,
    Form(form): Form<ChallengeForm>,
) -> Response {
    let Some(token) = challenge_token(&headers) else {
        return Redirect::to("/admin/login").into_response();
    };
    let repository = state.service.identity();
    let now = auth::now_unix();
    let token_hash = auth::hash_token(&token);
    let user_id = match repository.get_login_challenge(&token_hash, now).await {
        Ok(Some(user_id)) => user_id,
        Ok(None) => return Redirect::to("/admin/login").into_response(),
        Err(error) => return internal_error(error),
    };
    let user = match repository.get_user_by_id(&user_id).await {
        Ok(Some(user)) if user.active => user,
        Ok(_) => return Redirect::to("/admin/login").into_response(),
        Err(error) => return internal_error(error),
    };

    let client = crate::client_ip::client_ip(&headers, peer.0);
    let ip_key = format!("ip:{client}");
    let user_key = format!("totp-user:{}", user.id);
    let limiter = LoginRateLimiter::global();
    if let Some(retry_after) = limiter.check_blocked(&ip_key, &user_key) {
        let message = format!(
            "Too many failed attempts. Try again in about {} minutes.",
            retry_after.div_ceil(60)
        );
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Html(challenge_html(&state, Some(&message))),
        )
            .into_response();
    }

    match verify_factor(&state, &user, &form.code, now).await {
        Ok(true) => {
            limiter.clear_user(&user_key);
            if let Err(error) = repository.delete_login_challenge(&token_hash).await {
                return internal_error(error);
            }
            let (session_token, _) = match auth::create_browser_session(repository, &user.id).await
            {
                Ok(tokens) => tokens,
                Err(error) => return internal_error(error),
            };
            let mut response = Redirect::to("/admin/dashboard").into_response();
            let headers_out = response.headers_mut();
            if let (Ok(session), Ok(clear)) = (
                HeaderValue::from_str(&session_cookie(&session_token, true, state.secure_cookie)),
                HeaderValue::from_str(&cleared_challenge_cookie(state.secure_cookie)),
            ) {
                headers_out.append(header::SET_COOKIE, session);
                headers_out.append(header::SET_COOKIE, clear);
            } else {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            response
        }
        Ok(false) => {
            limiter.record_failure(&ip_key, &user_key);
            state
                .service
                .record_audit(
                    None,
                    &user.username,
                    "login_failed",
                    "auth",
                    &user.username,
                    serde_json::json!({ "username": user.username, "factor": "totp" }),
                )
                .await;
            (
                StatusCode::UNAUTHORIZED,
                Html(challenge_html(
                    &state,
                    Some("That code is not valid. Try again, or use a recovery code."),
                )),
            )
                .into_response()
        }
        Err(error) => internal_error(error),
    }
}

/// Checks a six-digit code or a recovery code. A TOTP step is consumed on success.
async fn verify_factor(
    state: &AppState,
    user: &storage::User,
    input: &str,
    now: i64,
) -> Result<bool, String> {
    let input = input.trim();
    let repository = state.service.identity();
    if totp::looks_like_recovery(input) {
        return repository
            .use_recovery_code(&user.id, &totp::recovery_digest(input), now)
            .await
            .map_err(|error| error.to_string());
    }
    let Some(record) = repository
        .get_totp(&user.id)
        .await
        .map_err(|error| error.to_string())?
        .filter(|record| record.confirmed)
    else {
        return Ok(false);
    };
    let Some(key) = state.totp_key else {
        return Ok(false);
    };
    let secret = totp::open(&key, &record.secret)?;
    let Some(step) = totp::verify(&secret, input, now, record.last_step) else {
        return Ok(false);
    };
    repository
        .advance_totp_step(&user.id, step)
        .await
        .map_err(|error| error.to_string())
}

fn challenge_html(state: &AppState, error: Option<&str>) -> String {
    let alert_html = error.map_or_else(String::new, |message| alert(" login-error", message));
    let key_note = if state.totp_key.is_none() {
        "<p class='login-intro'>Codes from the authenticator app are unavailable on this server. Use a recovery code.</p>"
    } else {
        ""
    };
    let form = format!(
        "<form method='post' action='/admin/login/totp'><div class='field'><label class='field-label' for='code'>Authentication code</label><input id='code' type='text' name='code' inputmode='text' autocomplete='one-time-code' autocapitalize='characters' required autofocus></div>{}</form>",
        ui::button(ButtonVariant::Primary, "Verify", Some(Icon::ChevronRight), true, false)
    );
    let body = format!(
        "<main class='login-page'><div class='login-theme'>{}</div><section class='login-card'><a class='brand login-brand' href='/admin/login'><span class='brand-mark'><svg viewBox='0 0 128 128' fill='currentColor' aria-hidden='true'><path fill-rule='evenodd' d='M19 18Q29 31 49 31H85C99 31 106 48 106 64C106 93 88 111 64 111C27 111 11 69 36 48C22 46 25 35 19 18ZM60 47H53C43 47 36 55 36 65C36 81 49 93 66 93C83 93 93 82 93 67C93 55 85 47 73 47V69L66.5 62.5 60 69Z'/></svg></span><span><strong>Seder</strong><small>A little order.</small></span></a><p class='eyebrow'>Your editorial workspace</p><h1>Check your code.</h1><p class='login-intro'>Enter the six-digit code from your authenticator app, or one of your recovery codes.</p>{alert_html}{key_note}{form}<p class='login-footer'><a href='/admin/login'>Start again</a></p></section></main>",
        theme_toggle(),
    );
    document("Check your code", &body)
}

/// The two-factor box on the account page.
pub(super) async fn account_box(state: &AppState, user: &storage::User, csrf: &str) -> String {
    let csrf = escape_html(csrf);
    let record = match state.service.identity().get_totp(&user.id).await {
        Ok(record) => record,
        Err(error) => return ui::notice(&format!("Two-factor status is unavailable: {error}")),
    };
    let mut body = String::from("<div class='ui-box ui-stack'>");
    if record.is_some_and(|record| record.confirmed) {
        let _ = write!(body, "<p class='field-note'>Two-factor sign-in is on. Sign-in asks for a code from your authenticator app.</p><form class='ui-stack' method='post' action='/account/totp/disable'><input type='hidden' name='csrf_token' value='{csrf}'>{}{}{}</form>",
                labelled_field("totp-disable-password", "Current password", "", ""),
                labelled_field("totp-disable-code", "Current code or a recovery code", "", ""),
                ui::button(ButtonVariant::Secondary, "Turn off two-factor", Some(Icon::Check), true, false)
            );
    } else {
        let Some(key) = state.totp_key else {
            body.push_str("<p class='field-note'>Two-factor needs <code>TOTP_ENCRYPTION_KEY</code> on the server. Ask an administrator to set it.</p></div>");
            return body;
        };
        let pending = state
            .service
            .identity()
            .get_totp(&user.id)
            .await
            .ok()
            .flatten();
        if let Some(record) = pending {
            match totp::open(&key, &record.secret) {
                Ok(secret) => {
                    let _ = write!(body, "<p class='field-note'>Add this account to your authenticator app, then enter a code to confirm.</p><p class='field-note'>Secret: <code>{}</code></p><p class='field-note'><code>{}</code></p><form class='ui-stack' method='post' action='/account/totp/confirm'><input type='hidden' name='csrf_token' value='{csrf}'>{}{}</form>",
                            escape_html(&totp::encode_secret(&secret)),
                            escape_html(&totp::otpauth_uri("Seder", &user.username, &secret)),
                            labelled_field("totp-confirm-code", "Code from the app", "", ""),
                            ui::button(ButtonVariant::Primary, "Confirm", Some(Icon::Check), true, false)
                        );
                }
                Err(error) => {
                    let _ = write!(body, "<p class='field-note'>{}</p>", escape_html(&error));
                }
            }
        }
        let _ = write!(body, "<form method='post' action='/account/totp/setup'><input type='hidden' name='csrf_token' value='{csrf}'>{}</form>",
                ui::button(ButtonVariant::Secondary, "Set up two-factor", Some(Icon::Key), true, false)
            );
    }
    body.push_str("</div>");
    body
}

async fn account_error(
    state: &AppState,
    session: &AuthenticatedSession,
    message: &str,
) -> Response {
    super::users::render_account_page(
        state,
        session,
        None,
        Some(&[message]),
        None,
        StatusCode::BAD_REQUEST,
    )
    .await
}

async fn account_notice(
    state: &AppState,
    session: &AuthenticatedSession,
    message: &str,
) -> Response {
    super::users::render_account_page(state, session, Some(message), None, None, StatusCode::OK)
        .await
}

pub(super) async fn setup(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<CsrfForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(key) = state.totp_key else {
        return account_error(
            &state,
            &session,
            "Two-factor needs TOTP_ENCRYPTION_KEY on the server.",
        )
        .await;
    };
    let secret = match totp::new_secret() {
        Ok(secret) => secret,
        Err(error) => return internal_error(error),
    };
    let sealed = match totp::seal(&key, &secret) {
        Ok(sealed) => sealed,
        Err(error) => return internal_error(error),
    };
    match state
        .service
        .identity()
        .store_totp_pending(&session.user_id, &sealed, auth::now_unix())
        .await
    {
        Ok(true) => {
            account_notice(
                &state,
                &session,
                "Add the secret to your authenticator app, then enter a code to confirm.",
            )
            .await
        }
        Ok(false) => account_error(&state, &session, "Two-factor sign-in is already on.").await,
        Err(error) => internal_error(error),
    }
}

pub(super) async fn confirm(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<CodeForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(key) = state.totp_key else {
        return account_error(
            &state,
            &session,
            "Two-factor needs TOTP_ENCRYPTION_KEY on the server.",
        )
        .await;
    };
    let repository = state.service.identity();
    let record = match repository.get_totp(&session.user_id).await {
        Ok(Some(record)) if !record.confirmed => record,
        Ok(_) => return account_error(&state, &session, "Start set-up again.").await,
        Err(error) => return internal_error(error),
    };
    let secret = match totp::open(&key, &record.secret) {
        Ok(secret) => secret,
        Err(error) => return account_error(&state, &session, &error).await,
    };
    let Some(step) = totp::verify(
        &secret,
        form.code.trim(),
        auth::now_unix(),
        record.last_step,
    ) else {
        return account_error(&state, &session, "That code is not valid.").await;
    };
    let (shown, digests) = match totp::recovery_codes() {
        Ok(codes) => codes,
        Err(error) => return internal_error(error),
    };
    match repository
        .confirm_totp(&session.user_id, &record.secret, step, &digests)
        .await
    {
        Ok(true) => {
            account_notice(
                &state,
                &session,
                &format!(
                    "Two-factor sign-in is on. Recovery codes, shown once, each work once: {}",
                    shown.join("   ")
                ),
            )
            .await
        }
        Ok(false) => account_error(&state, &session, "Start set-up again.").await,
        Err(error) => internal_error(error),
    }
}

pub(super) async fn disable(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<DisableForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let repository = state.service.identity();
    let user = match repository.get_user_by_id(&session.user_id).await {
        Ok(Some(user)) => user,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let password_ok = auth::verify_password(user.password_hash.clone(), form.current_password)
        .await
        .unwrap_or(false);
    if !password_ok {
        return account_error(&state, &session, "The current password is not correct.").await;
    }
    match verify_factor(&state, &user, &form.code, auth::now_unix()).await {
        Ok(true) => match repository.delete_totp(&session.user_id).await {
            Ok(()) => account_notice(&state, &session, "Two-factor sign-in is off.").await,
            Err(error) => internal_error(error),
        },
        Ok(false) => account_error(&state, &session, "That code is not valid.").await,
        Err(error) => internal_error(error),
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;
    use crate::admin::{auth_router, AppState};
    use crate::graphql::{MutationRoot, QueryRoot};
    use async_graphql::{EmptySubscription, Schema};
    use axum::Router;
    use axum::{
        body::{to_bytes, Body},
        extract::connect_info::MockConnectInfo,
        http::Request as HttpRequest,
    };
    use schema::Registry;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use tower::ServiceExt;

    const KEY: [u8; 32] = [7; 32];

    async fn app_with_totp_account() -> (Router, Arc<dyn storage::Repository>, Vec<u8>, Vec<String>)
    {
        let registry = Arc::new(
            Registry::from_yaml("collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n")
                .unwrap(),
        );
        let repository: Arc<dyn storage::Repository> = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let user = auth::recover_admin(repository.as_ref(), "admin", "admin-pass-123".to_string())
            .await
            .unwrap();
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            Arc::clone(&repository),
        ));
        let graphql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            service,
            registry,
            graphql,
            None,
            None,
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../themes/default/templates/record.html"),
            false,
        )
        .with_totp_key(KEY);
        let router = auth_router(state, false)
            .layer(MockConnectInfo(SocketAddr::from(([203, 0, 113, 50], 4000))));

        let secret = totp::new_secret().unwrap();
        let sealed = totp::seal(&KEY, &secret).unwrap();
        repository
            .store_totp_pending(&user.id, &sealed, auth::now_unix())
            .await
            .unwrap();
        let (shown, digests) = totp::recovery_codes().unwrap();
        let confirmed_at_step = auth::now_unix() / 30 - 5;
        assert!(repository
            .confirm_totp(&user.id, &sealed, confirmed_at_step, &digests)
            .await
            .unwrap());
        (router, repository, secret, shown)
    }

    async fn post(
        router: &Router,
        uri: &str,
        cookie: Option<&str>,
        body: &str,
    ) -> (StatusCode, HeaderMap, String) {
        let mut builder = HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, cookie);
        }
        let response = router
            .clone()
            .oneshot(builder.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let text = String::from_utf8(
            to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap_or_default();
        (status, headers, text)
    }

    fn cookies(headers: &HeaderMap) -> Vec<String> {
        headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(|value| value.to_string())
            .collect()
    }

    fn cookie_pair(headers: &HeaderMap, name: &str) -> Option<String> {
        cookies(headers)
            .into_iter()
            .find(|cookie| cookie.starts_with(&format!("{name}=")) && !cookie.contains("Max-Age=0"))
            .and_then(|cookie| cookie.split(';').next().map(str::to_string))
    }

    #[tokio::test]
    async fn password_then_code_signs_in_once_and_recovery_codes_work_once() {
        let (router, _repository, secret, shown) = app_with_totp_account().await;

        // Password alone does not start a session.
        let (status, headers, _) = post(
            &router,
            "/admin/login",
            None,
            "username=admin&password=admin-pass-123",
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(headers[header::LOCATION], "/admin/login/totp");
        assert!(cookie_pair(&headers, "seder_session").is_none());
        let challenge = cookie_pair(&headers, CHALLENGE_COOKIE).expect("challenge cookie");

        // A wrong code is refused and the challenge stays usable.
        let (status, _, _) = post(
            &router,
            "/admin/login/totp",
            Some(&challenge),
            "code=000001",
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let code = totp::code_at(&secret, auth::now_unix() / 30);
        let (status, headers, _) = post(
            &router,
            "/admin/login/totp",
            Some(&challenge),
            &format!("code={code}"),
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(headers[header::LOCATION], "/admin/dashboard");
        assert!(cookie_pair(&headers, "seder_session").is_some());

        // The same code cannot be replayed, and the challenge is gone.
        let (status, headers, _) = post(
            &router,
            "/admin/login",
            None,
            "username=admin&password=admin-pass-123",
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let challenge = cookie_pair(&headers, CHALLENGE_COOKIE).expect("challenge cookie");
        let (status, _, _) = post(
            &router,
            "/admin/login/totp",
            Some(&challenge),
            &format!("code={code}"),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "replayed code");

        // A recovery code signs in once.
        let (status, _, _) = post(
            &router,
            "/admin/login/totp",
            Some(&challenge),
            &format!("code={}", shown[0].to_lowercase()),
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let (_, headers, _) = post(
            &router,
            "/admin/login",
            None,
            "username=admin&password=admin-pass-123",
        )
        .await;
        let challenge = cookie_pair(&headers, CHALLENGE_COOKIE).expect("challenge cookie");
        let (status, _, _) = post(
            &router,
            "/admin/login/totp",
            Some(&challenge),
            &format!("code={}", shown[0]),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "recovery code reused");
    }

    #[tokio::test]
    async fn a_challenge_without_its_cookie_goes_back_to_sign_in() {
        let (router, _repository, _secret, _shown) = app_with_totp_account().await;
        let (status, headers, _) = post(&router, "/admin/login/totp", None, "code=123456").await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(headers[header::LOCATION], "/admin/login");
    }
}
