//! Audit log page.

use super::{
    admin_page, escape_html, fields, internal_error, ui, AppState, AuthenticatedSession, Extension,
    HashMap, Html, IntoResponse, Query, Response, StatusCode,
};
use std::fmt::Write as _;

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn audit_log_page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !session.role.can_manage_users() {
        return StatusCode::FORBIDDEN.into_response();
    }
    #[expect(
        clippy::items_after_statements,
        reason = "declared next to its only use"
    )]
    const AUDIT_WINDOW: usize = 500;
    let mut all_events = match state.service.list_audit_events(AUDIT_WINDOW + 1, 0).await {
        Ok(events) => events,
        Err(error) => return internal_error(error),
    };
    let audit_truncated = all_events.len() > AUDIT_WINDOW;
    all_events.truncate(AUDIT_WINDOW);
    let search_q = query.get("q").map_or_default(|s| s.trim());
    let actor_filter = query.get("actor").map_or_default(|s| s.trim());
    let action_filter = query.get("action").map_or_default(|s| s.trim());
    let type_filter = query.get("type").map_or_default(|s| s.trim());
    let page: usize = query
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1);

    let mut actors: Vec<String> = all_events
        .iter()
        .map(|e| e.actor_username.clone())
        .collect();
    actors.sort();
    actors.dedup();
    let mut actions: Vec<String> = all_events.iter().map(|e| e.action.clone()).collect();
    actions.sort();
    actions.dedup();
    let mut resource_types: Vec<String> =
        all_events.iter().map(|e| e.resource_type.clone()).collect();
    resource_types.sort();
    resource_types.dedup();

    let search_lower = search_q.to_lowercase();
    let filtered: Vec<_> = all_events
        .iter()
        .filter(|event| {
            if !actor_filter.is_empty() && event.actor_username != actor_filter {
                return false;
            }
            if !action_filter.is_empty() && event.action != action_filter {
                return false;
            }
            if !type_filter.is_empty() && event.resource_type != type_filter {
                return false;
            }
            if !search_lower.is_empty()
                && !event.actor_username.to_lowercase().contains(&search_lower)
                && !event.action.to_lowercase().contains(&search_lower)
                && !event.resource_type.to_lowercase().contains(&search_lower)
                && !event.resource_id.to_lowercase().contains(&search_lower)
            {
                return false;
            }
            true
        })
        .collect();

    #[expect(
        clippy::items_after_statements,
        reason = "declared next to its only use"
    )]
    const PAGE_SIZE: usize = 25;
    let total_matching = filtered.len();
    let total_pages = total_matching.div_ceil(PAGE_SIZE).max(1);
    let current_page = page.min(total_pages);
    let start = (current_page - 1) * PAGE_SIZE;
    let page_events: Vec<_> = filtered
        .iter()
        .skip(start)
        .take(PAGE_SIZE)
        .copied()
        .collect();

    let latest_time = filtered.first().map_or_else(
        || String::from("—"),
        |event| fields::display_timestamp(&event.timestamp),
    );

    let mut content = String::from(
        "<div class='page-header'><div class='page-heading'><h1>Audit log</h1><p class='dashboard-subtitle'>Immutable trail of editorial publications, updates, restores, and administrative changes.</p></div></div><div class='ui-stack u-gap-large'>",
    );
    let window_note = audit_truncated.then(|| format!("Showing most recent {AUDIT_WINDOW} events"));
    content.push_str(&ui::stat_grid(
        "Audit summary",
        &[
            (
                "Matching events",
                total_matching.to_string(),
                window_note.as_deref(),
            ),
            ("Unique actors", actors.len().to_string(), None),
            ("Latest event", latest_time, None),
        ],
    ));

    let has_active_filter = !search_q.is_empty()
        || !actor_filter.is_empty()
        || !action_filter.is_empty()
        || !type_filter.is_empty();
    let build_options = |values: &[String], current: &str, all_label: &str| {
        let mut out = format!("<option value=''>{all_label}</option>");
        for val in values {
            let sel = if val == current { " selected" } else { "" };
            let esc = escape_html(val);
            let _ = write!(out, "<option value='{esc}'{sel}>{esc}</option>");
        }
        out
    };
    let reset_link = if has_active_filter {
        "<a class='button button-secondary' href='/admin/settings/audit'>Reset</a>"
    } else {
        ""
    };

    content.push_str("<section class='ui-box ui-box--flush'>");
    let _ = write!(content, "<form method='get' action='/admin/settings/audit' class='ui-filter-bar' role='search' aria-label='Filter audit events'>\
        <input class='ui-input ui-filter-bar__search' type='search' name='q' value='{}' placeholder='Search actor, action, or resource…' aria-label='Search audit events'>\
        <select class='ui-select ui-filter-bar__select' name='actor' aria-label='Filter by actor'>{}</select>\
        <select class='ui-select ui-filter-bar__select' name='action' aria-label='Filter by action'>{}</select>\
        <select class='ui-select ui-filter-bar__select' name='type' aria-label='Filter by resource type'>{}</select>\
        <button type='submit' class='button button-secondary'>Filter</button>{reset_link}</form>",
        escape_html(search_q),
        build_options(&actors, actor_filter, "All actors"),
        build_options(&actions, action_filter, "All actions"),
        build_options(&resource_types, type_filter, "All types"),
    );

    if page_events.is_empty() {
        let msg = if all_events.is_empty() {
            "No audit events recorded yet."
        } else {
            "No audit events match your current filters."
        };
        let _ = write!(
            content,
            "<div class='ui-panel-body'><p class='field-note'>{msg}</p></div>"
        );
    } else {
        let mut rows = String::new();
        for event in page_events {
            let time = fields::display_timestamp(&event.timestamp);
            let _ = write!(rows, "<tr><td class='ui-table__cell--mono'>{}</td><td><strong>{}</strong></td><td>{}</td><td class='ui-table__cell--mono'><code>{}/{}</code></td></tr>",
                escape_html(&time),
                escape_html(&event.actor_username),
                ui::badge(&event.action, ui::BadgeTone::Neutral),
                escape_html(&event.resource_type),
                escape_html(&event.resource_id),
            );
        }
        content.push_str(&ui::data_table(
            "ui-table",
            &["Time", "Actor", "Action", "Resource"],
            &rows,
        ));
        if total_pages > 1 {
            let page_url = |target: usize| {
                format!(
                    "/admin/settings/audit?q={}&actor={}&action={}&type={}&page={target}",
                    escape_html(search_q),
                    escape_html(actor_filter),
                    escape_html(action_filter),
                    escape_html(type_filter),
                )
            };
            let prev = if current_page > 1 {
                format!(
                    "<a class='button button-secondary' href='{}'>Previous</a>",
                    page_url(current_page - 1)
                )
            } else {
                String::from(
                    "<span class='button button-secondary' aria-disabled='true'>Previous</span>",
                )
            };
            let next = if current_page < total_pages {
                format!(
                    "<a class='button button-secondary' href='{}'>Next</a>",
                    page_url(current_page + 1)
                )
            } else {
                String::from(
                    "<span class='button button-secondary' aria-disabled='true'>Next</span>",
                )
            };
            let _ = write!(content, "<nav class='list-pagination' aria-label='Pagination'>{prev}<span class='field-note'>Page {current_page} of {total_pages}</span>{next}</nav>"
            );
        }
    }
    content.push_str("</section></div>");

    Html(admin_page(
        &state.registry,
        &session.role,
        &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
        Some("/settings/audit"),
        "Audit log",
        &content,
        &session.csrf_token,
    ))
    .into_response()
}
