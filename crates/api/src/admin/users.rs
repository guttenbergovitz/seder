//! Administrator account management and personal API tokens (ADR 0066).

use super::{
    csrf_valid, display_timestamp, internal_error,
    ui::{
        action, admin_page, alert, badge, data_table, escape_html, labelled_field, panel_start,
        validation_alert, BadgeTone, ButtonVariant, Icon,
    },
    AppState, AuthenticatedSession,
};
use crate::auth::{self, MIN_PASSWORD_LEN};
use application::{AuthError, Role, User};
use axum::{
    extract::{Form, Path},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    Extension,
};
use serde::Deserialize;

pub(super) const USERS_PATH: &str = "/admin/settings/users";

#[derive(Deserialize)]
pub(super) struct CreateUserForm {
    csrf_token: String,
    username: String,
    password: String,
    role: String,
}

#[derive(Deserialize)]
pub(super) struct UpdateUserForm {
    csrf_token: String,
    role: String,
    #[serde(default)]
    active: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ResetPasswordForm {
    csrf_token: String,
    password: String,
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

pub(super) async fn page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    render_page(&state, &session, None, None, None, StatusCode::OK).await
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
    if form.password.len() < MIN_PASSWORD_LEN {
        errors.push("Password must be at least 8 characters long.");
    }
    let role = match Role::parse(&form.role) {
        Some(role) => role,
        None => {
            errors.push("Choose a supported role (admin, editor or viewer).");
            Role::Viewer
        }
    };
    if !errors.is_empty() {
        return render_page(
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
                return render_page(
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
        return render_page(
            &state,
            &session,
            None,
            Some(&["Choose a supported role (admin, editor or viewer)."]),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    };
    let active = form.active.as_deref() == Some("true");
    let now = auth::now_timestamp();
    match state
        .service
        .repository()
        .update_user(&id, role, active, &now)
        .await
    {
        Ok(_) => Redirect::to(USERS_PATH).into_response(),
        Err(error) => {
            if let Some(auth_error) = error.downcast_ref::<AuthError>() {
                let message = auth_error.to_string();
                let status = if matches!(auth_error, AuthError::NotFound(_)) {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::BAD_REQUEST
                };
                return render_page(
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
        return render_page(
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
            render_page(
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
                return render_page(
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

pub(super) async fn create_token(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<CreateTokenForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let name = form.name.trim();
    if name.is_empty() || name.len() > 80 {
        return render_page(
            &state,
            &session,
            None,
            Some(&["Token name must be between 1 and 80 characters."]),
            None,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    match auth::create_user_api_token(state.service.repository().as_ref(), &session.user_id, name)
        .await
    {
        Ok((_, raw_token)) => {
            render_page(
                &state,
                &session,
                Some("API token created. Copy it now — it will not be shown again."),
                None,
                Some(&raw_token),
                StatusCode::CREATED,
            )
            .await
        }
        Err(error) => internal_error(error),
    }
}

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

async fn render_page(
    state: &AppState,
    session: &AuthenticatedSession,
    notice: Option<&str>,
    errors: Option<&[&str]>,
    new_token: Option<&str>,
    status: StatusCode,
) -> Response {
    let users = match state.service.repository().list_users().await {
        Ok(users) => users,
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
    let mut content = String::new();
    content.push_str("<div class='ui-stack'>");
    if let Some(message) = notice {
        content.push_str(&format!(
            "<div class='ui-box ui-box--raised'><p>{}</p></div>",
            escape_html(message)
        ));
    }
    if let Some(token) = new_token {
        content.push_str(&format!(
            "<div class='ui-box ui-box--raised'><strong>New bearer token:</strong> <code>{}</code></div>",
            escape_html(token)
        ));
    }
    if let Some(errors) = errors {
        content.push_str(&validation_alert(errors));
    }

    // 1. Existing accounts table
    content.push_str(&panel_start(
        "users-list",
        "Accounts",
        Some(&format!("{} accounts", users.len())),
    ));
    let mut rows = String::new();
    for user in &users {
        let id = escape_html(&user.id);
        let username = escape_html(&user.username);
        let role_tone = match user.role {
            Role::Admin => BadgeTone::Accent,
            Role::Editor => BadgeTone::Success,
            Role::Viewer => BadgeTone::Neutral,
        };
        let status_badge = if user.active {
            badge("Active", BadgeTone::Success)
        } else {
            badge("Disabled", BadgeTone::Danger)
        };
        let role_options = [Role::Admin, Role::Editor, Role::Viewer]
            .into_iter()
            .map(|candidate| {
                format!(
                    "<option value='{}'{}>{}</option>",
                    candidate.as_str(),
                    if candidate == user.role {
                        " selected"
                    } else {
                        ""
                    },
                    candidate.label()
                )
            })
            .collect::<String>();
        let checked = if user.active { " checked" } else { "" };
        rows.push_str(&format!(
            "<tr><td><strong>{username}</strong><br><small>{}</small></td><td>{} {status_badge}</td><td><form class='ui-cluster u-gap-small' method='post' action='{USERS_PATH}/{id}/update'><input type='hidden' name='csrf_token' value='{csrf}'><select name='role' aria-label='Role for {username}'>{role_options}</select><label class='ui-choice'><input type='checkbox' name='active' value='true'{checked}><span>Active</span></label>{}</form></td><td><form class='ui-cluster u-gap-small' method='post' action='{USERS_PATH}/{id}/password'><input type='hidden' name='csrf_token' value='{csrf}'><input type='password' name='password' minlength='{MIN_PASSWORD_LEN}' placeholder='New password' aria-label='New password for {username}' required>{}</form></td></tr>",
            escape_html(&display_timestamp(&user.updated_at)),
            badge(user.role.label(), role_tone),
            action(ButtonVariant::Secondary, "Update", None, true, " button-small", ""),
            action(ButtonVariant::Secondary, "Reset password", None, true, " button-small", ""),
        ));
    }
    content.push_str("<div class='ui-panel-body'>");
    if users.is_empty() {
        content.push_str(&alert("", "No user accounts exist yet."));
    } else {
        content.push_str(&data_table(
            "ui-table",
            &["User", "Status", "Role & access", "Password reset"],
            &rows,
        ));
    }
    content.push_str("</div></section>");

    // 2. Create user form
    content.push_str(&panel_start("users-create", "Add account", None));
    content.push_str(&format!(
        "<div class='ui-panel-body'><form class='ui-stack' method='post' action='{USERS_PATH}/create'><input type='hidden' name='csrf_token' value='{csrf}'>{}<input id='new-username' type='text' name='username' required maxlength='80'></div>{}<input id='new-password' type='password' name='password' required minlength='{MIN_PASSWORD_LEN}'></div>{}<select id='new-role' name='role'><option value='editor'>Editor</option><option value='viewer'>Viewer</option><option value='admin'>Administrator</option></select></div><div>{}</div></form></div></section>",
        labelled_field("new-username", "Username", "", ""),
        labelled_field("new-password", "Password (at least 8 characters)", "", ""),
        labelled_field("new-role", "Role", "", ""),
        action(ButtonVariant::Primary, "Create account", Some(Icon::Plus), true, "", ""),
    ));

    // 3. Personal API tokens
    content.push_str(&panel_start("users-tokens", "API bearer tokens", None));
    content.push_str(&format!(
        "<div class='ui-panel-body ui-stack'><form class='ui-cluster u-gap-small' method='post' action='{USERS_PATH}/tokens'><input type='hidden' name='csrf_token' value='{csrf}'><input class='ui-input' type='text' name='name' placeholder='Token label (e.g. CI deploy)' aria-label='Token label' required maxlength='80'>{}</form>",
        action(ButtonVariant::Secondary, "Create token", Some(Icon::Plus), true, "", ""),
    ));
    if !tokens.is_empty() {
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
                    "<form method='post' action='{USERS_PATH}/tokens/{tid}/revoke'><input type='hidden' name='csrf_token' value='{csrf}'>{}</form>",
                    action(ButtonVariant::Danger, "Revoke", None, true, " button-small", ""),
                )
            } else {
                String::new()
            };
            token_rows.push_str(&format!(
                "<tr><td><strong>{tname}</strong></td><td>{status_cell}</td><td class='ui-table__cell--mono'>{}</td><td class='ui-table__cell--actions'>{action_cell}</td></tr>",
                escape_html(&display_timestamp(&token.created_at)),
            ));
        }
        content.push_str(&data_table(
            "ui-table",
            &["Label", "Status", "Created", "Action"],
            &token_rows,
        ));
    }
    content.push_str("</div></section></div>");

    (
        status,
        Html(admin_page(
            &state.registry,
            Some("/settings/users"),
            "Users",
            &content,
            &session.csrf_token,
        )),
    )
        .into_response()
}
