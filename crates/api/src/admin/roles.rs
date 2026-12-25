//! Administrator UI for managing custom roles, record-level ownership scopes,
//! and field-level access rules (`/admin/settings/roles`, ADR 0078).

use super::{
    auth, csrf_valid, internal_error,
    ui::{
        action, admin_page, badge, data_table, drawer, escape_html, labelled_field, notice,
        stat_grid, validation_alert, BadgeTone, ButtonVariant, Icon,
    },
    AppState, AuthenticatedSession,
};
use application::{AccessScope, Action, FieldAccess, Role, RoleDefinition, RolePermission};
use axum::{
    extract::{Extension, Form, Path, Query},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

const ROLES_PATH: &str = "/admin/settings/roles";

#[derive(Deserialize)]
pub(super) struct CreateRoleForm {
    csrf_token: String,
    name: String,
    slug: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
pub(super) struct CsrfOnlyForm {
    csrf_token: String,
}

#[derive(Default, Deserialize)]
pub(super) struct RoleNoticeQuery {
    notice: Option<String>,
}

fn require_admin(session: &AuthenticatedSession) -> Option<Response> {
    if session.role.can_manage_users() {
        None
    } else {
        Some((StatusCode::FORBIDDEN, "Administrator access required.").into_response())
    }
}

pub(super) async fn index(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<RoleNoticeQuery>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    let banner = match query.notice.as_deref() {
        Some("created") => {
            Some("Custom role created. Configure its collection and field permissions below.")
        }
        Some("deleted") => Some("Custom role deleted."),
        _ => None,
    };
    render_roles_index(&state, &session, banner, None, StatusCode::OK).await
}

pub(super) async fn create(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<CreateRoleForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let name = form.name.trim();
    let slug = form.slug.trim().to_ascii_lowercase();
    let description = form.description.trim();

    let mut errors: Vec<&str> = Vec::new();
    if name.is_empty() || name.len() > 80 {
        errors.push("Role name must be between 1 and 80 characters.");
    }
    if !Role::is_valid_slug(&slug) {
        errors.push("Role slug must be 2–40 lowercase letters, digits, hyphens, or underscores.");
    }
    if matches!(slug.as_str(), "admin" | "editor" | "viewer") {
        errors.push("Built-in role slugs (admin, editor, viewer) are reserved.");
    }
    if errors.is_empty() {
        if let Ok(Some(_)) = state.service.get_role(&slug).await {
            errors.push("A role with this slug already exists.");
        }
    }
    if !errors.is_empty() {
        return render_roles_index(
            &state,
            &session,
            None,
            Some(&errors),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    let now = auth::now_timestamp();
    let role = RoleDefinition {
        slug: slug.clone(),
        name: name.to_string(),
        description: description.to_string(),
        is_system: false,
        is_admin: false,
        created_at: now.clone(),
        updated_at: now,
    };
    if let Err(error) = state.service.upsert_role(role).await {
        return internal_error(error);
    }
    state
        .service
        .record_audit(
            Some(&session.user_id),
            &session.user_id,
            "create_role",
            "roles",
            &slug,
            serde_json::json!({ "name": name }),
        )
        .await;
    Redirect::to(&format!("{ROLES_PATH}/{slug}?notice=created")).into_response()
}

pub(super) async fn detail(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(slug): Path<String>,
    Query(query): Query<RoleNoticeQuery>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    let Some(role) = (match state.service.get_role(&slug).await {
        Ok(role) => role,
        Err(error) => return internal_error(error),
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let banner = match query.notice.as_deref() {
        Some("created") => {
            Some("Role created. Configure collection actions and field-level permissions below.")
        }
        Some("saved") => Some("Permissions saved and applied immediately."),
        Some("reset") => Some("Permissions reset to default fallback rules."),
        _ => None,
    };
    render_role_detail(&state, &session, &role, banner, None, StatusCode::OK).await
}

pub(super) async fn delete(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(slug): Path<String>,
    Form(form): Form<CsrfOnlyForm>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state.service.delete_role(&slug).await {
        Ok(true) => Redirect::to(&format!("{ROLES_PATH}?notice=deleted")).into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(application::ApplicationError::Storage(error)) => {
            if let storage::StorageError::Auth(auth_error) = error {
                let message = auth_error.to_string();
                if let Ok(Some(role)) = state.service.get_role(&slug).await {
                    return render_role_detail(
                        &state,
                        &session,
                        &role,
                        None,
                        Some(&[message.as_str()]),
                        StatusCode::BAD_REQUEST,
                    )
                    .await;
                }
                return internal_error(auth_error);
            }
            internal_error(error)
        }
        Err(error) => internal_error(error),
    }
}

pub(super) async fn save_permissions(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path((slug, record_type)): Path<(String, String)>,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Response {
    if let Some(denied) = require_admin(&session) {
        return denied;
    }
    let csrf = pairs
        .iter()
        .find(|(k, _)| k == "csrf_token")
        .map_or_default(|(_, v)| v.as_str());
    if !csrf_valid(csrf, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(role) = (match state.service.get_role(&slug).await {
        Ok(role) => role,
        Err(error) => return internal_error(error),
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if role.is_admin {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(definition) = state.registry.get_type(&record_type) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let intent = pairs
        .iter()
        .find(|(k, _)| k == "intent")
        .map_or("save", |(_, v)| v.as_str());
    if intent == "reset" {
        if let Err(error) = state
            .service
            .delete_role_permission(&role.slug, &record_type)
            .await
        {
            return internal_error(error);
        }
        return Redirect::to(&format!("{ROLES_PATH}/{}?notice=reset", role.slug)).into_response();
    }

    let scope_of = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| AccessScope::parse(v))
            .unwrap_or(AccessScope::None)
    };
    let mut field_rules = BTreeMap::new();
    for field_name in definition.fields.keys() {
        let form_key = format!("field__{field_name}");
        if let Some((_, raw)) = pairs.iter().find(|(k, _)| k == &form_key) {
            if let Some(access) = FieldAccess::parse(raw) {
                if access != FieldAccess::Editable {
                    field_rules.insert(field_name.clone(), access);
                }
            }
        }
    }

    let permission = RolePermission {
        role_slug: role.slug.clone(),
        record_type: record_type.clone(),
        create_scope: scope_of("create_scope"),
        read_scope: scope_of("read_scope"),
        update_scope: scope_of("update_scope"),
        delete_scope: scope_of("delete_scope"),
        publish_scope: scope_of("publish_scope"),
        approve_scope: scope_of("approve_scope"),
        request_review_scope: scope_of("request_review_scope"),
        field_rules,
    };
    if let Err(error) = state.service.upsert_role_permission(permission).await {
        return internal_error(error);
    }
    state
        .service
        .record_audit(
            Some(&session.user_id),
            &session.user_id,
            "update_role_permissions",
            "roles",
            &format!("{}/{record_type}", role.slug),
            serde_json::json!({ "record_type": record_type }),
        )
        .await;
    Redirect::to(&format!("{ROLES_PATH}/{}?notice=saved", role.slug)).into_response()
}

async fn render_roles_index(
    state: &AppState,
    session: &AuthenticatedSession,
    status_notice: Option<&str>,
    errors: Option<&[&str]>,
    status: StatusCode,
) -> Response {
    let roles = match state.service.list_roles().await {
        Ok(roles) => roles,
        Err(error) => return internal_error(error),
    };
    let users = match state.service.identity().list_users().await {
        Ok(users) => users,
        Err(error) => return internal_error(error),
    };
    let mut user_counts: HashMap<&str, usize> = HashMap::new();
    for user in &users {
        *user_counts.entry(user.role.as_str()).or_insert(0) += 1;
    }

    let total_roles = roles.len();
    let custom_roles = roles.iter().filter(|r| !r.is_system).count();
    let system_roles = total_roles.saturating_sub(custom_roles);
    let csrf = escape_html(&session.csrf_token);

    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><h1>Roles &amp; permissions</h1><p class='dashboard-subtitle'>Define custom workspace roles with record ownership conditions and field-level visibility across Admin, REST, GraphQL, and MCP.</p></div><div class='page-actions'>{}</div></div><div class='ui-stack u-gap-large'>",
        action(
            ButtonVariant::Primary,
            "Add role",
            Some(Icon::Plus),
            false,
            "",
            " data-open-dialog='add-role-drawer' aria-haspopup='dialog'",
        ),
    );
    if let Some(message) = status_notice {
        content.push_str(&notice(message));
    }
    if let Some(errors) = errors {
        content.push_str(&validation_alert(errors));
    }
    content.push_str(&stat_grid(
        "Roles summary",
        &[
            ("Total roles", total_roles.to_string(), None),
            ("Custom roles", custom_roles.to_string(), None),
            ("Built-in roles", system_roles.to_string(), None),
            ("Users assigned", users.len().to_string(), None),
        ],
    ));

    let mut rows = String::new();
    for role in &roles {
        let slug = escape_html(&role.slug);
        let name = escape_html(&role.name);
        let desc = escape_html(&role.description);
        let kind_badge = if role.is_admin {
            badge("Superuser", BadgeTone::Accent)
        } else if role.is_system {
            badge("Built-in", BadgeTone::Neutral)
        } else {
            badge("Custom", BadgeTone::Success)
        };
        let assigned = user_counts.get(role.slug.as_str()).copied().unwrap_or(0);
        let _ = write!(rows, "<tr><td><div class='ui-stack u-gap-none'><strong>{name}</strong><span class='field-note'><code>{slug}</code> · {desc}</span></div></td><td>{kind_badge}</td><td>{assigned}</td><td class='ui-table__cell--actions'><a class='button button-secondary button-small' href='{ROLES_PATH}/{slug}'>Configure permissions →</a></td></tr>"
        );
    }
    let _ = write!(
        content,
        "<section class='ui-box ui-box--flush'>{}</section></div>",
        data_table("ui-table", &["Role", "Type", "Users", "Action"], &rows)
    );

    let add_role_body = format!(
        "<form class='ui-stack' method='post' action='{ROLES_PATH}/create'>\
          <input type='hidden' name='csrf_token' value='{csrf}'>\
          {}<input id='role-name' class='ui-input' type='text' name='name' placeholder='e.g. Copywriter' required maxlength='80'></div>\
          {}<input id='role-slug' class='ui-input' type='text' name='slug' placeholder='e.g. copywriter' required pattern='[a-z][a-z0-9_-]{{1,39}}' maxlength='40'><p class='field-note'>Lowercase letters, digits, hyphens, or underscores. Custom roles start with deny-by-default permissions.</p></div>\
          {}<input id='role-desc' class='ui-input' type='text' name='description' placeholder='e.g. Drafts own articles without access to internal notes.' maxlength='160'></div>\
          <div class='ui-cluster u-gap-small'>{}<button type='button' class='button button-secondary' data-close-dialog>Cancel</button></div>\
        </form>",
        labelled_field("role-name", "Display name", "", ""),
        labelled_field("role-slug", "Role slug", "", ""),
        labelled_field("role-desc", "Description", "", ""),
        action(ButtonVariant::Primary, "Create role", Some(Icon::Plus), true, "", ""),
    );
    content.push_str(&drawer(
        "add-role-drawer",
        "add-role-drawer-title",
        "Add custom role",
        Some("Create a role and then configure its collection and field access matrix."),
        "",
        &add_role_body,
    ));

    (
        status,
        Html(admin_page(
            &state.registry,
            &session.role,
            &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
            Some("/settings/roles"),
            "Roles & permissions",
            &content,
            &session.csrf_token,
        )),
    )
        .into_response()
}

fn scope_select(name: &str, label: &str, selected: AccessScope) -> String {
    let options = [AccessScope::All, AccessScope::Own, AccessScope::None]
        .into_iter()
        .fold(String::new(), |mut out, scope| {
            let sel = if scope == selected { " selected" } else { "" };
            let _ = write!(
                out,
                "<option value='{}'{sel}>{}</option>",
                scope.as_str(),
                scope.label()
            );
            out
        });
    format!(
        "<label class='field'><span class='field-label'>{label}</span><select class='ui-input' name='{name}'>{options}</select></label>"
    )
}

fn field_access_select(field_name: &str, selected: FieldAccess) -> String {
    let options = [
        (FieldAccess::Editable, "Editable"),
        (FieldAccess::ReadOnly, "Read-only"),
        (FieldAccess::Hidden, "Hidden"),
    ]
    .into_iter()
    .fold(String::new(), |mut out, (access, label)| {
        let sel = if access == selected { " selected" } else { "" };
        let _ = write!(
            out,
            "<option value='{}'{sel}>{label}</option>",
            access.as_str()
        );
        out
    });
    format!(
        "<select class='ui-input' name='field__{}' aria-label='Access for {}'>{options}</select>",
        escape_html(field_name),
        escape_html(field_name),
    )
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn render_role_detail(
    state: &AppState,
    session: &AuthenticatedSession,
    role: &RoleDefinition,
    status_notice: Option<&str>,
    errors: Option<&[&str]>,
    status: StatusCode,
) -> Response {
    let csrf = escape_html(&session.csrf_token);
    let slug = escape_html(&role.slug);
    let name = escape_html(&role.name);
    let parsed_role = Role::parse(&role.slug).unwrap_or(Role::Viewer);

    let saved_permissions: HashMap<String, RolePermission> = state
        .service
        .list_role_permissions(&role.slug)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|p| (p.record_type.clone(), p))
        .collect();

    let delete_action = if role.is_system {
        String::new()
    } else {
        format!(
            "<form method='post' action='{ROLES_PATH}/{slug}/delete' data-confirm='Delete custom role \"{name}\"? This cannot be undone.'><input type='hidden' name='csrf_token' value='{csrf}'>{}</form>",
            action(ButtonVariant::Danger, "Delete role", Some(Icon::Trash), true, "", ""),
        )
    };

    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><a class='ui-link' href='{ROLES_PATH}'>← All roles</a><h1>{name}</h1><p class='dashboard-subtitle'><code>{slug}</code> · {}</p></div><div class='page-actions'>{delete_action}</div></div><div class='ui-stack u-gap-large'>",
        escape_html(&role.description),
    );
    if let Some(message) = status_notice {
        content.push_str(&notice(message));
    }
    if let Some(errors) = errors {
        content.push_str(&validation_alert(errors));
    }

    if role.is_admin {
        content.push_str(&notice(
            "Administrator is the workspace superuser role. It always has All-records access and Editable field permissions across every content type and cannot be locked out.",
        ));
    } else {
        for (record_type, definition) in state.registry.all_types() {
            let has_override = saved_permissions.contains_key(record_type);
            let effective = state
                .service
                .resolve_policy(record_type, &parsed_role)
                .await;
            let type_html = escape_html(record_type);
            let type_name = escape_html(&definition.name);
            let status_badge = if has_override {
                badge("Customised", BadgeTone::Accent)
            } else if role.is_system {
                badge("Default preset", BadgeTone::Neutral)
            } else {
                badge("No access", BadgeTone::Neutral)
            };

            let mut field_rows = String::new();
            for (field_name, field) in &definition.fields {
                let current_access = effective.field_access(field_name);
                let _ = write!(
                    field_rows,
                    "<tr><td><strong>{}</strong></td><td><code>{}</code></td><td>{}</td></tr>",
                    escape_html(field_name),
                    escape_html(field.kind_name()),
                    field_access_select(field_name, current_access),
                );
            }
            let fields_table = if field_rows.is_empty() {
                String::from("<p class='field-note'>This content type has no fields.</p>")
            } else {
                data_table("ui-table", &["Field", "Type", "Access"], &field_rows)
            };

            let reset_button = if has_override {
                "<button class='button button-secondary' type='submit' name='intent' value='reset'>Reset to defaults</button>"
            } else {
                ""
            };

            let _ = write!(content, "<details class='ui-details' data-role-type='{type_html}' open>\
                  <summary><span class='ui-cluster u-gap-small'><strong>{type_name}</strong><code>{type_html}</code>{status_badge}</span></summary>\
                  <form class='ui-stack role-matrix-form' method='post' action='{ROLES_PATH}/{slug}/permissions/{type_html}'>\
                    <input type='hidden' name='csrf_token' value='{csrf}'>\
                    <div class='role-actions-grid'>\
                      {}\
                      {}\
                      {}\
                      {}\
                      {}\
                      {}\
                      {}\
                    </div>\
                    <div class='ui-stack u-gap-small'>\
                      <h3>Field-level access</h3>\
                      <p class='field-note'><strong>Hidden</strong> hides a field from signed-in users with this role across Admin, REST, GraphQL, and MCP. To strip a field from anonymous public APIs, webhooks, and public search instead, list it under <code>permissions.hidden_from_public</code> in <code>contenttypes.yaml</code>.</p>\
                      {fields_table}\
                    </div>\
                    <div class='ui-cluster u-gap-small'>\
                      {}\
                      {reset_button}\
                    </div>\
                  </form>\
                </details>",
                scope_select("create_scope", "Create", effective.scope_for(Action::Create)),
                scope_select("read_scope", "Read", effective.scope_for(Action::Read)),
                scope_select("update_scope", "Update", effective.scope_for(Action::Update)),
                scope_select("delete_scope", "Delete", effective.scope_for(Action::Delete)),
                scope_select("publish_scope", "Publish", effective.scope_for(Action::Publish)),
                scope_select("request_review_scope", "Request review", effective.scope_for(Action::RequestReview)),
                scope_select("approve_scope", "Approve", effective.scope_for(Action::Approve)),
                action(ButtonVariant::Primary, "Save permissions", Some(Icon::Save), true, "", ""),
            );
        }
    }
    content.push_str("</div>");

    (
        status,
        Html(admin_page(
            &state.registry,
            &session.role,
            &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
            Some("/settings/roles"),
            &format!("{} · Roles", role.name),
            &content,
            &session.csrf_token,
        )),
    )
        .into_response()
}
