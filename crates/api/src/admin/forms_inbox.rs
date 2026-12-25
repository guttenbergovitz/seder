//! Admin Forms Inbox (`/admin/forms/{key}`) with drawers, read/unread status,
//! deletion, and CSV export (ADR 0010).

use super::{
    csrf_valid, display_timestamp, internal_error,
    ui::{
        action, admin_page, badge, data_table, drawer, escape_html, stat_grid, BadgeTone,
        ButtonVariant, Icon,
    },
    AppState, AuthenticatedSession,
};
use application::{mailer::Mailer, Action};
use axum::{
    extract::{Form, Path, Query},
    http::{header, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    Extension,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt::Write as _;

#[derive(Deserialize)]
pub(super) struct StatusForm {
    csrf_token: String,
    status: String,
}

#[derive(Deserialize)]
pub(super) struct CsrfForm {
    csrf_token: String,
}

/// Whether `role` may read the submissions of `form`. Submissions hold personal data sent
/// by people outside the team, so the default excludes viewers.
pub(super) fn may_read_inbox(form: &schema::FormDefinition, role: &storage::Role) -> bool {
    match &form.inbox_roles {
        None => matches!(role, storage::Role::Admin | storage::Role::Editor),
        Some(slugs) => role.is_admin() || slugs.iter().any(|slug| slug == role.as_str()),
    }
}

/// Whether `role` may change or delete submissions of `form`: it must be able to read the
/// inbox, and its role must allow updates. A role listed in `inbox_roles` that cannot update
/// can read and export, but not change or delete.
fn may_manage_inbox(form: &schema::FormDefinition, role: &storage::Role) -> bool {
    may_read_inbox(form, role) && role.can(Action::Update)
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn inbox_page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(form_key): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let Some(form) = state.registry.forms.get(&form_key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !may_read_inbox(form, &session.role) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let status_filter = query
        .get("status")
        .map(|s| s.trim())
        .filter(|s| matches!(*s, "unread" | "read"))
        .unwrap_or("all");
    let search_q = query.get("q").map_or_default(|s| s.trim());
    let search_lower = search_q.to_lowercase();
    let page: usize = query
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1);
    #[expect(
        clippy::items_after_statements,
        reason = "declared next to its only use"
    )]
    const PAGE_SIZE: usize = 25;

    let (total, unread) = match state.service.count_form_submissions(&form_key).await {
        Ok(counts) => counts,
        Err(error) => return internal_error(error),
    };
    let read_count = total.saturating_sub(unread);
    let filter_opt = (status_filter != "all").then_some(status_filter);
    let (filtered, total_matching, current_page, total_pages) = if search_lower.is_empty() {
        let scoped_total = match status_filter {
            "unread" => unread,
            "read" => read_count,
            _ => total,
        };
        let total_pages = scoped_total.div_ceil(PAGE_SIZE).max(1);
        let current_page = page.min(total_pages);
        let offset = (current_page - 1) * PAGE_SIZE;
        let items = match state
            .service
            .list_form_submissions(&form_key, filter_opt, PAGE_SIZE, offset)
            .await
        {
            Ok(items) => items,
            Err(error) => return internal_error(error),
        };
        (items, scoped_total, current_page, total_pages)
    } else {
        const SCAN_PAGE: usize = 200;
        let mut all_matching = Vec::new();
        let mut scan_offset = 0usize;
        loop {
            let batch = match state
                .service
                .list_form_submissions(&form_key, filter_opt, SCAN_PAGE, scan_offset)
                .await
            {
                Ok(items) => items,
                Err(error) => return internal_error(error),
            };
            let count = batch.len();
            for sub in batch {
                if sub.id.to_lowercase().contains(&search_lower)
                    || sub.data.to_string().to_lowercase().contains(&search_lower)
                {
                    all_matching.push(sub);
                }
            }
            if count < SCAN_PAGE {
                break;
            }
            scan_offset += count;
        }
        let total_matching = all_matching.len();
        let total_pages = total_matching.div_ceil(PAGE_SIZE).max(1);
        let current_page = page.min(total_pages);
        let start = (current_page - 1) * PAGE_SIZE;
        let page_items = all_matching
            .into_iter()
            .skip(start)
            .take(PAGE_SIZE)
            .collect();
        (page_items, total_matching, current_page, total_pages)
    };
    let _ = total_matching;

    let form_key_html = escape_html(&form_key);
    let csrf = escape_html(&session.csrf_token);
    let mailer = Mailer::from_env();
    let mailer_status = mailer.host_summary().map_or_else(
        || "Not configured".to_string(),
        |host| format!("SMTP ({host})"),
    );
    let subtitle = form
        .description
        .as_deref()
        .unwrap_or("Public form submissions stored privately for editorial review.");

    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><p class='eyebrow'>Form inbox</p><h1>{}</h1><p class='dashboard-subtitle'>{}</p></div><div class='page-actions'><a class='button button-secondary' href='/admin/forms/{form_key_html}/export.csv'>Export CSV</a></div></div><div class='ui-stack u-gap-large'>",
        escape_html(&form.name),
        escape_html(subtitle),
    );

    content.push_str(&stat_grid(
        "Form submission summary",
        &[
            ("Total submissions", total.to_string(), None),
            ("Unread", unread.to_string(), None),
            ("Read", read_count.to_string(), None),
            ("Email alerts", mailer_status, None),
        ],
    ));

    let selected = |val: &str| {
        if val == status_filter {
            " selected"
        } else {
            ""
        }
    };
    let reset_link = if !search_q.is_empty() || status_filter != "all" {
        format!("<a class='button button-secondary' href='/admin/forms/{form_key_html}'>Reset</a>")
    } else {
        String::new()
    };

    content.push_str("<section class='ui-box ui-box--flush'>");
    let _ = write!(content, "<form method='get' action='/admin/forms/{form_key_html}' class='ui-filter-bar' role='search' aria-label='Filter submissions'>\
        <input class='ui-input ui-filter-bar__search' type='search' name='q' value='{}' placeholder='Search submissions…' aria-label='Search submissions'>\
        <select class='ui-select ui-filter-bar__select' name='status' aria-label='Filter by status'>\
        <option value='all'{}>All statuses</option>\
        <option value='unread'{}>Unread</option>\
        <option value='read'{}>Read</option>\
        </select>\
        <button type='submit' class='button button-secondary'>Filter</button>{reset_link}</form>",
        escape_html(search_q),
        selected("all"),
        selected("unread"),
        selected("read"),
    );

    let mut drawers = String::new();
    if filtered.is_empty() {
        let msg = if total == 0 {
            format!(
                "No submissions yet. Send POST requests to <code>/api/v1/forms/{form_key_html}/submissions</code>."
            )
        } else {
            String::from("No submissions match your current filters.")
        };
        let _ = write!(
            content,
            "<div class='ui-panel-body'><p class='field-note'>{msg}</p></div>"
        );
    } else {
        let can_manage = session.role.can(Action::Update);
        let mut rows = String::new();
        for sub in &filtered {
            let sid = escape_html(&sub.id);
            let drawer_id = format!("submission-{sid}");
            let (summary_primary, summary_secondary) = summarize_submission(form, &sub.data);
            let status_badge = if sub.status == "unread" {
                badge("Unread", BadgeTone::Accent)
            } else {
                badge("Read", BadgeTone::Neutral)
            };
            let _ = write!(rows, "<tr><td><strong>{}</strong><br><small class='field-note'>{}</small></td><td>{status_badge}</td><td class='ui-table__cell--mono'>{}</td><td class='ui-table__cell--actions'>{}</td></tr>",
                escape_html(&summary_primary),
                escape_html(&summary_secondary),
                escape_html(&display_timestamp(&sub.submitted_at)),
                action(
                    ButtonVariant::Secondary,
                    "View",
                    None,
                    false,
                    " button-small",
                    &format!(" data-open-dialog='{drawer_id}' aria-haspopup='dialog'"),
                ),
            );

            let mut detail_fields = String::from("<dl class='publish-meta'>");
            if let Some(obj) = sub.data.as_object() {
                for field_name in form.fields.keys() {
                    let val = obj.get(field_name).map_or_default(format_cell_value);
                    let _ = write!(
                        detail_fields,
                        "<dt>{}</dt><dd>{}</dd>",
                        escape_html(field_name),
                        escape_html(&val),
                    );
                }
            }
            detail_fields.push_str("</dl>");

            let actions_html = if can_manage {
                let (next_status, toggle_label) = if sub.status == "unread" {
                    ("read", "Mark as read")
                } else {
                    ("unread", "Mark as unread")
                };
                format!(
                    "<hr class='ui-divider'><div class='ui-cluster u-gap-small'>\
                    <form method='post' action='/admin/forms/{form_key_html}/submissions/{sid}/status'><input type='hidden' name='csrf_token' value='{csrf}'><input type='hidden' name='status' value='{next_status}'>{}</form>\
                    <form method='post' action='/admin/forms/{form_key_html}/submissions/{sid}/delete' data-confirm='Permanently delete this submission?'><input type='hidden' name='csrf_token' value='{csrf}'>{}</form>\
                    </div>",
                    action(ButtonVariant::Primary, toggle_label, Some(Icon::Check), true, "", ""),
                    action(ButtonVariant::Danger, "Delete", Some(Icon::Trash), true, "", ""),
                )
            } else {
                String::new()
            };

            let drawer_body = format!("<div class='ui-stack'>{detail_fields}{actions_html}</div>");
            drawers.push_str(&drawer(
                &drawer_id,
                &format!("{drawer_id}-title"),
                &summary_primary,
                Some(&format!(
                    "Submitted {} · ID {}",
                    display_timestamp(&sub.submitted_at),
                    &sub.id[..sub.id.len().min(8)]
                )),
                "",
                &drawer_body,
            ));
        }
        content.push_str(&data_table(
            "ui-table",
            &["Submission", "Status", "Submitted", "Action"],
            &rows,
        ));
        if total_pages > 1 {
            let page_url = |target: usize| {
                format!(
                    "/admin/forms/{form_key_html}?q={}&status={}&page={target}",
                    escape_html(search_q),
                    escape_html(status_filter),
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
    content.push_str(&drawers);

    let active_key = format!("/forms/{form_key}");
    Html(admin_page(
        &state.registry,
        &session.role,
        &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
        Some(&active_key),
        &form.name,
        &content,
        &session.csrf_token,
    ))
    .into_response()
}

pub(super) async fn update_status(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path((form_key, id)): Path<(String, String)>,
    Form(form): Form<StatusForm>,
) -> Response {
    let Some(definition) = state.registry.forms.get(&form_key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !may_manage_inbox(definition, &session.role)
        || !csrf_valid(&form.csrf_token, &session.csrf_token)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let next = match form.status.as_str() {
        "read" => "read",
        "unread" => "unread",
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    // The submission must belong to this form: an ID from another form is not found.
    match state
        .service
        .set_form_submission_status(&form_key, &id, next)
        .await
    {
        Ok(_) => Redirect::to(&format!("/admin/forms/{form_key}")).into_response(),
        Err(error) => internal_error(error),
    }
}

pub(super) async fn delete_submission(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path((form_key, id)): Path<(String, String)>,
    Form(form): Form<CsrfForm>,
) -> Response {
    let Some(definition) = state.registry.forms.get(&form_key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !may_manage_inbox(definition, &session.role)
        || !csrf_valid(&form.csrf_token, &session.csrf_token)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state.service.delete_form_submission(&form_key, &id).await {
        Ok(_) => Redirect::to(&format!("/admin/forms/{form_key}")).into_response(),
        Err(error) => internal_error(error),
    }
}

pub(super) async fn export_csv(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(form_key): Path<String>,
) -> Response {
    let Some(form) = state.registry.forms.get(&form_key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !may_read_inbox(form, &session.role) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Read in pages: an export of a form with many submissions must not stop at a
    // fixed count.
    let mut submissions = Vec::new();
    let mut offset = 0;
    loop {
        let page = match state
            .service
            .list_form_submissions(&form_key, None, 500, offset)
            .await
        {
            Ok(items) => items,
            Err(error) => return internal_error(error),
        };
        let count = page.len();
        submissions.extend(page);
        if count < 500 {
            break;
        }
        offset += count;
    }
    let field_keys: Vec<&String> = form.fields.keys().collect();
    let mut csv = String::from("id,status,submitted_at");
    for key in &field_keys {
        csv.push(',');
        csv.push_str(&csv_escape(key));
    }
    csv.push('\n');
    for sub in submissions {
        csv.push_str(&csv_escape(&sub.id));
        csv.push(',');
        csv.push_str(&csv_escape(&sub.status));
        csv.push(',');
        csv.push_str(&csv_escape(&sub.submitted_at));
        for key in &field_keys {
            csv.push(',');
            let val = sub
                .data
                .as_object()
                .and_then(|obj| obj.get(*key))
                .map_or_default(format_cell_value);
            csv.push_str(&csv_escape(&val));
        }
        csv.push('\n');
    }

    let mut response = (StatusCode::OK, csv).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    let safe_filename = form_key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect::<String>();
    if let Ok(disposition) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{safe_filename}-submissions.csv\""
    )) {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, disposition);
    }
    response
}

fn summarize_submission(form: &schema::FormDefinition, data: &Value) -> (String, String) {
    let mut values = Vec::new();
    if let Some(obj) = data.as_object() {
        for key in form.fields.keys() {
            if let Some(val) = obj.get(key) {
                let text = format_cell_value(val);
                if !text.trim().is_empty() {
                    values.push(text);
                    if values.len() == 2 {
                        break;
                    }
                }
            }
        }
    }
    let primary = values
        .first()
        .cloned()
        .unwrap_or_else(|| String::from("Submission"));
    let secondary = values.get(1).cloned().unwrap_or_default();
    (primary, secondary)
}

fn format_cell_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "Yes" } else { "No" }.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items
            .iter()
            .map(format_cell_value)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Null => String::new(),
        Value::Object(_) => value.to_string(),
    }
}

/// Quotes a CSV cell. A cell that starts like a formula is prefixed with an
/// apostrophe, so spreadsheets show it as text instead of running it (OWASP
/// CSV injection guidance). Numbers such as `-5` get the prefix too.
fn csv_escape(value: &str) -> String {
    let neutral = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if neutral.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutral.replace('"', "\"\""))
    } else {
        neutral
    }
}

#[cfg(test)]
mod csv_tests {
    use super::csv_escape;

    #[test]
    fn formula_like_cells_are_neutralised_and_plain_cells_are_unchanged() {
        assert_eq!(
            csv_escape("=HYPERLINK(\"http://x\")"),
            "\"'=HYPERLINK(\"\"http://x\"\")\""
        );
        assert_eq!(csv_escape("+1"), "'+1");
        assert_eq!(csv_escape("-5"), "'-5");
        assert_eq!(csv_escape("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_escape("\tcmd"), "'\tcmd");
        assert_eq!(csv_escape("plain, text"), "\"plain, text\"");
        assert_eq!(csv_escape("Harbour"), "Harbour");
    }
}
