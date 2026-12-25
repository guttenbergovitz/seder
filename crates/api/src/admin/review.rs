//! Editorial review panel and actions in the record editor (ADR 0085).
//!
//! The server enforces every rule: scope, author-cannot-approve and revision binding.
//! The panel only shows the controls the viewer's policy allows.

use super::{
    csrf_valid, escape_html, internal_error, ui, Action, AppState, AuthenticatedSession, BadgeTone,
    ButtonVariant, Deserialize, Extension, Form, Icon, IntoResponse, Path, Redirect, Response,
    StatusCode,
};
use std::fmt::Write as _;

use application::ReviewDecision;
use application::TypePolicy;
use storage::{ReviewState, ReviewStatus};

/// Review state of one record as the editor shows it.
pub(super) struct ReviewView {
    record_id: String,
    state: Option<ReviewState>,
    can_request: bool,
    can_approve: bool,
}

#[derive(Deserialize)]
pub(super) struct ReviewForm {
    csrf_token: String,
    #[serde(default)]
    note: String,
}

/// `None` when the record's type has no approval workflow.
pub(super) async fn review_view(
    state: &AppState,
    record_type: &str,
    id: &str,
    policy: &TypePolicy,
    viewer: Option<&str>,
) -> Option<ReviewView> {
    if !state.service.requires_review(record_type) {
        return None;
    }
    let Ok(Some(record)) = state.service.preview(id).await else {
        return None;
    };
    let review = state.service.current_review(&record).await.ok().flatten();
    let allowed = |action: Action| policy.scope_for(action).allows_any();
    Some(ReviewView {
        record_id: id.to_string(),
        state: review,
        can_request: allowed(Action::RequestReview),
        can_approve: approve_offered(
            allowed(Action::Approve),
            viewer,
            record.created_by.as_deref(),
        ),
    })
}

/// Whether the approve control is offered: the role may approve and the viewer did
/// not request the review. The service refuses self-approval too; hiding the control
/// stops the UI offering an action that always fails.
fn approve_offered(role_may_approve: bool, viewer: Option<&str>, author: Option<&str>) -> bool {
    role_may_approve && !(viewer.is_some() && viewer == author)
}

/// Renders inside the editor's form, so the actions submit it with a `formaction`.
/// The CSRF token comes from that form; nesting forms here would break submission.
pub(super) fn render(view: &ReviewView) -> String {
    let id = escape_html(&view.record_id);
    let status = view.state.as_ref().map(|review| review.status);
    let (label, tone) = match status {
        None => ("Review needed", BadgeTone::Neutral),
        Some(ReviewStatus::InReview) => ("In review", BadgeTone::Accent),
        Some(ReviewStatus::Approved) => ("Approved", BadgeTone::Success),
        Some(ReviewStatus::Rejected) => ("Changes requested", BadgeTone::Danger),
    };
    let mut html = format!(
        "<section class='ui-stack u-gap-small publish-review' aria-label='Editorial review'>{}",
        ui::badge(label, tone)
    );
    if let Some(note) = view
        .state
        .as_ref()
        .and_then(|review| review.note.as_deref())
    {
        let _ = write!(html, "<p class='field-note'>{}</p>", escape_html(note));
    }
    match status {
        None | Some(ReviewStatus::Rejected) if view.can_request => {
            html.push_str(&ui::action(
                ButtonVariant::Secondary,
                "Request review",
                Some(Icon::Check),
                true,
                "",
                &format!(" form='editor-form' formaction='/admin/records/{id}/review/request'"),
            ));
        }
        Some(ReviewStatus::InReview) if view.can_approve => {
            html.push_str("<label class='field-label'>Note <textarea name='note' form='editor-form' rows='2' maxlength='1000'></textarea></label>");
            html.push_str("<div class='ui-cluster u-gap-small'>");
            html.push_str(&ui::action(
                ButtonVariant::Primary,
                "Approve",
                Some(Icon::Check),
                true,
                "",
                &format!(" form='editor-form' formaction='/admin/records/{id}/review/approve'"),
            ));
            html.push_str(&ui::action(
                ButtonVariant::Secondary,
                "Reject",
                None,
                true,
                "",
                &format!(" form='editor-form' formaction='/admin/records/{id}/review/reject'"),
            ));
            html.push_str("</div>");
        }
        Some(ReviewStatus::InReview) => {
            html.push_str(
                "<p class='field-note'>Waiting for a reviewer other than the author.</p>",
            );
        }
        _ => {}
    }
    html.push_str("</section>");
    html
}

pub(super) async fn request_review_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<ReviewForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !state
        .service
        .can_access_record(
            &record,
            &session.role,
            Some(&session.user_id),
            Action::RequestReview,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let notice = match state.service.request_review(&id, &session.user_id).await {
        Ok(_) => "review-requested",
        Err(_) => "review-failed",
    };
    Redirect::to(&format!("/admin/records/{id}/edit?notice={notice}")).into_response()
}

async fn decide(
    state: AppState,
    session: AuthenticatedSession,
    id: String,
    form: ReviewForm,
    decision: ReviewDecision,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let policy = state
        .service
        .resolve_policy(&record.record_type, &session.role)
        .await;
    let author = record.created_by.as_deref();
    if !policy.allows_record(Action::Approve, Some(&session.user_id), author) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if decision == ReviewDecision::Approve
        && state.service.publishes_on_approve(&record.record_type)
        && !policy.allows_record(Action::Publish, Some(&session.user_id), author)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let note = Some(form.note).filter(|note| !note.trim().is_empty());
    let notice = match state
        .service
        .decide_review(&id, decision, &session.user_id, note)
        .await
    {
        Ok(_) => match decision {
            ReviewDecision::Approve => "review-approved",
            ReviewDecision::Reject => "review-rejected",
        },
        Err(_) => "review-failed",
    };
    Redirect::to(&format!("/admin/records/{id}/edit?notice={notice}")).into_response()
}

pub(super) async fn approve_record_review(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<ReviewForm>,
) -> Response {
    decide(state, session, id, form, ReviewDecision::Approve).await
}

pub(super) async fn reject_record_review(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<ReviewForm>,
) -> Response {
    decide(state, session, id, form, ReviewDecision::Reject).await
}

#[cfg(test)]
mod approve_tests {
    use super::approve_offered;

    #[test]
    fn author_of_a_request_is_not_offered_approve() {
        assert!(!approve_offered(true, Some("u-1"), Some("u-1")));
    }

    #[test]
    fn other_reviewers_are_offered_approve_when_the_role_allows_it() {
        assert!(approve_offered(true, Some("u-2"), Some("u-1")));
        assert!(!approve_offered(false, Some("u-2"), Some("u-1")));
    }

    #[test]
    fn unknown_viewer_or_author_is_not_treated_as_the_same_person() {
        assert!(approve_offered(true, None, None));
        assert!(approve_offered(true, Some("u-1"), None));
    }
}
