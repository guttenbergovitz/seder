//! Webhook delivery history for administrators (ADR 0091). It shows status, attempts and
//! the last error. Bodies, signatures and target URLs are never rendered.

use super::{
    admin_page, escape_html, fields, internal_error, ui, AppState, AuthenticatedSession, Extension,
    Html, IntoResponse, Response, StatusCode,
};
use std::fmt::Write as _;

const HISTORY_LIMIT: i64 = 100;

pub(super) async fn delivery_history_page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    if !session.role.can_manage_users() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let deliveries = match state.service.list_webhook_deliveries(HISTORY_LIMIT).await {
        Ok(deliveries) => deliveries,
        Err(error) => return internal_error(error),
    };
    let failed = deliveries.iter().filter(|d| d.status == "failed").count();
    let pending = deliveries.iter().filter(|d| d.status == "pending").count();

    let rows: String = deliveries
        .iter()
        .fold(String::new(), |mut out, delivery| {
let _ = write!(out,
                "<tr><td>{time}</td><td>{webhook}</td><td>{event}</td><td>{status}</td><td>{attempts}</td><td>{error}</td></tr>",
                time = fields::display_timestamp(&delivery.created_at.to_string()),
                webhook = escape_html(&delivery.webhook),
                event = escape_html(&delivery.event),
                status = escape_html(&delivery.status),
                attempts = delivery.attempts,
                error = match &delivery.last_error {
                    Some(error) => escape_html(&hide_urls(error)),
                    None => String::from("—"),
                },
            );
out
});

    let mut content = String::from(
        "<div class='page-header'><div class='page-heading'><h1>Webhook deliveries</h1><p class='dashboard-subtitle'>Recent webhook and form-notification deliveries. A failed delivery is retried with backoff; the payload is not shown here.</p></div></div><div class='ui-stack u-gap-large'>",
    );
    content.push_str(&ui::stat_grid(
        "Delivery summary",
        &[
            ("Shown", deliveries.len().to_string(), None),
            ("Pending", pending.to_string(), None),
            ("Failed", failed.to_string(), None),
        ],
    ));
    content.push_str("<section class='ui-card'>");
    if deliveries.is_empty() {
        content.push_str("<p class='field-note'>No deliveries yet.</p>");
    } else {
        content.push_str(&ui::data_table(
            "ui-table",
            &[
                "Time",
                "Webhook",
                "Event",
                "Status",
                "Attempts",
                "Last error",
            ],
            &rows,
        ));
    }
    content.push_str("</section></div>");

    Html(admin_page(
        &state.registry,
        &session.role,
        &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
        Some("/settings/webhooks"),
        "Webhook deliveries",
        &content,
        &session.csrf_token,
    ))
    .into_response()
}

/// Replaces anything that looks like a URL in an error message. Transport errors can echo the
/// target address, and a webhook address may carry a token.
fn hide_urls(text: &str) -> String {
    text.split_whitespace()
        .map(|word| if word.contains("://") { "[url]" } else { word })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::hide_urls;

    #[test]
    fn urls_in_errors_are_hidden() {
        assert_eq!(
            hide_urls("connect failed for https://hooks.example/?token=abc: refused"),
            "connect failed for [url] refused"
        );
        assert_eq!(hide_urls("timed out"), "timed out");
    }
}
