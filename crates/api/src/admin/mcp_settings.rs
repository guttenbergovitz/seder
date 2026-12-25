//! Settings -> Agent access (MCP) administration view (ADR 0077).

use super::{
    csrf_valid, internal_error,
    ui::{
        action, admin_page, badge, data_table, escape_html, notice, setting_section, stat_grid,
        validation_alert, BadgeTone, ButtonVariant, Icon,
    },
    AppState, AuthenticatedSession,
};
use crate::mcp::{self, McpMode};
use axum::{
    extract::Form,
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    Extension,
};
use serde::Deserialize;
use std::fmt::Write as _;

pub(super) const MCP_SETTINGS_PATH: &str = "/admin/settings/mcp";

#[derive(Deserialize)]
pub(super) struct UpdateMcpModeForm {
    csrf_token: String,
    mode: String,
}

pub(super) async fn page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    if !session.role.can_manage_users() {
        return (StatusCode::FORBIDDEN, "Administrator access required.").into_response();
    }
    render_page(&state, &session, None, None, StatusCode::OK).await
}

pub(super) async fn update(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<UpdateMcpModeForm>,
) -> Response {
    if !session.role.can_manage_users() {
        return (StatusCode::FORBIDDEN, "Administrator access required.").into_response();
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if mcp::env_override().is_some() {
        return render_page(
            &state,
            &session,
            None,
            Some(&["MCP mode is locked by the MCP_MODE environment variable."]),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let Some(mode) = McpMode::parse(&form.mode) else {
        return render_page(
            &state,
            &session,
            None,
            Some(&["Choose a supported mode (disabled, read_only, or draft_write)."]),
            StatusCode::BAD_REQUEST,
        )
        .await;
    };
    if let Err(error) = mcp::save_mode_for_service(&state.service, mode).await {
        return internal_error(error);
    }
    let actor = super::actor_name(&state, &session).await;
    state
        .service
        .record_audit(
            Some(&session.user_id),
            &actor,
            "mcp_mode_change",
            "settings",
            "mcp",
            serde_json::json!({ "mode": mode.as_str() }),
        )
        .await;
    render_page(
        &state,
        &session,
        Some(&format!("Agent access (MCP) updated to: {}.", mode.label())),
        None,
        StatusCode::OK,
    )
    .await
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn render_page(
    state: &AppState,
    session: &AuthenticatedSession,
    status_notice: Option<&str>,
    errors: Option<&[&str]>,
    status: StatusCode,
) -> Response {
    let (mode, locked_by_env) = mcp::current_mode_for_service(&state.service).await;
    let csrf = escape_html(&session.csrf_token);
    let mode_tone = match mode {
        McpMode::Disabled => BadgeTone::Danger,
        McpMode::ReadOnly => BadgeTone::Success,
        McpMode::DraftWrite => BadgeTone::Accent,
    };
    let write_summary = if mode.allows_draft_writes() {
        "Drafts only"
    } else {
        "Read & validate only"
    };
    let tools = if mode == McpMode::Disabled {
        Vec::new()
    } else {
        mcp::tool_catalogue(mode.allows_draft_writes())
    };

    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><div class='ui-cluster u-gap-small'><h1>Agent access (MCP)</h1>{}</div><p class='dashboard-subtitle'>Control whether AI agents and layout builders can only inspect and validate content, or also create and update drafts.</p></div></div><div class='ui-stack u-gap-large'>",
        badge(mode.label(), mode_tone),
    );
    if let Some(message) = status_notice {
        content.push_str(&notice(message));
    }
    if let Some(errors) = errors {
        content.push_str(&validation_alert(errors));
    }

    content.push_str(&stat_grid(
        "MCP summary",
        &[
            ("Access mode", mode.label().to_string(), None),
            ("Write permissions", write_summary.to_string(), None),
            ("Exposed tools", tools.len().to_string(), None),
        ],
    ));

    // 1. Access policy switcher
    let mut radio_cards = String::from(
        "<fieldset class='ui-radio-cards'><legend class='field-label'>MCP access policy</legend>",
    );
    for candidate in [McpMode::ReadOnly, McpMode::DraftWrite, McpMode::Disabled] {
        let checked = if candidate == mode { " checked" } else { "" };
        let disabled = if locked_by_env { " disabled" } else { "" };
        let _ = write!(radio_cards, "<label class='ui-radio-card'><input type='radio' name='mode' value='{}'{checked}{disabled}><span class='ui-radio-card__body'><span class='ui-radio-card__title'>{}</span><span class='ui-radio-card__desc'>{}</span></span></label>",
            candidate.as_str(),
            candidate.label(),
            candidate.description(),
        );
    }
    radio_cards.push_str("</fieldset>");
    let env_note = if locked_by_env {
        "<p class='field-note'>Locked by the <code>MCP_MODE</code> environment variable. Clear or update <code>MCP_MODE</code> to change this setting from the admin.</p>"
    } else {
        "<p class='field-note'>Agents always authenticate with a personal API bearer token and remain bound by that account's role and per-type permissions. Publication is never exposed via MCP.</p>"
    };
    let save_button = if locked_by_env {
        String::new()
    } else {
        format!(
            "<div>{}</div>",
            action(
                ButtonVariant::Primary,
                "Save policy",
                Some(Icon::Check),
                true,
                "",
                ""
            )
        )
    };
    let policy_body = format!(
        "<div class='ui-box'><form class='ui-stack' method='post' action='{MCP_SETTINGS_PATH}'><input type='hidden' name='csrf_token' value='{csrf}'>{radio_cards}{env_note}{save_button}</form></div>"
    );
    content.push_str(&setting_section(
        "mcp-policy",
        "Access policy",
        "Choose whether MCP clients may only inspect schemas and dry-run validate layouts, or also save drafts.",
        &policy_body,
    ));

    // 2. Endpoint & authentication
    let connection_body = "<div class='ui-box ui-stack'>\
        <div class='ui-secret-banner__value'><code>POST /mcp</code><button type='button' class='button button-secondary button-small' data-copy-value='/mcp'>Copy path</button></div>\
        <p class='field-note'>Send JSON-RPC 2.0 requests with <code>Authorization: Bearer &lt;token&gt;</code>. Create a dedicated personal API token in <a class='ui-link' href='/admin/account'>My account</a> (use a <strong>Viewer</strong> account for guaranteed read-only agents, or an <strong>Editor</strong> account for draft authoring).</p>\
        </div>";
    content.push_str(&setting_section(
        "mcp-connection",
        "Endpoint & authentication",
        "Streamable HTTP endpoint using standard MCP JSON-RPC 2.0 and personal API bearer tokens.",
        connection_body,
    ));

    // 3. Active tools table
    let tools_body = if tools.is_empty() {
        String::from(
            "<div class='ui-box'><p class='field-note'>No tools are exposed while MCP is disabled.</p></div>",
        )
    } else {
        let mut rows = String::new();
        for tool in &tools {
            let name = tool["name"].as_str().unwrap_or_default();
            let desc = tool["description"].as_str().unwrap_or_default();
            let access_badge = match name {
                "create_draft" | "update_draft" => badge("Draft write", BadgeTone::Accent),
                "validate_document" => badge("Dry-run validate", BadgeTone::Success),
                _ => badge("Read", BadgeTone::Neutral),
            };
            let _ = write!(rows, "<tr><td class='ui-table__cell--mono'><code>{}</code></td><td>{access_badge}</td><td>{}</td></tr>",
                escape_html(name),
                escape_html(desc),
            );
        }
        format!(
            "<div class='ui-box ui-box--flush'>{}</div>",
            data_table("ui-table", &["Tool", "Access", "Purpose"], &rows),
        )
    };
    content.push_str(&setting_section(
        "mcp-tools",
        "Exposed tools",
        "Exact capabilities advertised in tools/list for the active policy.",
        &tools_body,
    ));
    content.push_str("</div>");

    (
        status,
        Html(admin_page(
            &state.registry,
            &session.role,
            &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
            Some("/settings/mcp"),
            "Agent access (MCP)",
            &content,
            &session.csrf_token,
        )),
    )
        .into_response()
}
