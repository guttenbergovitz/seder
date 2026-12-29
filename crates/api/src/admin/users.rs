//! Personal account management (`/admin/account`) and administrator user
//! directory (`/admin/settings/users`) (ADR 0066).

use super::{
    csrf_valid, display_timestamp, internal_error, session_cookie,
    ui::{
        action, admin_page, alert, badge, data_table, drawer, escape_html, identity,
        labelled_field, notice, secret_banner, setting_section, stat_grid, validation_alert,
        BadgeTone, ButtonVariant, Icon,
    },
    AppState, AuthenticatedSession,
};
use crate::auth::{self, MIN_PASSWORD_LEN};
use application::{ApiToken, AuthError, Role, RoleDefinition, User};
use axum::{
    extract::{Form, Path},
    http::{header, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    Extension,
};
use serde::Deserialize;
use std::fmt::Write as _;

pub(super) const ACCOUNT_PATH: &str = "/admin/account";
pub(super) const USERS_PATH: &str = "/admin/settings/users";

#[derive(Deserialize)]
pub(super) struct CreateUserForm {
    csrf_token: String,
    username: String,
    password: String,
    role: String,
    #[serde(default)]
    email: String,
}

#[derive(Deserialize)]
pub(super) struct UpdateUserForm {
    csrf_token: String,
    role: String,
    #[serde(default)]
    active: Option<String>,
    #[serde(default)]
    email: String,
}

/// Trims and lower-cases an optional contact email. Empty input clears it.
/// Single sign-on matches on this normalised form (ADR 0084).
fn normalise_email(raw: &str) -> Result<Option<String>, &'static str> {
    let email = raw.trim().to_ascii_lowercase();
    if email.is_empty() {
        return Ok(None);
    }
    let valid = email.len() <= 254
        && !email.contains(' ')
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if valid {
        Ok(Some(email))
    } else {
        Err("Email must be a valid address.")
    }
}

/// Renders the users page with the message for a storage conflict or missing account.
async fn user_error_response(
    state: &AppState,
    session: &AuthenticatedSession,
    error: storage::StorageError,
) -> Response {
    if let storage::StorageError::Auth(auth_error) = error {
        let message = auth_error.to_string();
        let status = if matches!(auth_error, AuthError::NotFound(_)) {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::BAD_REQUEST
        };
        return render_users_page(
            state,
            session,
            None,
            Some(&[message.as_str()]),
            None,
            status,
        )
        .await;
    }
    internal_error(error)
}

#[derive(Deserialize)]
pub(super) struct ResetPasswordForm {
    csrf_token: String,
    password: String,
}

#[derive(Deserialize)]
pub(super) struct ChangeOwnPasswordForm {
    csrf_token: String,
    current_password: String,
    new_password: String,
    confirm_password: String,
}

#[derive(Deserialize)]
pub(super) struct CreateTokenForm {
    csrf_token: String,
    name: String,
    /// [`ALL_RIGHTS`] or the slug of the role that limits the token.
    #[serde(default)]
    rights: String,
    /// A number of days, `date` or `never`.
    #[serde(default)]
    expiry: String,
    #[serde(default)]
    expires_on: String,
}

/// Form value for a token without a limit. It cannot be a role slug.
const ALL_RIGHTS: &str = "*";

const DAY_SECS: i64 = 86_400;

/// How long before its expiry a token is announced to its owner (ADR 0106).
const EXPIRY_NOTICE_SECS: i64 = 14 * DAY_SECS;

/// Reads the expiry fields into the first second at which the token is refused.
fn parse_token_expiry(
    expiry: &str,
    expires_on: &str,
    now: i64,
) -> Result<Option<i64>, &'static str> {
    match expiry {
        "never" => Ok(None),
        "30" => Ok(Some(now + 30 * DAY_SECS)),
        "90" => Ok(Some(now + 90 * DAY_SECS)),
        "365" => Ok(Some(now + 365 * DAY_SECS)),
        // The chosen day still counts, so the token ends with the following midnight.
        "date" => schema::value::unix_from_datetime(&format!("{}T00:00:00Z", expires_on.trim()))
            .map(|midnight| midnight + DAY_SECS)
            .filter(|end| *end > now)
            .map(Some)
            .ok_or("Choose an expiry date that is not in the past."),
        _ => Err("Choose when the token expires."),
    }
}

/// Reads the rights field. `None` grants all rights of the owner.
fn parse_token_rights(
    rights: &str,
    roles: &[RoleDefinition],
) -> Result<Option<Role>, &'static str> {
    if rights == ALL_RIGHTS {
        return Ok(None);
    }
    roles
        .iter()
        .filter(|role| !role.is_admin)
        .find(|role| role.slug == rights)
        .and_then(|role| Role::parse(&role.slug))
        .map(Some)
        .ok_or("Choose what the token may do.")
}

fn token_form(csrf: &str, roles: &[RoleDefinition]) -> String {
    let options =
        roles
            .iter()
            .filter(|role| !role.is_admin)
            .fold(String::new(), |mut out, role| {
                let selected = if role.slug == "viewer" {
                    " selected"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "<option value='{}'{selected}>Only what {} may do</option>",
                    escape_html(&role.slug),
                    escape_html(&role.name),
                );
                out
            });
    format!(
        "<div class='ui-box'><form class='ui-stack' method='post' action='{ACCOUNT_PATH}/tokens'>\
          <input type='hidden' name='csrf_token' value='{csrf}'>\
          {}<input id='token-name' class='ui-input' type='text' name='name' placeholder='e.g. Local CLI or CI deploy' required maxlength='80'></div>\
          {}<select id='token-rights' class='ui-select' name='rights' aria-describedby='token-rights-note'>{options}<option value='{ALL_RIGHTS}'>Everything I may do</option></select>\
          <p class='field-note' id='token-rights-note'>A token can never do more than you.</p></div>\
          {}<select id='token-expiry' class='ui-select' name='expiry'><option value='30'>In 30 days</option><option value='90' selected>In 90 days</option><option value='365'>In one year</option><option value='date'>On a chosen date</option><option value='never'>Never</option></select></div>\
          {}<input id='token-expires-on' class='ui-input' type='date' name='expires_on' aria-describedby='token-expires-on-note'><p class='field-note' id='token-expires-on-note'>The token works until the end of this day (UTC).</p></div>\
          <div class='ui-cluster u-gap-small'>{}</div>\
        </form></div>",
        labelled_field("token-name", "Token label", "", ""),
        labelled_field("token-rights", "Rights", "", ""),
        labelled_field("token-expiry", "Expires", "", ""),
        labelled_field("token-expires-on", "Expiry date", " token-expiry-date", ""),
        action(ButtonVariant::Secondary, "Create token", Some(Icon::Key), true, "", ""),
    )
}

/// Lists tokens with a revoke button each. Revoking posts to `{base}/tokens/{id}/revoke`.
fn token_table(
    tokens: &[&ApiToken],
    roles: &[RoleDefinition],
    class: &str,
    base: &str,
    csrf: &str,
    now: i64,
) -> String {
    let mut rows = String::new();
    for token in tokens {
        let name = escape_html(&token.name);
        let rights = token.role.as_ref().map_or("All rights", |role| {
            roles
                .iter()
                .find(|known| known.slug == role.as_str())
                .map_or(role.as_str(), |known| known.name.as_str())
        });
        let expires = token.expires_at.map_or_else(
            || "Never".to_string(),
            |at| display_timestamp(&at.to_string()),
        );
        let active = token.revoked_at.is_none() && !token.is_expired(now);
        let status = if token.revoked_at.is_some() {
            badge("Revoked", BadgeTone::Danger)
        } else if token.is_expired(now) {
            badge("Expired", BadgeTone::Danger)
        } else if token.is_expired(now + EXPIRY_NOTICE_SECS) {
            badge("Expires soon", BadgeTone::Accent)
        } else {
            badge("Active", BadgeTone::Success)
        };
        let revoke = if active {
            format!(
                "<form method='post' action='{base}/tokens/{}/revoke' data-confirm='Revoke token \"{name}\"? Applications using it will immediately lose access.'><input type='hidden' name='csrf_token' value='{csrf}'>{}</form>",
                escape_html(&token.id),
                action(ButtonVariant::Danger, "Revoke", None, true, " button-small", &format!(" aria-label='Revoke {name}'")),
            )
        } else {
            String::new()
        };
        let _ = write!(rows, "<tr><th scope='row' data-label='Label'>{name}<br><span class='field-note'>Created {}</span></th><td data-label='Rights'>{}</td><td data-label='Status'>{status}</td><td class='ui-table__cell--mono' data-label='Expires'>{}</td><td class='ui-table__cell--actions' data-label=''>{revoke}</td></tr>",
            escape_html(&display_timestamp(&token.created_at)),
            escape_html(rights),
            escape_html(&expires),
        );
    }
    data_table(
        class,
        &["Label", "Rights", "Status", "Expires", "Action"],
        &rows,
    )
}

/// Records who created or revoked which token. The secret is never part of the event.
async fn audit_token(
    state: &AppState,
    session: &AuthenticatedSession,
    event: &str,
    token: &ApiToken,
) {
    let identity = state.service.identity();
    let username = |found: storage::StorageResult<Option<User>>, id: &str| {
        found
            .ok()
            .flatten()
            .map_or_else(|| id.to_string(), |user| user.username)
    };
    let actor = username(
        identity.get_user_by_id(&session.user_id).await,
        &session.user_id,
    );
    let owner = username(
        identity.get_user_by_id(&token.user_id).await,
        &token.user_id,
    );
    state
        .service
        .record_audit(
            Some(&session.user_id),
            &actor,
            event,
            "api_tokens",
            &token.name,
            serde_json::json!({
                "id": token.id,
                "owner": owner,
                "role": token.role.as_ref().map(Role::as_str),
                "expires_at": token.expires_at,
            }),
        )
        .await;
}

/// Warnings on the start page about the visitor's own tokens that expire soon (ADR 0106).
pub(super) async fn expiring_token_notices(
    state: &AppState,
    session: &AuthenticatedSession,
) -> String {
    let tokens = match state
        .service
        .identity()
        .list_api_tokens(Some(&session.user_id))
        .await
    {
        Ok(tokens) => tokens,
        Err(error) => {
            tracing::error!(error = %error, "API tokens could not be read");
            return String::new();
        }
    };
    let now = auth::now_unix();
    tokens
        .iter()
        .filter(|token| {
            token.revoked_at.is_none()
                && !token.is_expired(now)
                && token.is_expired(now + EXPIRY_NOTICE_SECS)
        })
        .filter_map(|token| token.expires_at.map(|at| (token, at)))
        .fold(String::new(), |mut out, (token, at)| {
            out.push_str(&alert(
                "",
                &format!(
                    "Your API token \"{}\" expires on {}. Create a new one under My account, then revoke this one.",
                    token.name,
                    display_timestamp(&at.to_string()),
                ),
            ));
            out
        })
}

#[derive(Deserialize)]
pub(super) struct CsrfOnlyForm {
    csrf_token: String,
}

fn require_admin(session: &AuthenticatedSession) -> Option<Response> {
    if session.role.can_manage_users() {
        None
    } else {
        Some((StatusCode::FORBIDDEN, "Administrator access required.").into_response())
    }
}

fn role_tone(role: &Role) -> BadgeTone {
    match role {
        Role::Admin | Role::Custom(_) => BadgeTone::Accent,
        Role::Editor => BadgeTone::Success,
        Role::Viewer => BadgeTone::Neutral,
    }
}

fn role_description(role: &Role) -> &'static str {
    match role {
        Role::Admin => {
            "Full workspace access, including user accounts, schema settings, and audit logs."
        }
        Role::Editor => {
            "Create, edit, schedule, and publish content across collections and vocabularies."
        }
        Role::Viewer => "Read-only access to drafts and the editorial workspace.",
        Role::Custom(_) => "Custom workspace role with tailored collection and field permissions.",
    }
}

fn render_role_radio_cards(
    name: &str,
    selected: &Role,
    roles: &[storage::RoleDefinition],
) -> String {
    let mut html =
        String::from("<fieldset class='ui-radio-cards'><legend class='field-label'>Role</legend>");
    for candidate in roles {
        let checked = if candidate.slug == selected.as_str() {
            " checked"
        } else {
            ""
        };
        let description = if candidate.description.is_empty() {
            "Custom role"
        } else {
            candidate.description.as_str()
        };
        let _ = write!(html, "<label class='ui-radio-card'><input type='radio' name='{}' value='{}'{checked}><span class='ui-radio-card__body'><span class='ui-radio-card__title'>{}</span><span class='ui-radio-card__desc'>{}</span></span></label>",
            escape_html(name),
            escape_html(&candidate.slug),
            escape_html(&candidate.name),
            escape_html(description),
        );
    }
    html.push_str("</fieldset>");
    html
}

// ---------------------------------------------------------------------------
// Personal account (`/admin/account`) — available to every signed-in user
// ---------------------------------------------------------------------------

pub(super) async fn account_page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    render_account_page(&state, &session, None, None, None, StatusCode::OK).await
}

pub(super) async fn change_own_password(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<ChangeOwnPasswordForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut errors = Vec::new();
    if form.current_password.is_empty() {
        errors.push("Enter your current password.");
    }
    if form.new_password.len() < MIN_PASSWORD_LEN {
        errors.push("New password must be at least 8 characters long.");
    }
    if form.new_password != form.confirm_password {
        errors.push("New password and confirmation do not match.");
    }
    if !errors.is_empty() {
        return render_account_page(
            &state,
            &session,
            None,
            Some(&errors),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    let user = match state
        .service
        .identity()
        .get_user_by_id(&session.user_id)
        .await
    {
        Ok(Some(user)) => user,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let verified = match auth::verify_password(user.password_hash, form.current_password).await {
        Ok(valid) => valid,
        Err(error) => return internal_error(error),
    };
    if !verified {
        return render_account_page(
            &state,
            &session,
            None,
            Some(&["Your current password is incorrect."]),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    let password_hash = match auth::hash_password(form.new_password).await {
        Ok(hash) => hash,
        Err(error) => return internal_error(error),
    };
    let now = auth::now_timestamp();
    if let Err(error) = state
        .service
        .identity()
        .reset_user_password(&session.user_id, &password_hash, &now)
        .await
    {
        return internal_error(error);
    }

    // Re-issue a fresh session cookie so this browser remains signed in while
    // all other sessions are invalidated.
    let (raw_token, csrf_token) =
        match auth::create_browser_session(state.service.identity(), &session.user_id).await {
            Ok(created) => created,
            Err(error) => return internal_error(error),
        };
    let refreshed = AuthenticatedSession {
        token_hash: auth::hash_token(&raw_token),
        user_id: session.user_id.clone(),
        role: session.role.clone(),
        csrf_token,
    };
    let mut response = render_account_page(
        &state,
        &refreshed,
        Some("Password updated. Other active sessions have been signed out."),
        None,
        None,
        StatusCode::OK,
    )
    .await;
    let cookie = session_cookie(&raw_token, true, state.secure_cookie);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

pub(super) async fn create_own_token(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<CreateTokenForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let roles = match state.service.list_roles().await {
        Ok(roles) => roles,
        Err(error) => return internal_error(error),
    };
    let name = form.name.trim();
    let mut errors = Vec::new();
    if name.is_empty() || name.len() > 80 {
        errors.push("Token label must be between 1 and 80 characters.");
    }
    let rights = parse_token_rights(&form.rights, &roles).unwrap_or_else(|message| {
        errors.push(message);
        None
    });
    let expires_at = parse_token_expiry(&form.expiry, &form.expires_on, auth::now_unix())
        .unwrap_or_else(|message| {
            errors.push(message);
            None
        });
    if !errors.is_empty() {
        return render_account_page(
            &state,
            &session,
            None,
            Some(&errors),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    match auth::create_user_api_token(
        state.service.identity(),
        &session.user_id,
        name,
        rights,
        expires_at,
    )
    .await
    {
        Ok((token, raw_token)) => {
            audit_token(&state, &session, "create_api_token", &token).await;
            render_account_page(
                &state,
                &session,
                None,
                None,
                Some(&raw_token),
                StatusCode::CREATED,
            )
            .await
        }
        Err(error) => internal_error(error),
    }
}

/// Revokes one of `tokens` and records it.
async fn revoke_listed(
    state: &AppState,
    session: &AuthenticatedSession,
    tokens: storage::StorageResult<Vec<ApiToken>>,
    id: &str,
    back: &str,
) -> Response {
    let token = match tokens {
        Ok(tokens) => tokens.into_iter().find(|token| token.id == id),
        Err(error) => return internal_error(error),
    };
    let Some(token) = token else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let now = auth::now_timestamp();
    match state.service.identity().revoke_api_token(id, &now).await {
        Ok(revoked) => {
            if revoked {
                audit_token(state, session, "revoke_api_token", &token).await;
            }
            Redirect::to(back).into_response()
        }
        Err(error) => internal_error(error),
    }
}

pub(super) async fn revoke_own_token(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<CsrfOnlyForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let own = state
        .service
        .identity()
        .list_api_tokens(Some(&session.user_id))
        .await;
    revoke_listed(&state, &session, own, &id, ACCOUNT_PATH).await
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn render_account_page(
    state: &AppState,
    session: &AuthenticatedSession,
    status_notice: Option<&str>,
    errors: Option<&[&str]>,
    new_token: Option<&str>,
    status: StatusCode,
) -> Response {
    let user = match state
        .service
        .identity()
        .get_user_by_id(&session.user_id)
        .await
    {
        Ok(Some(user)) => user,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let tokens = match state
        .service
        .identity()
        .list_api_tokens(Some(&session.user_id))
        .await
    {
        Ok(tokens) => tokens,
        Err(error) => return internal_error(error),
    };
    let roles = match state.service.list_roles().await {
        Ok(roles) => roles,
        Err(error) => return internal_error(error),
    };
    let csrf = escape_html(&session.csrf_token);
    let mut content = String::from(
        "<div class='page-header'><div class='page-heading'><h1>My account</h1><p class='dashboard-subtitle'>Manage your personal profile, sign-in security, and API access tokens.</p></div></div><div class='ui-stack u-gap-large'>",
    );
    if let Some(message) = status_notice {
        content.push_str(&notice(message));
    }
    if let Some(token) = new_token {
        content.push_str(&secret_banner(
            "New personal API token",
            "Copy this token now — for security, it will not be shown again.",
            token,
        ));
    }
    if let Some(errors) = errors {
        content.push_str(&validation_alert(errors));
    }

    // 1. Profile summary
    let role_badge = badge(user.role.label(), role_tone(&user.role));
    let status_badge = if user.active {
        badge("Active", BadgeTone::Success)
    } else {
        badge("Disabled", BadgeTone::Danger)
    };
    let profile_body = format!(
        "<div class='ui-box ui-stack'>{}<hr class='ui-divider'><p class='field-note'>{}</p><p class='field-note'>Account created {} · Last updated {}</p></div>",
        identity(
            &user.username,
            &format!("User ID {}", &user.id[..user.id.len().min(8)]),
            &format!("{role_badge} {status_badge}"),
            false,
        ),
        role_description(&user.role),
        escape_html(&display_timestamp(&user.created_at)),
        escape_html(&display_timestamp(&user.updated_at)),
    );
    content.push_str(&setting_section(
        "account-profile",
        "Profile",
        "Your identity across revisions, publishing history, and audit trails.",
        &profile_body,
    ));

    // 2. Password & security
    let mut password_body = format!(
        "<div class='ui-box'><form class='ui-stack' method='post' action='{ACCOUNT_PATH}/password'><input type='hidden' name='csrf_token' value='{csrf}'>{}<input id='current-password' class='ui-input' type='password' name='current_password' autocomplete='current-password' required></div>{}<input id='new-password' class='ui-input' type='password' name='new_password' autocomplete='new-password' minlength='{MIN_PASSWORD_LEN}' required></div>{}<input id='confirm-password' class='ui-input' type='password' name='confirm_password' autocomplete='new-password' minlength='{MIN_PASSWORD_LEN}' required></div><div>{}</div></form></div>",
        labelled_field("current-password", "Current password", "", ""),
        labelled_field("new-password", "New password (at least 8 characters)", "", ""),
        labelled_field("confirm-password", "Confirm new password", "", ""),
        action(ButtonVariant::Primary, "Update password", Some(Icon::Check), true, "", ""),
    );
    password_body
        .push_str(&super::second_factor::account_box(state, &user, &session.csrf_token).await);
    content.push_str(&setting_section(
        "account-security",
        "Password & security",
        "Changing your password immediately signs out all other active sessions.",
        &password_body,
    ));

    // 3. Personal API tokens
    let mut tokens_body = format!("<div class='ui-stack'>{}", token_form(&csrf, &roles));
    if tokens.is_empty() {
        tokens_body.push_str(
            "<div class='ui-box'><p class='field-note'>You have not created any personal API tokens yet.</p></div>",
        );
    } else {
        let _ = write!(
            tokens_body,
            "<div class='ui-box ui-box--flush'>{}</div>",
            token_table(
                &tokens.iter().collect::<Vec<_>>(),
                &roles,
                "ui-table ui-table--stacked",
                ACCOUNT_PATH,
                &csrf,
                auth::now_unix(),
            )
        );
    }
    tokens_body.push_str("</div>");
    content.push_str(&setting_section(
        "account-tokens",
        "Personal API tokens",
        "A token lets a program use the API in your name. Give each program its own, with only the rights it needs.",
        &tokens_body,
    ));
    content.push_str("</div>");

    (
        status,
        Html(admin_page(
            &state.registry,
            &session.role,
            &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
            Some("/account"),
            "My account",
            &content,
            &session.csrf_token,
        )),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Administrator user directory (`/admin/settings/users`)
// ---------------------------------------------------------------------------

pub(super) async fn page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    render_users_page(&state, &session, None, None, None, StatusCode::OK).await
}

pub(super) async fn create(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<CreateUserForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let username = form.username.trim();
    let mut errors = Vec::new();
    if username.is_empty() || username.len() > 80 {
        errors.push("Username must be between 1 and 80 characters.");
    }
    let email = match normalise_email(&form.email) {
        Ok(email) => email,
        Err(message) => {
            errors.push(message);
            None
        }
    };
    if form.password.len() < MIN_PASSWORD_LEN {
        errors.push("Password must be at least 8 characters long.");
    }
    let role = if let Some(role) = Role::parse(&form.role) {
        let exists = role.is_system()
            || state
                .service
                .get_role(role.as_str())
                .await
                .ok()
                .flatten()
                .is_some();
        if exists {
            role
        } else {
            errors.push("Choose an existing workspace role.");
            Role::Viewer
        }
    } else {
        errors.push("Choose a valid role.");
        Role::Viewer
    };
    if !errors.is_empty() {
        return render_users_page(
            &state,
            &session,
            None,
            Some(&errors),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let password_hash = match auth::hash_password(form.password).await {
        Ok(hash) => hash,
        Err(error) => return internal_error(error),
    };
    let id = match auth::random_hex(16) {
        Ok(id) => id,
        Err(error) => return internal_error(error),
    };
    let now = auth::now_timestamp();
    let user = User {
        email,
        id,
        username: username.to_string(),
        password_hash,
        role,
        active: true,
        created_at: now.clone(),
        updated_at: now,
    };
    match state.service.identity().create_user(&user).await {
        Ok(_) => Redirect::to(USERS_PATH).into_response(),
        Err(error) => {
            if let storage::StorageError::Auth(auth_error) = error {
                let message = auth_error.to_string();
                return render_users_page(
                    &state,
                    &session,
                    None,
                    Some(&[message.as_str()]),
                    None,
                    StatusCode::BAD_REQUEST,
                )
                .await;
            }
            internal_error(error)
        }
    }
}

pub(super) async fn update(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<UpdateUserForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(role) = Role::parse(&form.role) else {
        return render_users_page(
            &state,
            &session,
            None,
            Some(&["Choose a valid role."]),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    };
    if !role.is_system()
        && state
            .service
            .get_role(role.as_str())
            .await
            .ok()
            .flatten()
            .is_none()
    {
        return render_users_page(
            &state,
            &session,
            None,
            Some(&["Choose an existing workspace role."]),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let email = match normalise_email(&form.email) {
        Ok(email) => email,
        Err(message) => {
            return render_users_page(
                &state,
                &session,
                None,
                Some(&[message]),
                None,
                StatusCode::BAD_REQUEST,
            )
            .await;
        }
    };
    let active = form.active.as_deref() == Some("true");
    let now = auth::now_timestamp();
    let repository = state.service.identity();
    if let Err(error) = repository.set_user_email(&id, email.as_deref(), &now).await {
        return user_error_response(&state, &session, error).await;
    }
    match repository.update_user(&id, role, active, &now).await {
        Ok(_) => Redirect::to(USERS_PATH).into_response(),
        Err(error) => {
            if let storage::StorageError::Auth(auth_error) = error {
                let message = auth_error.to_string();
                let status = if matches!(auth_error, AuthError::NotFound(_)) {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::BAD_REQUEST
                };
                return render_users_page(
                    &state,
                    &session,
                    None,
                    Some(&[message.as_str()]),
                    None,
                    status,
                )
                .await;
            }
            internal_error(error)
        }
    }
}

pub(super) async fn reset_password(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<ResetPasswordForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if form.password.len() < MIN_PASSWORD_LEN {
        return render_users_page(
            &state,
            &session,
            None,
            Some(&["Password must be at least 8 characters long."]),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let password_hash = match auth::hash_password(form.password).await {
        Ok(hash) => hash,
        Err(error) => return internal_error(error),
    };
    let now = auth::now_timestamp();
    match state
        .service
        .identity()
        .reset_user_password(&id, &password_hash, &now)
        .await
    {
        Ok(()) => {
            render_users_page(
                &state,
                &session,
                Some("Password updated and active sessions revoked for that account."),
                None,
                None,
                StatusCode::OK,
            )
            .await
        }
        Err(error) => {
            if let storage::StorageError::Auth(auth_error) = error {
                let message = auth_error.to_string();
                return render_users_page(
                    &state,
                    &session,
                    None,
                    Some(&[message.as_str()]),
                    None,
                    StatusCode::NOT_FOUND,
                )
                .await;
            }
            internal_error(error)
        }
    }
}

/// Legacy admin-scoped token endpoint preserved for backward compatibility.
pub(super) async fn create_token(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<CreateTokenForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    create_own_token(Extension(state), Extension(session), Form(form)).await
}

/// Revokes a token of any account.
pub(super) async fn revoke_token(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<CsrfOnlyForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let all = state.service.identity().list_api_tokens(None).await;
    revoke_listed(&state, &session, all, &id, USERS_PATH).await
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn render_users_page(
    state: &AppState,
    session: &AuthenticatedSession,
    status_notice: Option<&str>,
    errors: Option<&[&str]>,
    new_token: Option<&str>,
    status: StatusCode,
) -> Response {
    let users = match state.service.identity().list_users().await {
        Ok(users) => users,
        Err(error) => return internal_error(error),
    };
    let roles = match state.service.list_roles().await {
        Ok(roles) => roles,
        Err(error) => return internal_error(error),
    };
    let tokens = match state.service.identity().list_api_tokens(None).await {
        Ok(tokens) => tokens,
        Err(error) => return internal_error(error),
    };
    let now = auth::now_unix();
    let role_names: std::collections::HashMap<&str, &str> = roles
        .iter()
        .map(|r| (r.slug.as_str(), r.name.as_str()))
        .collect();
    let csrf = escape_html(&session.csrf_token);
    let total_users = users.len();
    let admin_count = users.iter().filter(|u| u.role == Role::Admin).count();
    let active_count = users.iter().filter(|u| u.active).count();
    let disabled_count = total_users.saturating_sub(active_count);

    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><h1>Users &amp; access</h1><p class='dashboard-subtitle'>Manage workspace accounts, roles, and access status. Looking for your own password or API tokens? <a class='ui-link' href='{ACCOUNT_PATH}'>Open My account</a>.</p></div><div class='page-actions'>{}</div></div><div class='ui-stack u-gap-large'>",
        action(
            ButtonVariant::Primary,
            "Add user",
            Some(Icon::Plus),
            false,
            "",
            " data-open-dialog='add-user-drawer' aria-haspopup='dialog'",
        ),
    );
    if let Some(message) = status_notice {
        content.push_str(&notice(message));
    }
    if let Some(token) = new_token {
        content.push_str(&secret_banner(
            "New personal API token",
            "Copy this token now — for security, it will not be shown again.",
            token,
        ));
    }
    if let Some(errors) = errors {
        content.push_str(&validation_alert(errors));
    }

    content.push_str(&stat_grid(
        "User summary",
        &[
            ("Total users", total_users.to_string(), None),
            ("Administrators", admin_count.to_string(), None),
            ("Active", active_count.to_string(), None),
            ("Disabled", disabled_count.to_string(), None),
        ],
    ));

    let mut rows = String::new();
    let mut drawers = String::new();
    for user in &users {
        let id = escape_html(&user.id);
        let username = escape_html(&user.username);
        let you_badge = if user.id == session.user_id {
            badge("You", BadgeTone::Neutral)
        } else {
            String::new()
        };
        let status_badge = if user.active {
            badge("Active", BadgeTone::Success)
        } else {
            badge("Disabled", BadgeTone::Danger)
        };
        let drawer_id = format!("manage-user-{id}");
        let _ = write!(rows, "<tr><td>{}</td><td>{}</td><td>{status_badge}</td><td class='ui-table__cell--actions'>{}</td></tr>",
            identity(
                &user.username,
                &format!("Updated {}", display_timestamp(&user.updated_at)),
                &you_badge,
                true,
            ),
            badge(
                role_names
                    .get(user.role.as_str())
                    .copied()
                    .unwrap_or_else(|| user.role.label()),
                role_tone(&user.role),
            ),
            action(
                ButtonVariant::Secondary,
                "Manage",
                None,
                false,
                " button-small",
                &format!(" data-open-dialog='{drawer_id}' aria-haspopup='dialog'"),
            ),
        );

        let user_tokens: Vec<&ApiToken> = tokens
            .iter()
            .filter(|token| {
                token.user_id == user.id && token.revoked_at.is_none() && !token.is_expired(now)
            })
            .collect();
        let token_list = if user_tokens.is_empty() {
            "<p class='field-note'>No active tokens.</p>".to_string()
        } else {
            token_table(
                &user_tokens,
                &roles,
                "ui-table ui-table--stacked",
                USERS_PATH,
                &csrf,
                now,
            )
            .replacen(
                "ui-table-scroll",
                "ui-table-scroll ui-table-scroll--stacked",
                1,
            )
        };
        let checked = if user.active { " checked" } else { "" };
        let drawer_body = format!(
            "<div class='ui-stack u-gap-large'>\
            <form class='ui-stack' method='post' action='{USERS_PATH}/{id}/update'>\
              <input type='hidden' name='csrf_token' value='{csrf}'>\
              {}<input id='edit-email-{id}' class='ui-input' type='email' name='email' autocomplete='off' maxlength='254' value='{}'></div>\
              {}\
              <label class='ui-choice'><input type='checkbox' name='active' value='true'{checked}><span>Account active — allow sign-in</span></label>\
              <p class='field-note'>Disabled accounts cannot sign in and any active sessions are revoked.</p>\
              <div class='ui-cluster u-gap-small'>{}</div>\
            </form>\
            <hr class='ui-divider'>\
            <form class='ui-stack' method='post' action='{USERS_PATH}/{id}/password'>\
              <input type='hidden' name='csrf_token' value='{csrf}'>\
              <h3>Reset password</h3>\
              <p class='field-note'>Setting a new password immediately signs {username} out of all active sessions.</p>\
              {}<input id='reset-pw-{id}' class='ui-input' type='password' name='password' minlength='{MIN_PASSWORD_LEN}' autocomplete='new-password' placeholder='At least 8 characters' required></div>\
              <div class='ui-cluster u-gap-small'>{}</div>\
            </form>\
            <hr class='ui-divider'>\
            <section class='ui-stack'><h3>API tokens</h3>{token_list}</section>\
            </div>",
            labelled_field(&format!("edit-email-{id}"), "Email (single sign-on match)", "", ""),
            escape_html(user.email.as_deref().unwrap_or("")),
            render_role_radio_cards("role", &user.role, &roles),
            action(ButtonVariant::Primary, "Save changes", Some(Icon::Check), true, "", ""),
            labelled_field(&format!("reset-pw-{id}"), "New password", "", ""),
            action(ButtonVariant::Secondary, "Reset password", Some(Icon::Key), true, "", ""),
        );
        drawers.push_str(&drawer(
            &drawer_id,
            &format!("{drawer_id}-title"),
            &format!("Manage {}", user.username),
            Some(&format!(
                "{} · Created {}",
                user.role.label(),
                display_timestamp(&user.created_at)
            )),
            "",
            &drawer_body,
        ));
    }

    if users.is_empty() {
        content.push_str(&alert("", "No user accounts exist yet."));
    } else {
        let _ = write!(
            content,
            "<section class='ui-box ui-box--flush'>{}</section>",
            data_table("ui-table", &["User", "Role", "Status", "Action"], &rows)
        );
    }
    content.push_str("</div>");

    let add_user_body = format!(
        "<form class='ui-stack' method='post' action='{USERS_PATH}/create'>\
          <input type='hidden' name='csrf_token' value='{csrf}'>\
          {}<input id='new-username' class='ui-input' type='text' name='username' autocomplete='off' placeholder='e.g. ada.lovelace' required maxlength='80'></div>\
          {}<input id='new-password' class='ui-input' type='password' name='password' autocomplete='new-password' placeholder='At least 8 characters' required minlength='{MIN_PASSWORD_LEN}'></div>\
          {}<input id='new-email' class='ui-input' type='email' name='email' autocomplete='off' placeholder='Optional, for single sign-on' maxlength='254'></div>\
          {}\
          <div class='ui-cluster u-gap-small'>{}<button type='button' class='button button-secondary' data-close-dialog>Cancel</button></div>\
        </form>",
        labelled_field("new-username", "Username", "", ""),
        labelled_field("new-password", "Initial password", "", ""),
        labelled_field("new-email", "Email (optional)", "", ""),
        render_role_radio_cards("role", &Role::Editor, &roles),
        action(ButtonVariant::Primary, "Create user", Some(Icon::Plus), true, "", ""),
    );
    drawers.push_str(&drawer(
        "add-user-drawer",
        "add-user-drawer-title",
        "Add user",
        Some("Create a new workspace account and assign its role."),
        "",
        &add_user_body,
    ));
    content.push_str(&drawers);

    (
        status,
        Html(admin_page(
            &state.registry,
            &session.role,
            &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
            Some("/settings/users"),
            "Users & access",
            &content,
            &session.csrf_token,
        )),
    )
        .into_response()
}

#[cfg(test)]
mod token_form_tests {
    use super::{parse_token_expiry, DAY_SECS};

    #[test]
    fn expiry_is_a_deliberate_choice_and_never_in_the_past() {
        // 2026-12-29T12:00:00Z
        let now = 1_798_545_600;
        assert_eq!(parse_token_expiry("never", "", now), Ok(None));
        assert_eq!(
            parse_token_expiry("90", "", now),
            Ok(Some(now + 90 * DAY_SECS))
        );
        assert_eq!(
            parse_token_expiry("date", "2026-12-29", now),
            Ok(Some(now + DAY_SECS / 2)),
            "the chosen day still counts"
        );
        for (expiry, date) in [
            ("", ""),
            ("0", ""),
            ("date", ""),
            ("date", "2026-12-28"),
            ("date", "2026-02-30"),
        ] {
            assert!(
                parse_token_expiry(expiry, date, now).is_err(),
                "{expiry} {date}"
            );
        }
    }
}

#[cfg(test)]
mod email_tests {
    use super::normalise_email;

    #[test]
    fn email_is_trimmed_lowercased_and_optional() {
        assert_eq!(
            normalise_email("  Ada@Example.COM ").unwrap().as_deref(),
            Some("ada@example.com")
        );
        assert_eq!(normalise_email("   ").unwrap(), None);
    }

    #[test]
    fn malformed_email_is_rejected() {
        for bad in [
            "no-at-sign",
            "@example.com",
            "ada@",
            "ada@localhost",
            "a b@example.com",
            "ada@.example.com",
        ] {
            assert!(normalise_email(bad).is_err(), "{bad} should be rejected");
        }
    }
}
