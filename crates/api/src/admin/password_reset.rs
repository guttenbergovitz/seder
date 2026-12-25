//! Self-service password reset by e-mail (ADR 0087).
//!
//! A reset link is sent only to an active account with an address on file, and only when
//! `PUBLIC_BASE_URL` and SMTP are both configured. The forgot-password answer is the same
//! for every input, so the page does not reveal which accounts exist.

use super::{
    alert, auth, document, escape_html, theme_toggle, ui, AppState, ButtonVariant, Deserialize,
    Extension, Form, HeaderMap, Html, Icon, IntoResponse, LoginRateLimiter, Query, Response,
    StatusCode,
};

/// Lifetime of a reset link, in seconds.
const RESET_TTL_SECS: i64 = 30 * 60;

const FORGOT_ANSWER: &str =
    "If an account matches, we have sent a reset link. The link expires in 30 minutes.";

#[derive(Deserialize)]
pub(super) struct ForgotForm {
    identifier: String,
}

#[derive(Deserialize)]
pub(super) struct ResetQuery {
    token: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ResetForm {
    token: String,
    new_password: String,
    confirm_password: String,
}

/// Parses `PUBLIC_BASE_URL` into an origin: scheme and host only, no trailing slash.
pub fn parse_public_base(value: &str) -> Result<String, String> {
    let origin = value.trim().trim_end_matches('/');
    let rest = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .ok_or_else(|| format!("PUBLIC_BASE_URL must start with http:// or https://: {origin}"))?;
    if rest.is_empty() || rest.contains(['/', '?', '#', ' ']) {
        return Err(format!(
            "PUBLIC_BASE_URL must be an origin, without a path: {origin}"
        ));
    }
    Ok(origin.to_string())
}

/// Reset is offered only when links can be built and mail can be sent.
pub(super) fn enabled(state: &AppState) -> bool {
    state.public_base_url.is_some() && application::mailer::Mailer::from_env().is_configured()
}

pub(super) async fn forgot_page(Extension(state): Extension<AppState>) -> Html<String> {
    Html(forgot_html(&state, None, None))
}

pub(super) async fn forgot(
    Extension(state): Extension<AppState>,
    peer: crate::client_ip::Peer,
    headers: HeaderMap,
    Form(form): Form<ForgotForm>,
) -> Response {
    let identifier = form.identifier.trim().to_string();
    let client = crate::client_ip::client_ip(&headers, peer.0);
    let ip_key = format!("reset-ip:{client}");
    let user_key = format!("reset-user:{}", identifier.to_ascii_lowercase());
    let limiter = LoginRateLimiter::global();
    if let Some(retry_after) = limiter.check_blocked(&ip_key, &user_key) {
        let message = format!(
            "Too many requests. Try again in about {} minutes.",
            retry_after.div_ceil(60)
        );
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Html(forgot_html(&state, Some(&message), None)),
        )
            .into_response();
    }
    limiter.record_failure(&ip_key, &user_key);

    if !identifier.is_empty() && enabled(&state) {
        if let Err(error) = send_reset_link(&state, &identifier).await {
            tracing::error!(error = %error, "Password reset link dispatch failed");
        }
    }
    Html(forgot_html(&state, None, Some(FORGOT_ANSWER))).into_response()
}

async fn send_reset_link(state: &AppState, identifier: &str) -> Result<(), String> {
    let repository = state.service.identity();
    let user = if identifier.contains('@') {
        repository.get_user_by_email(identifier).await
    } else {
        repository.get_user_by_username(identifier).await
    }
    .map_err(|error| error.to_string())?;
    let Some(user) = user.filter(|user| user.active) else {
        return Ok(());
    };
    let Some(address) = user.email.clone() else {
        return Ok(());
    };
    let token = auth::random_hex(32).map_err(|error| error.to_string())?;
    let now = auth::now_unix();
    repository
        .create_password_reset(&storage::PasswordReset {
            token_hash: auth::hash_token(&token),
            user_id: user.id.clone(),
            expires_at: now + RESET_TTL_SECS,
            created_at: now,
        })
        .await
        .map_err(|error| error.to_string())?;
    let base = state.public_base_url.as_deref().unwrap_or_default();
    let link = format!("{base}/admin/password/reset?token={token}");
    let body = format!(
        "Hello {},\n\nUse this link to choose a new Seder password. It expires in 30 minutes \
         and works once.\n\n{link}\n\nIf you did not ask for this, ignore this message. \
         Your password stays the same.\n",
        user.username
    );
    application::mailer::Mailer::from_env()
        .send_text(&address, "Reset your Seder password", body)
        .await
        .map(|_| ())
}

pub(super) async fn reset_page(Query(query): Query<ResetQuery>) -> Html<String> {
    Html(reset_html(query.token.as_deref().unwrap_or_default(), None))
}

pub(super) async fn reset(
    Extension(state): Extension<AppState>,
    Form(form): Form<ResetForm>,
) -> Response {
    if form.new_password.len() < auth::MIN_PASSWORD_LEN {
        let message = format!(
            "New password must be at least {} characters long.",
            auth::MIN_PASSWORD_LEN
        );
        return Html(reset_html(&form.token, Some(&message))).into_response();
    }
    if form.new_password != form.confirm_password {
        return Html(reset_html(
            &form.token,
            Some("New password and confirmation do not match."),
        ))
        .into_response();
    }
    let password_hash = match auth::hash_password(form.new_password).await {
        Ok(hash) => hash,
        Err(error) => {
            tracing::error!(error = %error, "Password reset hashing failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let now = auth::now_unix();
    let used = state
        .service
        .identity()
        .consume_password_reset(
            &auth::hash_token(&form.token),
            now,
            &password_hash,
            &auth::now_timestamp(),
        )
        .await;
    match used {
        Ok(Some(_)) => Html(done_html()).into_response(),
        Ok(None) => Html(invalid_html()).into_response(),
        Err(error) => {
            tracing::error!(error = %error, "Password reset consumption failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn forgot_html(state: &AppState, error: Option<&str>, notice: Option<&str>) -> String {
    let alert_html = match (error, notice) {
        (Some(message), _) => alert(" login-error", message),
        (None, Some(message)) => alert("", message),
        (None, None) => String::new(),
    };
    let form = if enabled(state) {
        format!(
            "<form method='post' action='/admin/password/forgot'><div class='field'><label class='field-label' for='identifier'>Username or e-mail</label><input id='identifier' type='text' name='identifier' autocomplete='username' required autofocus></div>{}</form>",
            ui::button(ButtonVariant::Primary, "Send reset link", Some(Icon::ChevronRight), true, false)
        )
    } else {
        "<p class='login-intro'>Self-service reset is not set up on this server. Ask an administrator to reset your password.</p>".to_string()
    };
    card(
        "Reset your password.",
        "Enter your username or e-mail address and we will send a link.",
        &format!("{alert_html}{form}<p class='login-footer'><a href='/admin/login'>Back to sign in</a></p>"),
    )
}

fn reset_html(token: &str, error: Option<&str>) -> String {
    let alert_html = error.map_or_else(String::new, |message| alert(" login-error", message));
    let form = format!(
        "<form method='post' action='/admin/password/reset'><input type='hidden' name='token' value='{}'><div class='field'><label class='field-label' for='new_password'>New password</label><input id='new_password' type='password' name='new_password' autocomplete='new-password' required autofocus></div><div class='field'><label class='field-label' for='confirm_password'>Confirm new password</label><input id='confirm_password' type='password' name='confirm_password' autocomplete='new-password' required></div>{}</form>",
        escape_html(token),
        ui::button(ButtonVariant::Primary, "Set password", Some(Icon::ChevronRight), true, false)
    );
    card(
        "Choose a new password.",
        "The link works once and expires after 30 minutes.",
        &format!("{alert_html}{form}"),
    )
}

fn done_html() -> String {
    card(
        "Password changed.",
        "Every session for this account has been signed out.",
        "<p class='login-footer'><a href='/admin/login'>Sign in</a></p>",
    )
}

fn invalid_html() -> String {
    card(
        "This link cannot be used.",
        "It has expired, was already used, or was copied incorrectly.",
        "<p class='login-footer'><a href='/admin/password/forgot'>Request a new link</a></p>",
    )
}

fn card(heading: &str, intro: &str, content: &str) -> String {
    let body = format!(
        "<main class='login-page'><div class='login-theme'>{}</div><section class='login-card'><a class='brand login-brand' href='/admin/login'><span class='brand-mark'><svg viewBox='0 0 128 128' fill='currentColor' aria-hidden='true'><path fill-rule='evenodd' d='M19 18Q29 31 49 31H85C99 31 106 48 106 64C106 93 88 111 64 111C27 111 11 69 36 48C22 46 25 35 19 18ZM60 47H53C43 47 36 55 36 65C36 81 49 93 66 93C83 93 93 82 93 67C93 55 85 47 73 47V69L66.5 62.5 60 69Z'/></svg></span><span><strong>Seder</strong><small>A little order.</small></span></a><p class='eyebrow'>Your editorial workspace</p><h1>{}</h1><p class='login-intro'>{}</p>{}</section></main>",
        theme_toggle(),
        escape_html(heading),
        escape_html(intro),
        content
    );
    document(heading, &body)
}

#[cfg(test)]
mod tests {
    use super::parse_public_base;

    #[test]
    fn public_base_must_be_a_bare_origin() {
        assert_eq!(
            parse_public_base("https://seder.example.org/").unwrap(),
            "https://seder.example.org"
        );
        assert_eq!(
            parse_public_base("http://localhost:8080").unwrap(),
            "http://localhost:8080"
        );
        for bad in [
            "seder.example.org",
            "https://",
            "https://x.org/admin",
            "https://x.org?a=1",
            "ftp://x.org",
        ] {
            assert!(parse_public_base(bad).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;
    use storage::prelude::*;

    async fn repository_with_admin() -> (storage::sqlite::SqliteRepository, String) {
        let repository = storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap();
        let user = auth::recover_admin(&repository, "admin", "old-password".to_string())
            .await
            .unwrap();
        repository
            .set_user_email(&user.id, Some("admin@example.org"), "1")
            .await
            .unwrap();
        (repository, user.id)
    }

    fn reset_for(user_id: &str, token: &str, expires_at: i64) -> storage::PasswordReset {
        storage::PasswordReset {
            token_hash: auth::hash_token(token),
            user_id: user_id.to_string(),
            expires_at,
            created_at: 1,
        }
    }

    #[tokio::test]
    async fn a_reset_link_works_once_and_revokes_sessions() {
        let (repository, user_id) = repository_with_admin().await;
        repository
            .create_session(&storage::Session {
                token_hash: "session-digest".to_string(),
                user_id: user_id.clone(),
                csrf_token: "csrf".to_string(),
                expires_at: i64::MAX,
                created_at: 1,
            })
            .await
            .unwrap();
        let now = auth::now_unix();
        repository
            .create_password_reset(&reset_for(&user_id, "good-token", now + 60))
            .await
            .unwrap();

        assert_eq!(
            repository
                .consume_password_reset(&auth::hash_token("wrong"), now, "hash", "2")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            repository
                .consume_password_reset(&auth::hash_token("good-token"), now, "hash", "2")
                .await
                .unwrap(),
            Some(user_id.clone())
        );
        assert_eq!(
            repository
                .consume_password_reset(&auth::hash_token("good-token"), now, "hash", "3")
                .await
                .unwrap(),
            None,
            "a link works once"
        );
        assert!(repository
            .get_session("session-digest", now)
            .await
            .unwrap()
            .is_none());
        let user = repository.get_user_by_id(&user_id).await.unwrap().unwrap();
        assert_eq!(user.password_hash, "hash");
    }

    #[tokio::test]
    async fn expired_and_superseded_links_are_refused() {
        let (repository, user_id) = repository_with_admin().await;
        let now = auth::now_unix();
        repository
            .create_password_reset(&reset_for(&user_id, "stale", now - 1))
            .await
            .unwrap();
        assert_eq!(
            repository
                .consume_password_reset(&auth::hash_token("stale"), now, "hash", "2")
                .await
                .unwrap(),
            None
        );

        repository
            .create_password_reset(&reset_for(&user_id, "first", now + 60))
            .await
            .unwrap();
        repository
            .create_password_reset(&reset_for(&user_id, "second", now + 60))
            .await
            .unwrap();
        assert_eq!(
            repository
                .consume_password_reset(&auth::hash_token("first"), now, "hash", "2")
                .await
                .unwrap(),
            None,
            "a newer request revokes the earlier link"
        );
        assert!(repository
            .consume_password_reset(&auth::hash_token("second"), now, "hash", "2")
            .await
            .unwrap()
            .is_some());
    }
}
