//! REST content delivery API under `/api/v1` (ADRs 0057, 0066 and 0069).

use crate::{
    admin::AppState,
    auth::{self, TokenCheck},
};
use application::{
    query::{Comparison, Direction, Operator, Predicate, PublishedQuery, Sort},
    Action, ApiActor, ApplicationError, ResolvedRecord,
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
use std::fmt::Write as _;

mod audit;
mod cache;
mod expand;
mod forms;
mod lifecycle;
mod manifest;
mod preview;
mod records;
mod redirects;
mod review;
mod schedule;
mod search;
mod translations;

use audit::list_audit_events;
use cache::{
    body_etag, if_none_match_matches, not_modified_response, public_cache_control,
    public_record_response, with_cache_headers,
};
use expand::{expand_rest_record, expand_rest_records_batch, expand_specs_for, ExpandBudget};
use forms::{get_form_definition, submit_form};
use lifecycle::{
    delete_content, list_revisions, publish_content, restore_revision, unpublish_content,
};
use manifest::{get_json_schema, get_manifest};
use preview::{create_preview_token, get_signed_preview};
use records::{
    create_content, get_content, get_content_by_slug, get_singleton, list_content, update_content,
    RestRecord, UpdatePayload,
};
use redirects::list_redirects;
use review::{approve_review, reject_review, request_review};
use schedule::{get_schedule, set_schedule};
use search::{search_published, suggest_published};
use translations::{
    delete_translation, publish_translation, save_translation, unpublish_translation,
};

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
        .route("/redirects", get(list_redirects))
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
    for (name, value) in &parts.headers {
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
        digest.iter().fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
    )
}

/// Outcome of atomically claiming an `Idempotency-Key` slot before a REST mutation.
pub(super) enum IdempotencyGate {
    /// Caller owns the slot under `claim_token` and must pass it to transaction completion
    /// or release so a stale request cannot overwrite a reclaimed slot.
    Acquired { claim_token: String },
    /// A committed outcome was already stored; return this response immediately.
    Replay(Response),
    /// A `create` transaction committed and recorded its sentinel record ID before crashing;
    /// the caller should finish any pending publish, then reconstruct and cache the response.
    RecoverCreated {
        record_id: String,
        pending_publish: bool,
        claim_token: String,
    },
}

/// Atomically claims `(scope_key, request_hash)` before a mutation runs.
///
/// Prevents both concurrent duplicate execution (`409 idempotency_in_progress`) and key reuse
/// with a different payload (`409 idempotency_conflict`).
pub(super) async fn claim_idempotency(
    state: &AppState,
    scope_key: &str,
    request_hash: &str,
) -> Result<IdempotencyGate, Box<Response>> {
    let now_unix = application::publication_clock().unwrap_or(0);
    let claim = state
        .service
        .claim_idempotency_key(scope_key, request_hash, now_unix)
        .await
        .map_err(|error| Box::new(map_app_error(error)))?;
    match claim {
        storage::IdempotencyClaim::Acquired { claim_token } => {
            Ok(IdempotencyGate::Acquired { claim_token })
        }
        storage::IdempotencyClaim::Conflict => Err(Box::new(problem(
            StatusCode::CONFLICT,
            "Idempotency conflict",
            "Idempotency-Key was already used with a different request payload.",
            None,
        ))),
        storage::IdempotencyClaim::InProgress => Err(Box::new(problem(
            StatusCode::CONFLICT,
            "Idempotency in progress",
            "A request with this Idempotency-Key is currently being processed; retry shortly.",
            None,
        ))),
        storage::IdempotencyClaim::Replay(record) => {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&record.response_body) {
                if let Some(created_id) = map
                    .get(storage::IDEMPOTENCY_CREATED_ID_SENTINEL)
                    .and_then(Value::as_str)
                {
                    let pending_publish = map
                        .get(storage::IDEMPOTENCY_PENDING_PUBLISH_SENTINEL)
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    return Ok(IdempotencyGate::RecoverCreated {
                        record_id: created_id.to_owned(),
                        pending_publish,
                        claim_token: record.claim_token,
                    });
                }
            }
            let status = StatusCode::from_u16(record.status_code).unwrap_or(StatusCode::OK);
            Ok(IdempotencyGate::Replay(replayed_json_response(
                status,
                record.response_body,
            )))
        }
    }
}

pub(super) fn replayed_json_response(status: StatusCode, body: String) -> Response {
    crate::metrics::global_metrics().record_idempotency_replay();
    let content_type = if status.is_client_error() || status.is_server_error() {
        HeaderValue::from_static("application/problem+json")
    } else {
        HeaderValue::from_static("application/json")
    };
    let mut response = (status, [(header::CONTENT_TYPE, content_type)], body).into_response();
    response.headers_mut().insert(
        header::HeaderName::from_static("idempotency-replayed"),
        HeaderValue::from_static("true"),
    );
    response
}

/// Releases an uncommitted in-progress idempotency claim when a mutation fails before commit.
pub(super) async fn release_idempotency(state: &AppState, scope_key: &str, claim_token: &str) {
    if let Err(error) = state
        .service
        .release_idempotency_key(scope_key, claim_token)
        .await
    {
        tracing::warn!(error = %error, "Failed to release idempotency key");
    }
}

/// Upgrades a committed idempotency key with the full rendered HTTP response envelope.
pub(super) async fn complete_idempotency(
    state: &AppState,
    scope_key: &str,
    claim_token: &str,
    status: StatusCode,
    response_body: &str,
) {
    if let Err(error) = state
        .service
        .complete_idempotency_key(scope_key, claim_token, status.as_u16(), response_body)
        .await
    {
        tracing::warn!(error = %error, "Failed to update cached idempotency response");
    }
}

/// Serialises a REST JSON response body to bytes, returning a `500 Internal Server Error`
/// Problem Details response instead of masking serialisation failures with an empty body.
pub(super) fn serialize_json_vec<T: Serialize>(value: &T) -> Result<Vec<u8>, Box<Response>> {
    serde_json::to_vec(value).map_err(|error| {
        tracing::error!(error = %error, "REST JSON serialisation failed");
        Box::new(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal server error",
            "Failed to serialise JSON response.",
            None,
        ))
    })
}

/// Serialises a REST JSON response body to a UTF-8 string, returning a `500` Problem Details
/// response instead of masking serialisation failures with an empty string.
pub(super) fn serialize_json_string<T: Serialize>(value: &T) -> Result<String, Box<Response>> {
    serde_json::to_string(value).map_err(|error| {
        tracing::error!(error = %error, "REST JSON serialisation failed");
        Box::new(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal server error",
            "Failed to serialise JSON response.",
            None,
        ))
    })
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

/// Builds the HTTP status and JSON body for a save-succeeded / publish-failed outcome so
/// callers can both return it and persist it under an `Idempotency-Key`.
pub(super) fn publish_after_save_error_payload(
    revision: i64,
    id: &str,
    error: ApplicationError,
) -> (StatusCode, Value) {
    let detail = format!(
        "Draft saved as revision {revision}, but publishing failed: {error}. \
         Publish with POST /api/v1/content/{{type}}/{id}/publish and If-Match: {revision}."
    );
    let status = map_app_error(error).status();
    let title = "Draft saved, not published";
    let body = json!({
        "type": "about:blank",
        "title": title,
        "status": status.as_u16(),
        "code": problem_code(title),
        "detail": detail,
        "errors": { "saved_revision": revision },
    });
    (status, body)
}

/// A save succeeded but publishing it failed. The draft is kept, so the response keeps
/// the status the error maps to and names the saved revision to publish next.
pub(super) fn publish_after_save_error(
    revision: i64,
    id: &str,
    error: ApplicationError,
) -> Response {
    let (status, body) = publish_after_save_error_payload(revision, id, error);
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    response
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
        ApplicationError::IdempotencyFenced => problem(
            StatusCode::CONFLICT,
            "Idempotency fenced",
            "The idempotency claim expired or was superseded by another request. Retry with the same key to observe the outcome.",
            None,
        ),
        ApplicationError::Storage(error) => {
            tracing::error!(error = %error, "REST storage error");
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
async fn authenticate_bearer(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<ApiActor, Box<Response>> {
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
    match auth::authenticate_bearer_token(state.service.identity(), token).await {
        Ok(TokenCheck::Valid(actor)) => Ok(actor),
        Ok(TokenCheck::Expired) => Err(Box::new(problem(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            "The supplied bearer token has expired.",
            None,
        ))),
        Ok(TokenCheck::Unknown) => Err(Box::new(problem(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            "The supplied bearer token is invalid or revoked.",
            None,
        ))),
        Err(error) => {
            tracing::error!(error = %error, "REST bearer authentication lookup failed");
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
) -> Result<(ApiActor, application::TypePolicy), Box<Response>> {
    let user = authenticate_bearer(state, headers).await?;
    let policy = user.policy(&state.service, record_type).await;
    if !policy.scope_for(required).allows_any() {
        return Err(Box::new(problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            format!(
                "{} does not permit this action on '{record_type}'.",
                user.role_label()
            ),
            None,
        )));
    }
    Ok((user, policy))
}

fn forbidden_fields_response(user: &ApiActor, fields: &[String]) -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "Forbidden",
        format!(
            "{} cannot modify restricted field(s): {}.",
            user.your_role(),
            fields.join(", ")
        ),
        None,
    )
}

fn forbidden_ownership_response(user: &ApiActor, record_type: &str) -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "Forbidden",
        format!(
            "{} may only access its own '{record_type}' records.",
            user.role_label()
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

/// Builds an RFC 8288 `Link` header (`rel="first"`, `rel="prev"`, `rel="next"`)
/// for paginated REST collections while preserving all non-pagination query
/// parameters verbatim. Returns `None` when a single page covers the entire set.
pub(super) fn pagination_link_header(
    path: &str,
    raw_query: Option<&str>,
    limit: usize,
    offset: usize,
    has_next: bool,
) -> Option<HeaderValue> {
    if offset == 0 && !has_next {
        return None;
    }
    let preserved: Vec<&str> = raw_query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let key = pair.split_once('=').map_or(*pair, |(k, _)| k);
            key != "limit" && key != "offset"
        })
        .collect();

    let format_url = |target_offset: usize| {
        let mut params = preserved
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>();
        params.push(format!("limit={limit}"));
        params.push(format!("offset={target_offset}"));
        format!("{path}?{}", params.join("&"))
    };

    let mut links = Vec::with_capacity(3);
    links.push(format!("<{}>; rel=\"first\"", format_url(0)));
    if offset > 0 {
        let prev_offset = offset.saturating_sub(limit);
        links.push(format!("<{}>; rel=\"prev\"", format_url(prev_offset)));
    }
    if has_next {
        let next_offset = offset.saturating_add(limit);
        links.push(format!("<{}>; rel=\"next\"", format_url(next_offset)));
    }
    HeaderValue::from_str(&links.join(", ")).ok()
}

#[cfg(test)]
mod tests;
