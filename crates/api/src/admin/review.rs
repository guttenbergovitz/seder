//! Editorial review panel and actions in the record editor (ADR 0085).
//!
//! The server enforces every rule: scope, author-cannot-approve and revision binding.
//! The panel only shows the controls the viewer's policy allows.

use super::*;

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
    policy: Option<&TypePolicy>,
) -> Option<ReviewView> {
    if !state.service.requires_review(record_type) {
        return None;
    }
    let record = match state.service.preview(id).await {
        Ok(Some(record)) => record,
        _ => return None,
    };
    let review = state.service.current_review(&record).await.ok().flatten();
    // No policy means unrestricted access, as for the publish controls.
    let allowed = |action: Action| policy.is_none_or(|p| p.scope_for(action).allows_any());
    Some(ReviewView {
        record_id: id.to_string(),
        state: review,
        can_request: allowed(Action::RequestReview),
        can_approve: allowed(Action::Approve),
    })
}

pub(super) fn render(view: &ReviewView, csrf_token: &str) -> String {
    let id = escape_html(&view.record_id);
    let csrf = escape_html(csrf_token);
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
        html.push_str(&format!("<p class='field-note'>{}</p>", escape_html(note)));
    }
    match status {
        None | Some(ReviewStatus::Rejected) if view.can_request => {
            html.push_str(&format!(
                "<form class='ui-stack u-gap-small' method='post' action='/admin/records/{id}/review/request'><input type='hidden' name='csrf_token' value='{csrf}'>{}</form>",
                ui::action(ButtonVariant::Secondary, "Request review", Some(Icon::Check), true, "", ""),
            ));
        }
        Some(ReviewStatus::InReview) if view.can_approve => {
            html.push_str(&format!(
                "<form class='ui-stack u-gap-small' method='post' action='/admin/records/{id}/review/approve'><input type='hidden' name='csrf_token' value='{csrf}'><label class='field-label'>Note <textarea name='note' rows='2' maxlength='1000'></textarea></label><div class='ui-cluster u-gap-small'>{}{}</div></form>",
                ui::action(ButtonVariant::Primary, "Approve", Some(Icon::Check), true, "", ""),
                ui::action(
                    ButtonVariant::Secondary,
                    "Reject",
                    None,
                    true,
                    "",
                    &format!(" formaction='/admin/records/{id}/review/reject'"),
                ),
            ));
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
    if !policy.scope_for(Action::Approve).allows_any() {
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
