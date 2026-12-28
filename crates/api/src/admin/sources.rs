//! External sources in the admin (ADR 0102): their state at `/admin/settings/sources`, and
//! the dashboard notices about records withdrawn because their item left the source.

use super::{
    admin_page, csrf_valid, escape_html, fields::display_timestamp, internal_error, ui, Action,
    AppState, AuthenticatedSession, BadgeTone, Extension, Html, IntoResponse, Response, StatusCode,
};
use application::{AccessScope, ApplicationError};
use axum::{
    extract::{Form, Path},
    response::Redirect,
};
use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write as _;
use std::sync::Arc;
use ui::{action, badge, inline_form, ButtonVariant};

const SOURCES_PATH: &str = "/admin/settings/sources";

#[derive(Deserialize)]
pub(super) struct SourceForm {
    csrf_token: String,
    /// Present only when the withdrawal checkbox was ticked.
    confirm: Option<String>,
}

fn last_report(run: Option<&storage::SourceRun>) -> Value {
    run.and_then(|run| serde_json::from_str(run.report.as_deref()?).ok())
        .unwrap_or(Value::Null)
}

fn labels(report: &Value, key: &str) -> String {
    let items = report[key].as_array().into_iter().flatten();
    let items = items
        .filter_map(Value::as_str)
        .fold(String::new(), |mut out, label| {
            let _ = write!(out, "<li>{}</li>", escape_html(label));
            out
        });
    if items.is_empty() {
        items
    } else {
        format!("<ul class='field-note'>{items}</ul>")
    }
}

pub(super) async fn page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    if !session.role.can_manage_users() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut sections = String::new();
    for (name, source) in &state.registry.sources {
        let run = match state.service.source_run(name).await {
            Ok(run) => run,
            Err(error) => return internal_error(error),
        };
        sections.push_str(&source_section(
            name,
            source,
            run.as_ref(),
            &session.csrf_token,
        ));
    }
    if sections.is_empty() {
        sections.push_str(
            "<section class='ui-card'><p class='field-note'>No sources are declared. Add a 'sources' section to the schema.</p></section>",
        );
    }
    let content = format!(
        "<div class='page-header'><div class='page-heading'><h1>External sources</h1><p class='dashboard-subtitle'>Systems whose items Seder copies into collections. An item that leaves its source is unpublished, never deleted.</p></div></div><div class='ui-stack u-gap-large'>{sections}</div>"
    );
    Html(admin_page(
        &state.registry,
        &session.role,
        &ui::readable_types(&state.service, &state.registry, &session.role).await,
        Some("/settings/sources"),
        "External sources",
        &content,
        &session.csrf_token,
    ))
    .into_response()
}

fn source_section(
    name: &str,
    source: &schema::source::SourceDefinition,
    run: Option<&storage::SourceRun>,
    csrf_token: &str,
) -> String {
    let report = last_report(run);
    let running = run.is_some_and(|run| run.finished_at.is_none());
    let held = report["held"].as_u64().unwrap_or(0);
    let state_badge = if running {
        badge("Running", BadgeTone::Accent)
    } else if !report["error"].is_null() {
        badge("Failed", BadgeTone::Danger)
    } else if held > 0 {
        badge("Needs confirmation", BadgeTone::Danger)
    } else if run.is_some() {
        badge("Up to date", BadgeTone::Success)
    } else {
        badge("Not read yet", BadgeTone::Neutral)
    };
    let last = run.map_or_else(
        || String::from("never"),
        |run| display_timestamp(&run.started_at.to_string()),
    );
    let mut body = format!(
        "<div class='ui-cluster u-gap-small'>{state_badge}<span class='field-note'>Last read: {}. Fills <a class='ui-link' href='/admin/{type_key}'>{type_key}</a>.</span></div>",
        escape_html(&last),
        type_key = escape_html(&source.record_type),
    );
    if let Some(error) = report["error"].as_str() {
        body.push_str(&ui::alert(
            "",
            &format!("The last run stopped: {error}. The content in Seder stays as it was."),
        ));
    }
    let url = format!("{SOURCES_PATH}/{name}/sync");
    if held > 0 {
        body.push_str(&ui::alert(
            "",
            &format!("{held} items disappeared from the source at once, more than a fifth. Nothing was withdrawn. Check the source before you confirm."),
        ));
        body.push_str(&labels(&report, "held_labels"));
        body.push_str(&inline_form(
            &url,
            csrf_token,
            "<label class='field-note'><input type='checkbox' name='confirm' value='yes' required> These items are really gone</label>",
            &action(ButtonVariant::Danger, "Withdraw them", None, true, "", ""),
        ));
    }
    let count = |key: &str| report[key].as_u64().unwrap_or(0);
    if report.is_object() {
        let _ = write!(
            body,
            "<p class='field-note'>Last run: {} read, {} created, {} updated, {} withdrawn, {} rejected.</p>",
            count("fetched"),
            count("created"),
            count("updated"),
            count("withdrawn"),
            count("rejected"),
        );
    }
    if count("rejected") > 0 {
        body.push_str("<p class='field-note'>Rejected items keep the values stored before:</p>");
        body.push_str(&labels(&report, "rejections"));
    }
    if !running {
        body.push_str(&inline_form(
            &url,
            csrf_token,
            "",
            &action(
                ButtonVariant::Secondary,
                "Synchronise now",
                None,
                true,
                "",
                "",
            ),
        ));
    }
    let every = String::from(source.every);
    ui::setting_section(
        &format!("source-{name}"),
        name,
        &format!("Read every {every}."),
        &format!("<div class='ui-stack'>{body}</div>"),
    )
}

pub(super) async fn sync(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(name): Path<String>,
    Form(form): Form<SourceForm>,
) -> Response {
    if !session.role.can_manage_users() || !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !state.registry.sources.contains_key(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let confirm = form.confirm.as_deref() == Some("yes");
    let actor = super::actor_name(&state, &session).await;
    state
        .service
        .record_audit(
            Some(&session.user_id),
            &actor,
            "source.sync",
            "source",
            &name,
            serde_json::json!({ "confirm_withdrawals": confirm }),
        )
        .await;
    // A large source takes minutes, longer than a browser waits.
    let service = Arc::clone(&state.service);
    tokio::spawn(async move { service.sync_source_logged(&name, confirm).await });
    // Short sources are finished when the page loads.
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    Redirect::to(SOURCES_PATH).into_response()
}

pub(super) async fn dismiss(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path((name, id)): Path<(String, String)>,
    Form(form): Form<SourceForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(source) = state.registry.sources.get(&name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !may_dismiss(&state, &session, &source.record_type).await {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state.service.dismiss_source_notice(&name, &id).await {
        Ok(_) => Redirect::to("/admin/dashboard").into_response(),
        Err(ApplicationError::NotFound(_)) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

/// A notice is shared, so only somebody who may change every record of the type removes it.
async fn may_dismiss(state: &AppState, session: &AuthenticatedSession, record_type: &str) -> bool {
    let policy = state
        .service
        .resolve_policy(record_type, &session.role)
        .await;
    policy.scope_for(Action::Update) == AccessScope::All
}

/// What the dashboard says about sources. Empty when there is nothing to say.
pub(super) async fn dashboard_notices(state: &AppState, session: &AuthenticatedSession) -> String {
    let mut html = String::new();
    for (name, source) in &state.registry.sources {
        if session.role.can_manage_users() {
            let run = state.service.source_run(name).await.ok().flatten();
            let report = last_report(run.as_ref());
            let held = report["held"].as_u64().unwrap_or(0);
            let problem = if report["error"].is_null() {
                (held > 0).then(|| format!("{held} items disappeared from {name}. Confirm that they are gone in Settings, External sources."))
            } else {
                Some(format!(
                    "The source {name} could not be read. See Settings, External sources."
                ))
            };
            if let Some(problem) = problem {
                html.push_str(&ui::alert("", &problem));
            }
        }
        let policy = state
            .service
            .resolve_policy(&source.record_type, &session.role)
            .await;
        if policy.scope_for(Action::Read) != AccessScope::All {
            continue;
        }
        let records = match state.service.source_notices(name).await {
            Ok(records) => records,
            Err(error) => {
                tracing::error!(source = %name, error = %error, "Source notices could not be read");
                continue;
            }
        };
        if records.is_empty() {
            continue;
        }
        let may_dismiss = may_dismiss(state, session, &source.record_type).await;
        let mut rows = String::new();
        for record in records {
            let record = policy.filter_read_record(record);
            let button = if may_dismiss {
                inline_form(
                    &format!("{SOURCES_PATH}/{name}/dismiss/{}", record.id),
                    &session.csrf_token,
                    "",
                    &action(
                        ButtonVariant::Secondary,
                        "Dismiss",
                        None,
                        true,
                        " button-small",
                        "",
                    ),
                )
            } else {
                String::new()
            };
            let _ = write!(rows, "<li class='dashboard-entry-row'><a class='dashboard-entry-link' href='/admin/records/{}/edit'><strong>{}</strong><small>Open to see where it is used</small></a><div class='dashboard-entry-meta'>{button}</div></li>",
                escape_html(&record.id),
                escape_html(&state.service.record_label(&record)),
            );
        }
        let _ = write!(html, "<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>No longer in {}</h2><span class='field-note'>Unpublished because the source dropped them</span></div><ul class='dashboard-entry-list'>{rows}</ul></section>",
            escape_html(name),
        );
    }
    html
}
