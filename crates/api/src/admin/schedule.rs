use super::{
    csrf_valid, display_timestamp, editor_response_with_schedule, internal_error,
    ui::{action, badge as ui_badge, escape_html, labelled_field, BadgeTone, ButtonVariant},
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
    if !session.role.can(application::Action::Publish)
        || !csrf_valid(&form.csrf_token, &session.csrf_token)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state.service.preview(&id).await {
        Ok(Some(record)) => {
            if !super::records::record_is_readable(&state, &session, &record).await {
                return StatusCode::FORBIDDEN.into_response();
            }
            let policy = state
                .service
                .resolve_policy(&record.record_type, &session.role)
                .await;
            if !policy.allows_record(
                application::Action::Publish,
                Some(&session.user_id),
                record.created_by.as_deref(),
            ) {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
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
        &session.role,
        &session.csrf_token,
        &messages,
        feedback,
        Some(&session.user_id),
    )
    .await
}

pub(super) fn badge(schedule: &Schedule) -> String {
    if schedule.error.is_some() {
        ui_badge("Schedule failed", BadgeTone::Danger)
    } else if schedule.is_active() {
        ui_badge("Scheduled", BadgeTone::Accent)
    } else {
        String::new()
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
    panel.push_str(&badge(schedule));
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
    let mut form_body = format!(
        "<form class='ui-dialog__body ui-stack' method='post' data-publication-action action='/admin/records/{id}/schedule'><input type='hidden' name='csrf_token' value='{}'><input type='hidden' name='revision' value='{}'><input type='hidden' name='version' value='{}'><div><h3 id='{dialog}-title'>{title}</h3><p class='field-note'>Publication uses saved revision {}. Saving another draft leaves this schedule unchanged.</p></div>",
        escape_html(csrf), state.draft_revision, schedule.version, state.draft_revision,
    );
    if let Some(feedback) = feedback {
        let _ = write!(
            form_body,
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
        form_body.push_str(&labelled_field(&field_id, label, "", ""));
        let _ = write!(
            form_body,
            "<input type='datetime-local' id='{field_id}' step='1' name='{name}' value='{}'></div>",
            escape_html(&value)
        );
    }
    if state.status != PublicationStatus::Draft {
        form_body.push_str("<p class='field-note'>Leave the publish time blank to schedule only expiry of the current public version.</p>");
    }
    form_body.push_str("<div class='dialog-actions'>");
    form_body.push_str(&action(
        ButtonVariant::Secondary,
        "Close",
        None,
        false,
        "",
        " data-close-dialog",
    ));
    if active {
        form_body.push_str(&action(
            ButtonVariant::Danger,
            "Cancel schedule",
            None,
            true,
            "",
            " name='intent' value='cancel' formnovalidate",
        ));
    }
    form_body.push_str(&action(
        ButtonVariant::Primary,
        "Save schedule",
        None,
        true,
        "",
        " name='intent' value='save'",
    ));
    form_body.push_str("</div></form>");
    let mut html = super::ui::dialog(
        &dialog,
        " schedule-dialog",
        &format!("{dialog}-title"),
        if feedback.is_some() {
            " data-reopen-schedule"
        } else {
            ""
        },
        &form_body,
    );
    if active {
        let replace_id = format!("schedule-replace-{id}");
        let replace_title = format!("{replace_id}-title");
        let replace_body = format!(
            "<div class='ui-dialog__body ui-stack'><h3 id='{replace_title}'>Publish immediately?</h3><p>Publishing immediately cancels the scheduled publication and expiry.</p><div class='dialog-actions'>{}{}</div></div>",
            action(ButtonVariant::Secondary, "Keep schedule", None, false, "", " data-close-dialog"),
            action(ButtonVariant::Primary, "Publish immediately", None, false, "", " data-confirm-immediate"),
        );
        html.push_str(&super::ui::dialog(
            &replace_id,
            "",
            &replace_title,
            " data-schedule-replace",
            &replace_body,
        ));
    }
    html
}
