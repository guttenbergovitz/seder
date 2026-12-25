//! `OpenID` Connect sign-in routes (ADR 0084).

use super::session::LoginRateLimiter;
use super::{
    auth, header, internal_error, render_login, session_cookie, AppState, Deserialize, Extension,
    HeaderMap, HeaderValue, Html, IntoResponse, Query, Redirect, Response, StatusCode,
};
use crate::oidc::{OidcConfig, OidcError, VerifiedIdentity};
use std::error::Error;
use storage::User;

#[derive(Deserialize)]
pub(super) struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Outcome of matching a verified identity to a local account.
enum Matched {
    User(User),
    Rejected(&'static str),
}

pub(super) async fn start(Extension(state): Extension<AppState>) -> Response {
    let Some(oidc) = state.oidc.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match oidc.start().await {
        Ok(url) => Redirect::to(&url).into_response(),
        Err(error) => {
            // Local sign-in keeps working while the provider is down (break-glass, ADR 0084).
            tracing::error!(error = %error, "OIDC sign-in start failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Html(render_login(
                    Some("Single sign-on is unavailable right now. Please try again later."),
                    true,
                )),
            )
                .into_response()
        }
    }
}

pub(super) async fn callback(
    Extension(state): Extension<AppState>,
    peer: crate::client_ip::Peer,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Response {
    let Some(oidc) = state.oidc.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let client = crate::client_ip::client_ip(&headers, peer.0);
    let ip_key = format!("ip:{client}");
    // Until the identity is known, the per-user bucket is keyed by client IP so
    // one SSO user cannot lock out everyone else.
    let ip_user_key = format!("user:sso-ip:{client}");
    let limiter = LoginRateLimiter::global();
    if limiter.check_blocked(&ip_key, &ip_user_key).is_some() {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Html(render_login(
                Some("Too many failed sign-in attempts. Please wait a few minutes and try again."),
                true,
            )),
        )
            .into_response();
    }

    let identity = if query.error.is_some() {
        Err(OidcError::ProviderDenied)
    } else {
        match (query.code, query.state) {
            (Some(code), Some(state_param)) => oidc.finish(code, state_param).await,
            _ => Err(OidcError::InvalidState),
        }
    };
    let identity = match identity {
        Ok(identity) => identity,
        Err(error) => {
            // Provider-side detail stays in the log; the browser gets a generic message.
            tracing::warn!(error = %error, "OIDC sign-in callback rejected");
            return sso_failure(
                &state,
                &ip_key,
                &ip_user_key,
                "provider rejected the sign-in",
            )
            .await;
        }
    };
    let repository = state.service.identity();
    let user = match match_identity(repository, oidc.config(), &identity).await {
        Ok(Matched::User(user)) => user,
        Ok(Matched::Rejected(reason)) => {
            return sso_failure(&state, &ip_key, &ip_user_key, reason).await
        }
        Err(error) => return internal_error(error),
    };

    limiter.clear_user(&ip_user_key);
    let (token, _) = match auth::create_browser_session(repository, &user.id).await {
        Ok(tokens) => tokens,
        Err(error) => return internal_error(error),
    };
    state
        .service
        .record_audit(
            Some(&user.id),
            &user.username,
            "oidc_login",
            "auth",
            &user.id,
            serde_json::json!({ "method": "oidc" }),
        )
        .await;
    let mut response = Redirect::to("/admin/dashboard").into_response();
    let cookie = session_cookie(&token, true, state.secure_cookie);
    match HeaderValue::from_str(&cookie) {
        Ok(value) => {
            response.headers_mut().insert(header::SET_COOKIE, value);
            response
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn sso_failure(state: &AppState, ip_key: &str, ip_user_key: &str, reason: &str) -> Response {
    LoginRateLimiter::global().record_failure(ip_key, ip_user_key);
    state
        .service
        .record_audit(
            None,
            "sso",
            "oidc_login_failed",
            "auth",
            "sso",
            serde_json::json!({ "reason": reason }),
        )
        .await;
    (
        StatusCode::UNAUTHORIZED,
        Html(render_login(
            Some("Single sign-on did not complete. Ask an administrator to check your account."),
            true,
        )),
    )
        .into_response()
}

/// Links a verified identity to a local account. A `sub` alone never matches: an
/// account is found by its verified email, then the identity is stored (ADR 0084).
async fn match_identity(
    repository: &dyn storage::IdentityRepository,
    config: &OidcConfig,
    identity: &VerifiedIdentity,
) -> Result<Matched, Box<dyn Error + Send + Sync>> {
    let now = auth::now_timestamp();
    if let Some(user) = repository
        .get_user_by_identity(&identity.issuer, &identity.subject)
        .await?
    {
        return Ok(if user.active {
            Matched::User(user)
        } else {
            Matched::Rejected("account is disabled")
        });
    }
    let Some(email) = identity.email.as_deref() else {
        return Ok(Matched::Rejected("provider did not verify an email"));
    };
    let user = match repository.get_user_by_email(email).await? {
        Some(user) => user,
        None if config.auto_provision => {
            let Some(role) = config.default_role.clone() else {
                return Ok(Matched::Rejected("auto-provisioning has no default role"));
            };
            // Random hash: the provisioned account cannot sign in with a password.
            let password_hash = auth::hash_password(auth::random_hex(32)?).await?;
            let user = User {
                id: auth::random_hex(16)?,
                username: email.to_string(),
                password_hash,
                role,
                active: true,
                created_at: now.clone(),
                updated_at: now.clone(),
                email: Some(email.to_string()),
            };
            match repository.create_user(&user).await {
                Ok(user) => user,
                Err(storage::StorageError::Auth(_)) => {
                    return Ok(Matched::Rejected("account name is already in use"));
                }
                Err(error) => return Err(Box::new(error)),
            }
        }
        None => return Ok(Matched::Rejected("no account for this email")),
    };
    if !user.active {
        return Ok(Matched::Rejected("account is disabled"));
    }
    repository
        .link_identity(&identity.issuer, &identity.subject, &user.id, &now)
        .await?;
    Ok(Matched::User(user))
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage::prelude::*;
    use storage::sqlite::SqliteRepository;
    use storage::Repository;
    use storage::Role;

    fn config(auto_provision: bool) -> OidcConfig {
        OidcConfig {
            issuer_url: "https://idp.example".into(),
            client_id: "seder".into(),
            client_secret: "secret".into(),
            redirect_url: "https://cms.example/admin/oidc/callback".into(),
            auto_provision,
            default_role: Some(Role::parse("editor").unwrap()),
        }
    }

    fn identity(subject: &str, email: Option<&str>) -> VerifiedIdentity {
        VerifiedIdentity {
            issuer: "https://idp.example".into(),
            subject: subject.into(),
            email: email.map(str::to_string),
        }
    }

    async fn repo_with_editor(email: Option<&str>) -> SqliteRepository {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        repo.create_user(&User {
            id: "user-1".into(),
            username: "editor-one".into(),
            password_hash: "hash".into(),
            role: Role::parse("editor").unwrap(),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
            email: email.map(str::to_string),
        })
        .await
        .unwrap();
        repo
    }

    fn matched_user(matched: Matched) -> User {
        match matched {
            Matched::User(user) => user,
            Matched::Rejected(reason) => panic!("rejected: {reason}"),
        }
    }

    #[tokio::test]
    async fn existing_account_is_linked_by_verified_email_once() {
        let repo = repo_with_editor(Some("editor@example.com")).await;
        let first = matched_user(
            match_identity(
                &repo,
                &config(false),
                &identity("sub-1", Some("editor@example.com")),
            )
            .await
            .unwrap(),
        );
        assert_eq!(first.id, "user-1");
        // The stored link now resolves by subject even if the email is absent next time.
        let second = matched_user(
            match_identity(&repo, &config(false), &identity("sub-1", None))
                .await
                .unwrap(),
        );
        assert_eq!(second.id, "user-1");
    }

    #[tokio::test]
    async fn unknown_email_is_rejected_without_auto_provisioning() {
        let repo = repo_with_editor(None).await;
        let outcome = match_identity(
            &repo,
            &config(false),
            &identity("sub-2", Some("new@example.com")),
        )
        .await
        .unwrap();
        assert!(matches!(
            outcome,
            Matched::Rejected("no account for this email")
        ));
        assert!(repo.count_users().await.unwrap() == 1);
    }

    #[tokio::test]
    async fn unverified_email_never_matches_an_account() {
        let repo = repo_with_editor(Some("editor@example.com")).await;
        let outcome = match_identity(&repo, &config(true), &identity("sub-3", None))
            .await
            .unwrap();
        assert!(matches!(outcome, Matched::Rejected(_)));
    }

    #[tokio::test]
    async fn auto_provisioning_creates_one_non_admin_account_with_no_password_login() {
        let repo = repo_with_editor(None).await;
        let created = matched_user(
            match_identity(
                &repo,
                &config(true),
                &identity("sub-4", Some("new@example.com")),
            )
            .await
            .unwrap(),
        );
        assert_eq!(created.role.as_str(), "editor");
        assert_eq!(created.email.as_deref(), Some("new@example.com"));
        assert!(!created.role.is_admin());
        // A second sign-in with the same identity returns the same account, not a duplicate.
        let again = matched_user(
            match_identity(
                &repo,
                &config(true),
                &identity("sub-4", Some("new@example.com")),
            )
            .await
            .unwrap(),
        );
        assert_eq!(again.id, created.id);
        assert_eq!(repo.count_users().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn disabled_account_is_refused_even_when_linked() {
        let repo = repo_with_editor(Some("editor@example.com")).await;
        repo.update_user("user-1", Role::parse("editor").unwrap(), false, "2")
            .await
            .unwrap();
        let outcome = match_identity(
            &repo,
            &config(false),
            &identity("sub-5", Some("editor@example.com")),
        )
        .await
        .unwrap();
        assert!(matches!(outcome, Matched::Rejected("account is disabled")));
    }

    use crate::admin::{auth_router, AppState};
    use crate::oidc::OidcService;
    use application::ContentService;
    use axum::body::{to_bytes, Body};
    use axum::http::{header, HeaderMap, Request, StatusCode};
    use axum::Router;
    use schema::Registry;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tower::ServiceExt;

    fn oidc_service() -> OidcService {
        OidcService::new(config(true))
    }

    async fn app(oidc: Option<OidcService>) -> Router {
        let registry = Arc::new(
            Registry::from_yaml("collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n      slug: {type: slug}\n")
                .unwrap(),
        );
        let repository: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(ContentService::new(Arc::clone(&registry), repository));
        let graphql_schema = async_graphql::Schema::build(
            crate::graphql::QueryRoot,
            crate::graphql::MutationRoot,
            async_graphql::EmptySubscription,
        )
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
        let mut state = AppState::new(
            service,
            registry,
            graphql_schema,
            None,
            None,
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../themes/default/templates/record.html"),
            false,
        );
        if let Some(oidc) = oidc {
            state = state.with_oidc(oidc);
        }
        auth_router(state, false)
    }

    async fn get(router: &Router, uri: &str) -> (StatusCode, HeaderMap, String) {
        let response = router
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, headers, String::from_utf8_lossy(&body).to_string())
    }

    #[tokio::test]
    async fn sso_is_absent_when_not_configured() {
        let router = app(None).await;
        let (status, _, body) = get(&router, "/admin/login").await;
        assert_eq!(status, StatusCode::OK);
        assert!(!body.contains("/admin/oidc/login"));
        let (status, _, _) = get(&router, "/admin/oidc/login").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn sso_button_is_offered_when_configured() {
        let router = app(Some(oidc_service())).await;
        let (status, _, body) = get(&router, "/admin/login").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("href='/admin/oidc/login'"));
        assert!(body.contains("Sign in with SSO"));
    }

    #[tokio::test]
    async fn callback_without_state_creates_no_session() {
        let router = app(Some(oidc_service())).await;
        let (status, headers, body) = get(&router, "/admin/oidc/callback?code=abc").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(headers.get(header::SET_COOKIE).is_none());
        assert!(body.contains("Single sign-on did not complete"));
    }

    #[tokio::test]
    async fn provider_denial_creates_no_session() {
        let router = app(Some(oidc_service())).await;
        let (status, headers, _) =
            get(&router, "/admin/oidc/callback?error=access_denied&state=x").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(headers.get(header::SET_COOKIE).is_none());
    }
}
