//! Editorial review endpoints for `workflow: approval` types (ADR 0085).

use super::{
    authenticate_type_policy, forbidden_ownership_response, json, map_app_error, problem, Action,
    AppState, Deserialize, Extension, HeaderMap, IntoResponse, Json, Path, Response, StatusCode,
    Value,
};

use application::ReviewDecision;
use storage::Record;

#[derive(Deserialize, Default)]
pub(super) struct ReviewPayload {
    #[serde(default)]
    note: Option<String>,
}

fn review_json(review: &storage::ReviewState) -> Value {
    json!({
        "id": review.record_id,
        "revision": review.revision,
        "status": review.status.as_str(),
        "requested_by": review.requested_by,
        "decided_by": review.decided_by,
        "note": review.note,
        "updated_at": review.updated_at,
    })
}

async fn load_in_type(
    state: &AppState,
    id: &str,
    record_type: &str,
) -> Result<Record, Box<Response>> {
    match state.service.preview(id).await {
        Ok(Some(existing)) if existing.record_type == record_type => Ok(existing),
        Ok(_) => Err(Box::new(problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{id}' was not found in '{record_type}'."),
            None,
        ))),
        Err(error) => Err(Box::new(map_app_error(error))),
    }
}

pub(super) async fn request_review(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::RequestReview).await
        {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match load_in_type(&state, &id, &record_type).await {
        Ok(existing) => existing,
        Err(response) => return *response,
    };
    if !policy.allows_record(
        Action::RequestReview,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user, &record_type);
    }
    match state.service.request_review(&id, &user.id).await {
        Ok(review) => {
            state
                .service
                .record_audit(
                    Some(&user.id),
                    &user.username,
                    "review.request",
                    &record_type,
                    &id,
                    json!({ "revision": review.revision }),
                )
                .await;
            (StatusCode::OK, Json(review_json(&review))).into_response()
        }
        Err(error) => map_app_error(error),
    }
}

async fn decide(
    state: AppState,
    headers: HeaderMap,
    record_type: String,
    id: String,
    payload: Option<Json<ReviewPayload>>,
    decision: ReviewDecision,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Approve).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    if !policy.scope_for(Action::Approve).allows_any() {
        return forbidden_ownership_response(&user, &record_type);
    }
    let record = match load_in_type(&state, &id, &record_type).await {
        Ok(record) => record,
        Err(response) => return *response,
    };
    // Approving is a decision on this specific record, so an Own scope limits it to
    // the author's records, and approve-and-publish also needs the Publish grant.
    let author = record.created_by.as_deref();
    if !policy.allows_record(Action::Approve, Some(&user.id), author) {
        return forbidden_ownership_response(&user, &record_type);
    }
    if decision == ReviewDecision::Approve
        && state.service.publishes_on_approve(&record_type)
        && !policy.allows_record(Action::Publish, Some(&user.id), author)
    {
        return problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            format!(
                "{} does not permit publishing on approval for this record type.",
                user.your_role()
            ),
            None,
        );
    }
    let note = payload.and_then(|Json(body)| body.note);
    let action = match decision {
        ReviewDecision::Approve => "review.approve",
        ReviewDecision::Reject => "review.reject",
    };
    match state
        .service
        .decide_review(&id, decision, &user.id, note)
        .await
    {
        Ok(review) => {
            state
                .service
                .record_audit(
                    Some(&user.id),
                    &user.username,
                    action,
                    &record_type,
                    &id,
                    json!({ "revision": review.revision }),
                )
                .await;
            (StatusCode::OK, Json(review_json(&review))).into_response()
        }
        Err(error) => map_app_error(error),
    }
}

pub(super) async fn approve_review(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
    payload: Option<Json<ReviewPayload>>,
) -> Response {
    decide(
        state,
        headers,
        record_type,
        id,
        payload,
        ReviewDecision::Approve,
    )
    .await
}

pub(super) async fn reject_review(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
    payload: Option<Json<ReviewPayload>>,
) -> Response {
    decide(
        state,
        headers,
        record_type,
        id,
        payload,
        ReviewDecision::Reject,
    )
    .await
}
