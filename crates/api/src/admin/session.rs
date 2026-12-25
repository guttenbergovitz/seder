//! Sign-in, sign-out, login rate limiting and the session guard.

use super::{
    alert, auth, csrf_valid, document, header, internal_error, labelled_field, password_reset,
    second_factor, session_cookie, theme_toggle, ui, AppState, Arc, AuthenticatedSession, Body,
    ButtonVariant, Deserialize, Extension, Form, HeaderMap, HeaderValue, Html, Icon, IntoResponse,
    MutationForm, Next, Redirect, Request, Response, State, StatusCode,
};

#[derive(Deserialize)]
pub(super) struct LoginForm {
    username: String,
    password: String,
}

pub(super) async fn require_authentication(
    State(service): State<Arc<application::ContentService>>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = cookie_value(request.headers(), "seder_session") else {
        return Redirect::to("/admin/login").into_response();
    };
    let token_hash = auth::hash_token(&token);
    let found = match service
        .identity()
        .get_session(&token_hash, auth::now_unix())
        .await
    {
        Ok(found) => found,
        Err(error) => return internal_error(error),
    };
    let Some((session, user)) = found else {
        return Redirect::to("/admin/login").into_response();
    };
    request.extensions_mut().insert(AuthenticatedSession {
        user_id: user.id,
        role: user.role,
        csrf_token: session.csrf_token,
        token_hash,
    });
    next.run(request).await
}

pub(super) async fn login_page(Extension(state): Extension<AppState>) -> Html<String> {
    Html(render_login_full(
        None,
        state.oidc.is_some(),
        password_reset::enabled(&state),
    ))
}

pub(super) fn render_login(error: Option<&str>, sso: bool) -> String {
    render_login_full(error, sso, false)
}

pub(super) fn render_login_full(error: Option<&str>, sso: bool, reset: bool) -> String {
    let error = error.map_or_else(String::new, |message| alert(" login-error", message));
    let sso_link = if sso {
        format!(
            "<div class='login-sso'><p class='login-divider'>or</p>{}</div>",
            ui::link_button(
                ButtonVariant::Secondary,
                "Sign in with SSO",
                "/admin/oidc/login"
            )
        )
    } else {
        String::new()
    };
    let reset_link = if reset {
        "<p class='login-footer'><a href='/admin/password/forgot'>Forgot your password?</a></p>"
    } else {
        ""
    };
    let body = format!(
        "<main class='login-page'><div class='login-theme'>{}</div><section class='login-card'><a class='brand login-brand' href='/admin/login'><span class='brand-mark'><svg viewBox='0 0 128 128' fill='currentColor' aria-hidden='true'><path fill-rule='evenodd' d='M19 18Q29 31 49 31H85C99 31 106 48 106 64C106 93 88 111 64 111C27 111 11 69 36 48C22 46 25 35 19 18ZM60 47H53C43 47 36 55 36 65C36 81 49 93 66 93C83 93 93 82 93 67C93 55 85 47 73 47V69L66.5 62.5 60 69Z'/></svg></span><span><strong>Seder</strong><small>A little order.</small></span></a><p class='eyebrow'>Your editorial workspace</p><h1>Welcome back.</h1><p class='login-intro'>Sign in to shape something worth reading.</p>{}<form method='post'>{}<input id='username' type='text' name='username' autocomplete='username' required autofocus></div>{}<input id='password' type='password' name='password' autocomplete='current-password' required></div>{}</form>{}{}<p class='login-footer'>CONTENT, THOUGHTFULLY KEPT.</p></section></main>",
        theme_toggle(),
        error,
        labelled_field("username", "Username", "", ""),
        labelled_field("password", "Password", "", ""),
        ui::button(ButtonVariant::Primary, "Sign in", Some(Icon::ChevronRight), true, false),
        sso_link,
        reset_link
    );
    document("Sign in", &body)
}

pub(super) const LOGIN_RATE_LIMIT_MAX_ATTEMPTS: usize = 10;

pub(super) const LOGIN_RATE_LIMIT_WINDOW_SECS: u64 = 900;

pub(super) struct LoginRateLimiter {
    buckets: std::sync::Mutex<std::collections::HashMap<String, Vec<std::time::Instant>>>,
    max_attempts: usize,
    window: std::time::Duration,
}

impl LoginRateLimiter {
    pub(super) fn new(max_attempts: usize, window_secs: u64) -> Self {
        Self {
            buckets: std::sync::Mutex::new(std::collections::HashMap::new()),
            max_attempts,
            window: std::time::Duration::from_secs(window_secs),
        }
    }

    pub(super) fn global() -> &'static Self {
        static LIMITER: std::sync::OnceLock<LoginRateLimiter> = std::sync::OnceLock::new();
        LIMITER
            .get_or_init(|| Self::new(LOGIN_RATE_LIMIT_MAX_ATTEMPTS, LOGIN_RATE_LIMIT_WINDOW_SECS))
    }

    /// Returns `Some(retry_after_secs)` if either the client IP or username bucket is locked.
    pub(super) fn check_blocked(&self, ip_key: &str, user_key: &str) -> Option<u64> {
        let now = std::time::Instant::now();
        let Ok(mut guard) = self.buckets.lock() else {
            return None;
        };
        let mut retry_after: Option<u64> = None;
        for key in [ip_key, user_key] {
            if let Some(entries) = guard.get_mut(key) {
                entries.retain(|ts| now.duration_since(*ts) < self.window);
                if entries.len() >= self.max_attempts {
                    if let Some(oldest) = entries.first() {
                        let remaining = self
                            .window
                            .saturating_sub(now.duration_since(*oldest))
                            .as_secs()
                            .max(1);
                        retry_after = Some(retry_after.map_or(remaining, |cur| cur.max(remaining)));
                    }
                }
            }
        }
        retry_after
    }

    pub(super) fn record_failure(&self, ip_key: &str, user_key: &str) {
        let now = std::time::Instant::now();
        let Ok(mut guard) = self.buckets.lock() else {
            return;
        };
        for key in [ip_key, user_key] {
            let entries = guard.entry(key.to_string()).or_default();
            entries.retain(|ts| now.duration_since(*ts) < self.window);
            entries.push(now);
        }
    }

    pub(super) fn clear_user(&self, user_key: &str) {
        if let Ok(mut guard) = self.buckets.lock() {
            guard.remove(user_key);
        }
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn login(
    Extension(state): Extension<AppState>,
    peer: crate::client_ip::Peer,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let trimmed_username = form.username.trim();
    let ip_key = format!("ip:{}", crate::client_ip::client_ip(&headers, peer.0));
    let user_key = format!("user:{}", trimmed_username.to_ascii_lowercase());
    let limiter = LoginRateLimiter::global();

    if let Some(retry_after) = limiter.check_blocked(&ip_key, &user_key) {
        state
            .service
            .record_audit(
                None,
                trimmed_username,
                "login_rate_limited",
                "auth",
                trimmed_username,
                serde_json::json!({ "retry_after_secs": retry_after }),
            )
            .await;
        let mut response = (
            StatusCode::TOO_MANY_REQUESTS,
            Html(render_login_full(
                Some("Too many failed sign-in attempts. Please wait a few minutes and try again."),
                state.oidc.is_some(),
                password_reset::enabled(&state),
            )),
        )
            .into_response();
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }

    let repository = state.service.identity();
    let user_count = match repository.count_users().await {
        Ok(count) => count,
        Err(error) => return internal_error(error),
    };
    if user_count == 0 {
        if let Some(credentials) = state.admin_credentials.as_ref() {
            if let Err(error) = auth::bootstrap_initial_admin(
                repository,
                &credentials.username,
                &credentials.password_hash,
            )
            .await
            {
                return internal_error(error);
            }
        } else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Html(render_login(Some("Set ADMIN_USERNAME and ADMIN_PASSWORD to provision the initial administrator."), state.oidc.is_some())),
            )
                .into_response();
        }
    }
    let user = match repository.get_user_by_username(trimmed_username).await {
        Ok(user) => user,
        Err(error) => return internal_error(error),
    };
    let password_valid = match user.as_ref().filter(|user| user.active) {
        Some(user) => auth::verify_password(user.password_hash.clone(), form.password)
            .await
            .unwrap_or(false),
        None => false,
    };
    let Some(user) = user.filter(|user| user.active && password_valid) else {
        limiter.record_failure(&ip_key, &user_key);
        state
            .service
            .record_audit(
                None,
                trimmed_username,
                "login_failed",
                "auth",
                trimmed_username,
                serde_json::json!({ "username": trimmed_username }),
            )
            .await;
        return (
            StatusCode::UNAUTHORIZED,
            Html(render_login_full(
                Some("Invalid username or password. Please try again."),
                state.oidc.is_some(),
                password_reset::enabled(&state),
            )),
        )
            .into_response();
    };
    match second_factor::requires_second_factor(repository, &user.id).await {
        Ok(true) => {
            // The password is right; the rate limit clears only when the second factor passes.
            return match second_factor::begin_challenge(&state, &user.id).await {
                Ok(response) => response,
                Err(error) => internal_error(error),
            };
        }
        Ok(false) => {}
        Err(error) => return internal_error(error),
    }
    limiter.clear_user(&user_key);
    let (token, _) = match auth::create_browser_session(repository, &user.id).await {
        Ok(tokens) => tokens,
        Err(error) => return internal_error(error),
    };
    let mut response = Redirect::to("/admin/dashboard").into_response();
    let cookie = session_cookie(&token, true, state.secure_cookie);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    } else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    response
}

pub(super) async fn logout(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Err(error) = state
        .service
        .identity()
        .delete_session(&session.token_hash)
        .await
    {
        return internal_error(error);
    }
    let mut response = Redirect::to("/admin/login").into_response();
    let cookie = session_cookie("", false, state.secure_cookie);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

pub(super) fn random_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)?;
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}

pub(super) fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then(|| value.to_string()))
}
