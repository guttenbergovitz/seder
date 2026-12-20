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
use application::{AuthError, Role, User};
use axum::{
    extract::{Form, Path},
    http::{header, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    Extension,
};
use serde::Deserialize;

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
    error: Box<dyn std::error::Error + Send + Sync>,
) -> Response {
    if let Some(auth_error) = error.downcast_ref::<AuthError>() {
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
        Role::Admin => BadgeTone::Accent,
        Role::Editor => BadgeTone::Success,
        Role::Viewer => BadgeTone::Neutral,
        Role::Custom(_) => BadgeTone::Accent,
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
        html.push_str(&format!(
            "<label class='ui-radio-card'><input type='radio' name='{}' value='{}'{checked}><span class='ui-radio-card__body'><span class='ui-radio-card__title'>{}</span><span class='ui-radio-card__desc'>{}</span></span></label>",
            escape_html(name),
            escape_html(&candidate.slug),
            escape_html(&candidate.name),
            escape_html(description),
        ));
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
        .repository()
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
        .repository()
        .reset_user_password(&session.user_id, &password_hash, &now)
        .await
    {
        return internal_error(error);
    }

    // Re-issue a fresh session cookie so this browser remains signed in while
    // all other sessions are invalidated.
    let (raw_token, csrf_token) =
        match auth::create_browser_session(state.service.repository().as_ref(), &session.user_id)
            .await
        {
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
    let name = form.name.trim();
    if name.is_empty() || name.len() > 80 {
        return render_account_page(
            &state,
            &session,
            None,
            Some(&["Token label must be between 1 and 80 characters."]),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    match auth::create_user_api_token(state.service.repository().as_ref(), &session.user_id, name)
        .await
    {
        Ok((_, raw_token)) => {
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

pub(super) async fn revoke_own_token(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<CsrfOnlyForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let owned = match state
        .service
        .repository()
        .list_api_tokens(&session.user_id)
        .await
    {
        Ok(tokens) => tokens.iter().any(|token| token.id == id),
        Err(error) => return internal_error(error),
    };
    if !owned {
        return StatusCode::NOT_FOUND.into_response();
    }
    let now = auth::now_timestamp();
    match state.service.repository().revoke_api_token(&id, &now).await {
        Ok(_) => Redirect::to(ACCOUNT_PATH).into_response(),
        Err(error) => internal_error(error),
    }
}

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
        .repository()
        .get_user_by_id(&session.user_id)
        .await
    {
        Ok(Some(user)) => user,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let tokens = match state
        .service
        .repository()
        .list_api_tokens(&session.user_id)
        .await
    {
        Ok(tokens) => tokens,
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
    let mut tokens_body = format!(
        "<div class='ui-stack'><div class='ui-box'><form class='ui-cluster u-gap-small' method='post' action='{ACCOUNT_PATH}/tokens'><input type='hidden' name='csrf_token' value='{csrf}'><input class='ui-input ui-input--grow' type='text' name='name' placeholder='Token label (e.g. Local CLI or CI deploy)' aria-label='Token label' required maxlength='80'>{}</form></div>",
        action(ButtonVariant::Secondary, "Create token", Some(Icon::Key), true, "", ""),
    );
    if tokens.is_empty() {
        tokens_body.push_str(
            "<div class='ui-box'><p class='field-note'>You have not created any personal API tokens yet.</p></div>",
        );
    } else {
        let mut token_rows = String::new();
        for token in &tokens {
            let tid = escape_html(&token.id);
            let tname = escape_html(&token.name);
            let status_cell = if token.revoked_at.is_some() {
                badge("Revoked", BadgeTone::Danger)
            } else {
                badge("Active", BadgeTone::Success)
            };
            let action_cell = if token.revoked_at.is_none() {
                format!(
                    "<form method='post' action='{ACCOUNT_PATH}/tokens/{tid}/revoke' data-confirm='Revoke token \"{tname}\"? Applications using it will immediately lose access.'><input type='hidden' name='csrf_token' value='{csrf}'>{}</form>",
                    action(ButtonVariant::Danger, "Revoke", None, true, " button-small", ""),
                )
            } else {
                String::from("<span class='field-note'>Revoked</span>")
            };
            token_rows.push_str(&format!(
                "<tr><td><strong>{tname}</strong></td><td>{status_cell}</td><td class='ui-table__cell--mono'>{}</td><td class='ui-table__cell--actions'>{action_cell}</td></tr>",
                escape_html(&display_timestamp(&token.created_at)),
            ));
        }
        tokens_body.push_str(&format!(
            "<div class='ui-box ui-box--flush'>{}</div>",
            data_table(
                "ui-table",
                &["Label", "Status", "Created", "Action"],
                &token_rows,
            )
        ));
    }
    tokens_body.push_str("</div>");
    content.push_str(&setting_section(
        "account-tokens",
        "Personal API tokens",
        "Bearer tokens inherit your account role and can be revoked individually at any time.",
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
    let role = match Role::parse(&form.role) {
        Some(role) => {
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
        }
        None => {
            errors.push("Choose a valid role.");
            Role::Viewer
        }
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
    match state.service.repository().create_user(&user).await {
        Ok(_) => Redirect::to(USERS_PATH).into_response(),
        Err(error) => {
            if let Some(auth_error) = error.downcast_ref::<AuthError>() {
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
    let repository = state.service.repository();
    if let Err(error) = repository.set_user_email(&id, email.as_deref(), &now).await {
        return user_error_response(&state, &session, error).await;
    }
    match repository.update_user(&id, role, active, &now).await {
        Ok(_) => Redirect::to(USERS_PATH).into_response(),
        Err(error) => {
            if let Some(auth_error) = error.downcast_ref::<AuthError>() {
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
        .repository()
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
            if let Some(auth_error) = error.downcast_ref::<AuthError>() {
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

/// Legacy admin-scoped token revocation endpoint preserved for backward compatibility.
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
    let now = auth::now_timestamp();
    match state.service.repository().revoke_api_token(&id, &now).await {
        Ok(_) => Redirect::to(USERS_PATH).into_response(),
        Err(error) => internal_error(error),
    }
}

async fn render_users_page(
    state: &AppState,
    session: &AuthenticatedSession,
    status_notice: Option<&str>,
    errors: Option<&[&str]>,
    new_token: Option<&str>,
    status: StatusCode,
) -> Response {
    let users = match state.service.repository().list_users().await {
        Ok(users) => users,
        Err(error) => return internal_error(error),
    };
    let roles = match state.service.list_roles().await {
        Ok(roles) => roles,
        Err(error) => return internal_error(error),
    };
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
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{status_badge}</td><td class='ui-table__cell--actions'>{}</td></tr>",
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
        ));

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
        content.push_str(&format!(
            "<section class='ui-box ui-box--flush'>{}</section>",
            data_table("ui-table", &["User", "Role", "Status", "Action"], &rows)
        ));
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
