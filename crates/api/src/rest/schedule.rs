//! Publication schedule for a draft: read and set or clear (ADR 0085, Seder schedule API).

use super::*;

#[derive(Deserialize)]
pub(super) struct SchedulePayload {
    /// Draft revision read from the schedule endpoint.
    revision: i64,
    /// Schedule version read from the schedule endpoint; a stale value is refused.
    version: i64,
    /// RFC 3339 in UTC, or `null`.
    #[serde(default)]
    publish_at: Option<String>,
    #[serde(default)]
    unpublish_at: Option<String>,
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn timestamp(time: Option<i64>) -> Value {
    time.and_then(|time| schema::value::rfc3339_from_unix(&time.to_string()))
        .map_or(Value::Null, Value::String)
}

fn schedule_json(publication: &application::Publication) -> Value {
    json!({
        "publish_at": timestamp(publication.schedule.publish_at),
        "unpublish_at": timestamp(publication.schedule.unpublish_at),
        "revision": publication.schedule.revision,
        "version": publication.schedule.version,
        "error": publication.schedule.error,
    })
}

fn deadline(value: Option<String>) -> Result<Option<i64>, Box<Response>> {
    match value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        None => Ok(None),
        Some(text) => schema::value::unix_from_datetime(text)
            .map(Some)
            .ok_or_else(|| {
                Box::new(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "Invalid schedule",
                    "Schedule times must be RFC 3339 in UTC, for example 2026-12-18T09:00:00Z.",
                    None,
                ))
            }),
    }
}

async fn draft_in_type(
    state: &AppState,
    record_type: &str,
    id: &str,
) -> Result<storage::Record, Box<Response>> {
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

pub(super) async fn get_schedule(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Publish).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match draft_in_type(&state, &record_type, &id).await {
        Ok(existing) => existing,
        Err(response) => return *response,
    };
    if !policy.allows_record(
        Action::Publish,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.publication(std::slice::from_ref(&id)).await {
        Ok(mut map) => match map.remove(&id) {
            Some(publication) => {
                (StatusCode::OK, Json(schedule_json(&publication))).into_response()
            }
            None => problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found."),
                None,
            ),
        },
        Err(error) => map_app_error(error),
    }
}

pub(super) async fn set_schedule(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
    Json(payload): Json<SchedulePayload>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Publish).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match draft_in_type(&state, &record_type, &id).await {
        Ok(existing) => existing,
        Err(response) => return *response,
    };
    if !policy.allows_record(
        Action::Publish,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    let publish_at = match deadline(payload.publish_at) {
        Ok(value) => value,
        Err(response) => return *response,
    };
    let unpublish_at = match deadline(payload.unpublish_at) {
        Ok(value) => value,
        Err(response) => return *response,
    };
    let change = storage::ScheduleChange {
        version: payload.version,
        revision: payload.revision,
        publish_at,
        unpublish_at,
    };
    if let Err(error) = state
        .service
        .change_schedule(&id, change, now_seconds())
        .await
    {
        return map_app_error(error);
    }
    state
        .service
        .record_audit(
            Some(&user.id),
            &user.username,
            "schedule",
            &record_type,
            &id,
            json!({ "publish_at": publish_at, "unpublish_at": unpublish_at }),
        )
        .await;
    match state.service.publication(std::slice::from_ref(&id)).await {
        Ok(mut map) => match map.remove(&id) {
            Some(publication) => {
                (StatusCode::OK, Json(schedule_json(&publication))).into_response()
            }
            None => problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found."),
                None,
            ),
        },
        Err(error) => map_app_error(error),
    }
}
