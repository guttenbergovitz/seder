use super::{
    csrf_valid, display_timestamp, editor_response_with_schedule, internal_error,
    ui::{action, escape_html, labelled_field, ButtonVariant},
    AppState, AuthenticatedSession,
};
use application::{
    publication_clock, ApplicationError, Publication, PublicationStatus, Schedule, ScheduleChange,
};
use axum::{
    extract::{Form, Path},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
    Extension,
};
use schema::value::{
    datetime_from_input, datetime_to_input, rfc3339_from_unix, unix_from_datetime,
};
use serde::Deserialize;
use std::fmt::Write as _;

#[derive(Deserialize)]
pub(super) struct ScheduleForm {
    csrf_token: String,
    revision: i64,
    version: i64,
    #[serde(default)]
    publish_at: String,
    #[serde(default)]
    unpublish_at: String,
    intent: String,
}

pub(super) struct Feedback<'a> {
    form: &'a ScheduleForm,
    message: &'a str,
}

impl ScheduleForm {
    fn change(&self) -> Result<ScheduleChange, ApplicationError> {
        fn deadline(value: &str, message: &'static str) -> Result<Option<i64>, ApplicationError> {
            if value.is_empty() {
                return Ok(None);
            }
            datetime_from_input(value)
                .and_then(|value| unix_from_datetime(&value))
                .map(Some)
                .ok_or(ApplicationError::InvalidSchedule(message))
        }
        let mut change = ScheduleChange {
            version: self.version,
            revision: self.revision,
            publish_at: None,
            unpublish_at: None,
        };
        match self.intent.as_str() {
            "cancel" => {}
            "save" => {
                change.publish_at = deadline(
                    &self.publish_at,
                    "Enter a valid publication date and time in UTC.",
                )?;
                change.unpublish_at = deadline(
                    &self.unpublish_at,
                    "Enter a valid expiry date and time in UTC.",
                )?;
                if change.publish_at.is_none() && change.unpublish_at.is_none() {
                    return Err(ApplicationError::InvalidSchedule(
                        "Choose when to publish or unpublish this record.",
                    ));
                }
            }
            _ => {
                return Err(ApplicationError::InvalidSchedule(
                    "Unknown schedule action.",
                ))
            }
        }
        Ok(change)
    }
}

pub(super) async fn change(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<ScheduleForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let now = match publication_clock() {
        Ok(now) => now,
        Err(error) => return internal_error(error),
    };
    let result = match form.change() {
        Ok(change) => state.service.change_schedule(&id, change, now).await,
        Err(error) => Err(error),
    };
    let error = match result {
        Ok(()) => {
            let notice = if form.intent == "cancel" {
                "schedule-cancelled"
            } else {
                "scheduled"
            };
            return Redirect::to(&format!("/admin/records/{id}/edit?notice={notice}"))
                .into_response();
        }
        Err(ApplicationError::NotFound(_)) => return StatusCode::NOT_FOUND.into_response(),
        Err(
            error @ (ApplicationError::InvalidSchedule(_)
            | ApplicationError::ScheduleConflict
            | ApplicationError::Validation(_)
            | ApplicationError::InvalidRelation(_)),
        ) => error,
        Err(error) => return internal_error(error),
    };
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let message = error.to_string();
    let messages = [format!("Schedule: {message}")];
    let feedback = Feedback {
        form: &form,
        message: &message,
    };
    let feedback = (!matches!(error, ApplicationError::ScheduleConflict)).then_some(&feedback);
    editor_response_with_schedule(
        &state,
        &record.record_type,
        Some(&record.data),
        Some(&id),
        &session.csrf_token,
        &messages,
        feedback,
    )
    .await
}

pub(super) fn badge(schedule: &Schedule) -> &'static str {
    if schedule.error.is_some() {
        "<span class='badge badge--danger'>Schedule failed</span>"
    } else if schedule.is_active() {
        "<span class='badge badge--accent'>Scheduled</span>"
    } else {
        ""
    }
}

pub(super) fn render(
    panel: &mut String,
    id: &str,
    state: &Publication,
    csrf: &str,
    feedback: Option<&Feedback<'_>>,
) -> String {
    let schedule = &state.schedule;
    let active = schedule.is_active();
    let id = escape_html(id);
    let dialog = format!("schedule-dialog-{id}");
    let title = if active {
        "Change schedule"
    } else {
        "Schedule publication"
    };
    panel.push_str(
        "<section class='ui-stack u-gap-small publish-schedule' aria-label='Publication schedule'>",
    );
    panel.push_str(badge(schedule));
    if active {
        panel.push_str("<dl class='publish-meta'>");
        for (label, time) in [
            ("Publish", schedule.publish_at),
            ("Unpublish", schedule.unpublish_at),
        ] {
            if let Some(time) = time {
                let timestamp = time.to_string();
                let _ = write!(
                    panel,
                    "<dt>{label}</dt><dd><time datetime='{}'>{}</time></dd>",
                    rfc3339_from_unix(&timestamp).unwrap_or_default(),
                    display_timestamp(&timestamp),
                );
            }
        }
        if let Some(revision) = schedule.revision {
            let _ = write!(panel, "<dt>Scheduled revision</dt><dd>{revision}</dd>");
        }
        panel.push_str("</dl>");
    }
    if let Some(error) = &schedule.error {
        let _ = write!(
            panel,
            "<p class='field-note'>Review or cancel this schedule. {}</p>",
            escape_html(error)
        );
    }
    panel.push_str(&action(
        ButtonVariant::Secondary,
        title,
        None,
        false,
        "",
        &format!(" data-schedule-trigger data-open-dialog='{dialog}' aria-haspopup='dialog'"),
    ));
    panel.push_str("<p class='field-note' data-schedule-save-first hidden>Save your changes before changing the schedule.</p></section>");
    let mut html = format!(
        "<dialog class='ui-dialog schedule-dialog' id='{dialog}' aria-labelledby='{dialog}-title'{}><form class='ui-dialog__body ui-stack' method='post' data-publication-action action='/admin/records/{id}/schedule'><input type='hidden' name='csrf_token' value='{}'><input type='hidden' name='revision' value='{}'><input type='hidden' name='version' value='{}'><div><h3 id='{dialog}-title'>{title}</h3><p class='field-note'>Publication uses saved revision {}. Saving another draft leaves this schedule unchanged.</p></div>",
        if feedback.is_some() { " data-reopen-schedule" } else { "" },
        escape_html(csrf), state.draft_revision, schedule.version, state.draft_revision,
    );
    if let Some(feedback) = feedback {
        let _ = write!(
            html,
            "<p role='alert' class='field-note'>{}</p>",
            escape_html(feedback.message)
        );
    }
    for (name, label, date) in [
        (
            "publish_at",
            "Publish date and time (UTC)",
            schedule.publish_at,
        ),
        (
            "unpublish_at",
            "Expiry date and time (UTC)",
            schedule.unpublish_at,
        ),
    ] {
        let value = match feedback {
            Some(feedback) => {
                if name == "publish_at" {
                    feedback.form.publish_at.clone()
                } else {
                    feedback.form.unpublish_at.clone()
                }
            }
            None => date
                .and_then(|time| rfc3339_from_unix(&time.to_string()))
                .and_then(|time| datetime_to_input(&time))
                .unwrap_or_default(),
        };
        let field_id = format!("{dialog}-{name}");
        html.push_str(&labelled_field(&field_id, label, "", ""));
        let _ = write!(
            html,
            "<input type='datetime-local' id='{field_id}' step='1' name='{name}' value='{}'></div>",
            escape_html(&value)
        );
    }
    if state.status != PublicationStatus::Draft {
        html.push_str("<p class='field-note'>Leave the publish time blank to schedule only expiry of the current public version.</p>");
    }
    html.push_str("<div class='dialog-actions'>");
    html.push_str(&action(
        ButtonVariant::Secondary,
        "Close",
        None,
        false,
        "",
        " data-close-dialog",
    ));
    if active {
        html.push_str(&action(
            ButtonVariant::Danger,
            "Cancel schedule",
            None,
            true,
            "",
            " name='intent' value='cancel' formnovalidate",
        ));
    }
    html.push_str(&action(
        ButtonVariant::Primary,
        "Save schedule",
        None,
        true,
        "",
        " name='intent' value='save'",
    ));
    html.push_str("</div></form></dialog>");
    if active {
        let _ = write!(
            html,
            "<dialog class='ui-dialog' id='schedule-replace-{id}' aria-labelledby='schedule-replace-{id}-title' data-schedule-replace><div class='ui-dialog__body ui-stack'><h3 id='schedule-replace-{id}-title'>Publish immediately?</h3><p>Publishing immediately cancels the scheduled publication and expiry.</p><div class='dialog-actions'>{}{}</div></div></dialog>",
            action(ButtonVariant::Secondary, "Keep schedule", None, false, "", " data-close-dialog"),
            action(ButtonVariant::Primary, "Publish immediately", None, false, "", " data-confirm-immediate"),
        );
    }
    html
}
