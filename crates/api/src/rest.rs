//! REST content delivery API under `/api/v1` (ADRs 0057, 0066 and 0069).

use crate::{admin::AppState, auth};
use application::{
    query::{Direction, Operator, Predicate, PublishedQuery, Sort},
    Action, ApplicationError, ResolvedRecord, User,
};
use axum::{
    extract::{Path, Query},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod audit;
mod cache;
mod expand;
mod forms;
mod lifecycle;
mod manifest;
mod preview;
mod records;
mod review;
mod schedule;
mod search;
mod translations;

use audit::*;
use cache::*;
use expand::*;
use forms::*;
use lifecycle::*;
use manifest::*;
use preview::*;
use records::*;
use review::*;
use schedule::*;
use search::*;
use translations::*;

pub fn router() -> Router {
    Router::new()
        .route(
            "/content/{record_type}",
            get(list_content).post(create_content),
        )
        .route(
            "/content/{record_type}/by-slug/{slug}",
            get(get_content_by_slug),
        )
        .route(
            "/content/{record_type}/{id}",
            get(get_content).put(update_content).delete(delete_content),
        )
        .route("/content/{record_type}/{id}/publish", post(publish_content))
        .route(
            "/content/{record_type}/{id}/schedule",
            get(get_schedule).put(set_schedule),
        )
        .route(
            "/content/{record_type}/{id}/review/request",
            post(request_review),
        )
        .route(
            "/content/{record_type}/{id}/review/approve",
            post(approve_review),
        )
        .route(
            "/content/{record_type}/{id}/review/reject",
            post(reject_review),
        )
        .route(
            "/content/{record_type}/{id}/unpublish",
            post(unpublish_content),
        )
        .route(
            "/content/{record_type}/{id}/translations/{locale}",
            put(save_translation).delete(delete_translation),
        )
        .route(
            "/content/{record_type}/{id}/translations/{locale}/publish",
            post(publish_translation),
        )
        .route(
            "/content/{record_type}/{id}/translations/{locale}/unpublish",
            post(unpublish_translation),
        )
        .route("/content/{record_type}/{id}/revisions", get(list_revisions))
        .route(
            "/content/{record_type}/{id}/revisions/{revision}/restore",
            post(restore_revision),
        )
        .route(
            "/content/{record_type}/{id}/preview-token",
            post(create_preview_token),
        )
        .route("/preview/{token}", get(get_signed_preview))
        .route("/singletons/{record_type}", get(get_singleton))
        .route("/search", get(search_published))
        .route("/search/suggest", get(suggest_published))
        .route("/openapi.json", get(get_openapi_spec))
        .route("/schema.json", get(get_json_schema))
        .route("/manifest", get(get_manifest))
        .route("/forms/{form_key}", get(get_form_definition))
        .route("/forms/{form_key}/submissions", post(submit_form))
        .route("/audit", get(list_audit_events))
}

async fn get_openapi_spec(Extension(state): Extension<AppState>) -> Response {
    let spec = crate::codegen::generate_openapi(&state.registry);
    let mut response = Json(spec).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, public_cache_control(&state, None));
    response
}

/// Stable machine-readable code for a problem: the title in lower snake case. Titles are
/// fixed per kind of error, so clients can branch on `code` without parsing `detail`.
pub(crate) fn problem_code(title: &str) -> String {
    title
        .to_ascii_lowercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

/// Turns a plain-text error from the API into `application/problem+json`. Axum's own
/// rejections (a malformed query value, a missing body) answer in text; clients should not
/// have to handle two shapes.
pub(crate) async fn problem_json_errors(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    let response = next.run(request).await;
    let status = response.status();
    if !is_api || !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/"));
    if is_json {
        return response;
    }
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    let title = status.canonical_reason().unwrap_or("Error");
    let detail = if text.is_empty() {
        title.to_string()
    } else {
        text
    };
    let mut converted = problem(status, title, detail, None);
    for (name, value) in parts.headers.iter() {
        if name != header::CONTENT_TYPE && name != header::CONTENT_LENGTH {
            converted.headers_mut().append(name.clone(), value.clone());
        }
    }
    converted
}

/// Parses an optional `Idempotency-Key` header (ADR 0094). Keys must be 1–255 visible
/// ASCII characters so malformed keys are refused with `400 Bad Request`.
pub(super) fn parse_idempotency_key(headers: &HeaderMap) -> Result<Option<String>, Box<Response>> {
    let Some(raw) = headers.get("idempotency-key") else {
        return Ok(None);
    };
    let text = raw.to_str().map_err(|_| {
        Box::new(problem(
            StatusCode::BAD_REQUEST,
            "Invalid Idempotency-Key",
            "Idempotency-Key must be visible ASCII.",
            None,
        ))
    })?;
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 255 || !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Box::new(problem(
            StatusCode::BAD_REQUEST,
            "Invalid Idempotency-Key",
            "Idempotency-Key must be 1 to 255 visible ASCII characters.",
            None,
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(super) fn idempotency_scope(actor_id: &str, method: &str, path: &str, key: &str) -> String {
    format!("{actor_id}:{method}:{path}:{key}")
}

pub(super) fn idempotency_hash(bytes: &[u8]) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(bytes);
    format!(
        "sha256:{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Checks whether `(scope_key, request_hash)` already has a stored response.
/// Returns `Ok(Some(replayed))` on exact replay, `Err(409)` when the key was reused with
/// a different request payload, or `Ok(None)` when the request is fresh.
pub(super) async fn check_idempotency(
    state: &AppState,
    scope_key: &str,
    request_hash: &str,
) -> Result<Option<Response>, Box<Response>> {
    let existing = state
        .service
        .repository()
        .get_idempotency_key(scope_key)
        .await
        .map_err(|error| Box::new(map_app_error(ApplicationError::Storage(error))))?;
    let Some(record) = existing else {
        return Ok(None);
    };
    if record.request_hash != request_hash {
        return Err(Box::new(problem(
            StatusCode::CONFLICT,
            "Idempotency conflict",
            "Idempotency-Key was already used with a different request payload.",
            None,
        )));
    }
    let status = StatusCode::from_u16(record.status_code).unwrap_or(StatusCode::OK);
    let mut response = (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        record.response_body,
    )
        .into_response();
    response.headers_mut().insert(
        header::HeaderName::from_static("idempotency-replayed"),
        HeaderValue::from_static("true"),
    );
    Ok(Some(response))
}

pub(super) async fn save_idempotency(
    state: &AppState,
    scope_key: String,
    request_hash: String,
    status: StatusCode,
    response_body: String,
) {
    let now = application::publication_clock().unwrap_or(0).to_string();
    let record = storage::IdempotencyRecord {
        scope_key,
        request_hash,
        status_code: status.as_u16(),
        response_body,
        created_at: now,
    };
    if let Err(error) = state
        .service
        .repository()
        .store_idempotency_key(&record)
        .await
    {
        eprintln!("Warning: failed to persist idempotency key: {error}");
    }
}

fn problem(
    status: StatusCode,
    title: &str,
    detail: impl Into<String>,
    errors: Option<Value>,
) -> Response {
    let mut body = json!({
        "type": "about:blank",
        "title": title,
        "status": status.as_u16(),
        "code": problem_code(title),
        "detail": detail.into(),
    });
    if let (Some(errors), Some(object)) = (errors, body.as_object_mut()) {
        object.insert("errors".to_string(), errors);
    }
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    response
}

/// A save succeeded but publishing it failed. The draft is kept, so the response keeps
/// the status the error maps to and names the saved revision to publish next.
pub(super) fn publish_after_save_error(
    revision: i64,
    id: &str,
    error: ApplicationError,
) -> Response {
    let detail = format!(
        "Draft saved as revision {revision}, but publishing failed: {error}. \
         Publish with POST /api/v1/content/{{type}}/{id}/publish and If-Match: {revision}."
    );
    let status = map_app_error(error).status();
    problem(
        status,
        "Draft saved, not published",
        detail,
        Some(json!({ "saved_revision": revision })),
    )
}

fn map_app_error(error: ApplicationError) -> Response {
    match error {
        ApplicationError::Validation(fields) => {
            let list: Vec<Value> = fields
                .into_iter()
                .map(|field| json!({ "path": field.path, "message": field.message }))
                .collect();
            problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Validation failed",
                "One or more fields failed validation.",
                Some(Value::Array(list)),
            )
        }
        ApplicationError::InvalidRelation(message) => problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid relation",
            message,
            None,
        ),
        ApplicationError::ReviewRequired => problem(
            StatusCode::CONFLICT,
            "Review required",
            "This record needs an approved review before it can be published.",
            None,
        ),
        ApplicationError::InvalidReview(message) => {
            problem(StatusCode::CONFLICT, "Invalid review", message, None)
        }
        ApplicationError::RecordReferenced(inbound) => problem(
            StatusCode::CONFLICT,
            "Record is referenced",
            inbound.to_string(),
            None,
        ),
        ApplicationError::InvalidQuery(message) => {
            problem(StatusCode::BAD_REQUEST, "Invalid query", message, None)
        }
        ApplicationError::NotFound(message) => {
            problem(StatusCode::NOT_FOUND, "Not found", message, None)
        }
        ApplicationError::PublicationConflict => problem(
            StatusCode::CONFLICT,
            "Publication conflict",
            "The record state changed before publication could complete.",
            None,
        ),
        ApplicationError::RevisionConflict { expected, actual } => problem(
            StatusCode::CONFLICT,
            "Revision conflict",
            format!("Expected revision {expected}, but current revision is {actual}."),
            None,
        ),
        ApplicationError::ScheduleConflict => problem(
            StatusCode::CONFLICT,
            "Schedule conflict",
            "The draft or its schedule changed. Read the schedule again and retry.",
            None,
        ),
        ApplicationError::InvalidSchedule(_) => problem(
            StatusCode::BAD_REQUEST,
            "Invalid schedule",
            error.to_string(),
            None,
        ),
        ApplicationError::Storage(error) => {
            eprintln!("REST storage error: {error}");
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error",
                "An unexpected storage error occurred.",
                None,
            )
        }
    }
}

/// Authenticates strictly against persisted user API bearer tokens (ADR 0066).
/// Does not accept the legacy `GRAPHQL_ADMIN_TOKEN`.
async fn authenticate_bearer(state: &AppState, headers: &HeaderMap) -> Result<User, Box<Response>> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty());
    let Some(token) = bearer else {
        return Err(Box::new(problem(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            "A valid user API bearer token is required.",
            None,
        )));
    };
    match auth::authenticate_bearer_token(state.service.repository().as_ref(), token).await {
        Ok(Some(user)) => Ok(user),
        Ok(None) => Err(Box::new(problem(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            "The supplied bearer token is invalid or revoked.",
            None,
        ))),
        Err(error) => {
            eprintln!("REST auth error: {error}");
            Err(Box::new(problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error",
                "Could not verify credentials.",
                None,
            )))
        }
    }
}

async fn authenticate_type_policy(
    state: &AppState,
    headers: &HeaderMap,
    record_type: &str,
    required: Action,
) -> Result<(User, application::TypePolicy), Box<Response>> {
    let user = authenticate_bearer(state, headers).await?;
    let policy = state.service.resolve_policy(record_type, &user.role).await;
    if !policy.scope_for(required).allows_any() {
        return Err(Box::new(problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            format!(
                "Role '{}' does not permit this action on '{}'.",
                user.role.as_str(),
                record_type
            ),
            None,
        )));
    }
    Ok((user, policy))
}

fn forbidden_fields_response(fields: &[String]) -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "Forbidden",
        format!(
            "Your role cannot modify restricted field(s): {}.",
            fields.join(", ")
        ),
        None,
    )
}

fn forbidden_ownership_response(role: &storage::Role, record_type: &str) -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "Forbidden",
        format!(
            "Role '{}' may only access its own '{}' records.",
            role.as_str(),
            record_type
        ),
        None,
    )
}

fn known_collection_or_taxonomy(state: &AppState, record_type: &str) -> bool {
    state.content_registry.collections.contains_key(record_type)
        || state.content_registry.taxonomies.contains_key(record_type)
        || state.content_registry.components.contains_key(record_type)
        || record_type == schema::MEDIA_TYPE
}

#[cfg(test)]
mod tests;
