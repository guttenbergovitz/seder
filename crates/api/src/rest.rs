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

const DEFAULT_PUBLIC_CACHE_MAX_AGE: u64 = 60;
const MAX_PUBLIC_CACHE_MAX_AGE: u64 = 86_400;

fn public_cache_max_age(state: &AppState, record_type: Option<&str>) -> u64 {
    if let Some(type_key) = record_type {
        if let Some(seconds) = state
            .content_registry
            .get_type(type_key)
            .and_then(|def| def.constants.get("cache_seconds"))
            .and_then(Value::as_u64)
        {
            return seconds.min(MAX_PUBLIC_CACHE_MAX_AGE);
        }
    }
    std::env::var("PUBLIC_CACHE_MAX_AGE")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|secs| secs.min(MAX_PUBLIC_CACHE_MAX_AGE))
        .unwrap_or(DEFAULT_PUBLIC_CACHE_MAX_AGE)
}

fn public_cache_control(state: &AppState, record_type: Option<&str>) -> HeaderValue {
    let max_age = public_cache_max_age(state, record_type);
    if max_age == 0 {
        HeaderValue::from_static("public, no-cache")
    } else {
        let swr = max_age.saturating_mul(5).min(MAX_PUBLIC_CACHE_MAX_AGE);
        HeaderValue::from_str(&format!(
            "public, max-age={max_age}, stale-while-revalidate={swr}"
        ))
        .unwrap_or_else(|_| HeaderValue::from_static("public, max-age=60"))
    }
}

/// RFC 9110 §13.1.2 weak comparison for `If-None-Match`.
fn strip_weak_etag(tag: &str) -> &str {
    let t = tag.trim();
    t.strip_prefix("W/")
        .or_else(|| t.strip_prefix("w/"))
        .unwrap_or(t)
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let target = strip_weak_etag(etag);
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        value.to_str().ok().is_some_and(|raw| {
            raw.split(',').any(|candidate| {
                let c = candidate.trim();
                c == "*" || strip_weak_etag(c) == target
            })
        })
    })
}

async fn public_record_response(
    state: &AppState,
    headers: &HeaderMap,
    resolved: ResolvedRecord,
    format_param: Option<&str>,
    locale: Option<&str>,
    expand_param: Option<&str>,
) -> Response {
    let is_markdown = crate::llms::wants_markdown(headers, format_param);
    let etag = if is_markdown {
        format!("\"{}-md\"", resolved.record.revision)
    } else {
        format!("\"{}\"", resolved.record.revision)
    };
    let cache_control = public_cache_control(state, Some(&resolved.record.record_type));
    if if_none_match_matches(headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        let h = response.headers_mut();
        h.insert(header::CACHE_CONTROL, cache_control);
        h.insert(header::VARY, HeaderValue::from_static("Accept"));
        if let Ok(value) = HeaderValue::from_str(&etag) {
            h.insert(header::ETAG, value);
        }
        return response;
    }
    let mut response = if is_markdown {
        crate::llms::markdown_record_response(&state.content_registry, &resolved, true)
    } else {
        let mut rest_record = RestRecord::from(resolved);
        let expand_specs = parse_expand_param(expand_param);
        if !expand_specs.is_empty() {
            expand_rest_record(state, &mut rest_record, locale, &expand_specs).await;
        }
        (StatusCode::OK, Json(rest_record)).into_response()
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, cache_control);
    h.insert(header::VARY, HeaderValue::from_static("Accept"));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, value);
    }
    response
}

const MAX_EXPAND_SPECS: usize = 16;
const MAX_EXPAND_ITEMS_PER_FIELD: usize = 50;

#[derive(Debug, Clone)]
struct ExpandSpec {
    field: String,
    nested: Option<String>,
}

fn parse_expand_param(raw: Option<&str>) -> Vec<ExpandSpec> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(',')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .take(MAX_EXPAND_SPECS)
        .filter_map(|segment| {
            let mut parts = segment.split('.');
            let field = parts.next()?.trim();
            if field.is_empty() {
                return None;
            }
            let nested = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            // Enforce ADR 0082 max depth 2: reject paths with 3+ segments.
            if parts.next().is_some() {
                return None;
            }
            Some(ExpandSpec {
                field: field.to_string(),
                nested,
            })
        })
        .collect()
}

async fn resolve_single_expanded_target(
    state: &AppState,
    field_def: &schema::Field,
    target_id: &str,
    locale: Option<&str>,
    visited: &std::collections::HashSet<String>,
) -> Option<(RestRecord, bool)> {
    if visited.contains(target_id) {
        return None;
    }
    match field_def {
        schema::Field::Relation { to, .. } => {
            let resolved = state
                .service
                .public_record_view_localized(target_id, locale)
                .await
                .ok()??;
            if resolved.record.record_type != *to {
                return None;
            }
            Some((RestRecord::from(resolved), false))
        }
        schema::Field::Image(_) | schema::Field::File(_) => {
            let resolved = state
                .service
                .public_record_view_localized(target_id, None)
                .await
                .ok()??;
            if resolved.record.record_type != schema::MEDIA_TYPE {
                return None;
            }
            Some((RestRecord::from(resolved), true))
        }
        _ => None,
    }
}

fn expanded_record_to_value(record: RestRecord, is_media: bool) -> Value {
    let mut val = serde_json::to_value(&record).unwrap_or(Value::Null);
    if is_media {
        if let Some(obj) = val.as_object_mut() {
            if let Some(filename) = record.data.get("filename").and_then(Value::as_str) {
                obj.insert(
                    "url".to_string(),
                    Value::String(format!("/media/{}/{filename}", record.id)),
                );
            }
        }
    }
    val
}

async fn expand_rest_record(
    state: &AppState,
    record: &mut RestRecord,
    locale: Option<&str>,
    specs: &[ExpandSpec],
) {
    let mut visited = std::collections::HashSet::new();
    visited.insert(record.id.clone());
    expand_rest_record_depth(state, record, locale, specs, &visited, 0).await;
}

fn expand_rest_record_depth<'a>(
    state: &'a AppState,
    record: &'a mut RestRecord,
    locale: Option<&'a str>,
    specs: &'a [ExpandSpec],
    visited: &'a std::collections::HashSet<String>,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if depth >= 2 || specs.is_empty() {
            return;
        }
        let Some(def) = state.content_registry.get_type(&record.record_type) else {
            return;
        };
        let mut grouped: std::collections::BTreeMap<&str, Vec<ExpandSpec>> =
            std::collections::BTreeMap::new();
        for spec in specs {
            let entry = grouped.entry(spec.field.as_str()).or_default();
            if let Some(nested) = &spec.nested {
                entry.push(ExpandSpec {
                    field: nested.clone(),
                    nested: None,
                });
            }
        }
        for (field_name, nested_specs) in grouped {
            let Some(field_def) = def.fields.get(field_name) else {
                continue;
            };
            let Some(raw_val) = record.data.get(field_name).cloned() else {
                continue;
            };
            match raw_val {
                Value::String(target_id) => {
                    if let Some((mut target, is_media)) = resolve_single_expanded_target(
                        state, field_def, &target_id, locale, visited,
                    )
                    .await
                    {
                        if !nested_specs.is_empty() && !is_media {
                            let mut next_visited = visited.clone();
                            next_visited.insert(target.id.clone());
                            expand_rest_record_depth(
                                state,
                                &mut target,
                                locale,
                                &nested_specs,
                                &next_visited,
                                depth + 1,
                            )
                            .await;
                        }
                        record.expanded.insert(
                            field_name.to_string(),
                            expanded_record_to_value(target, is_media),
                        );
                    }
                }
                Value::Array(items) => {
                    let mut resolved_items = Vec::new();
                    for item in items.iter().take(MAX_EXPAND_ITEMS_PER_FIELD) {
                        let Some(target_id) = item.as_str() else {
                            continue;
                        };
                        if let Some((mut target, is_media)) = resolve_single_expanded_target(
                            state, field_def, target_id, locale, visited,
                        )
                        .await
                        {
                            if !nested_specs.is_empty() && !is_media {
                                let mut next_visited = visited.clone();
                                next_visited.insert(target.id.clone());
                                expand_rest_record_depth(
                                    state,
                                    &mut target,
                                    locale,
                                    &nested_specs,
                                    &next_visited,
                                    depth + 1,
                                )
                                .await;
                            }
                            resolved_items.push(expanded_record_to_value(target, is_media));
                        }
                    }
                    record
                        .expanded
                        .insert(field_name.to_string(), Value::Array(resolved_items));
                }
                _ => {}
            }
        }
    })
}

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

async fn get_form_definition(
    Extension(state): Extension<AppState>,
    Path(form_key): Path<String>,
) -> Response {
    let Some(form) = state.registry.forms.get(&form_key) else {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown form '{form_key}'."),
            None,
        );
    };
    Json(serde_json::json!({
        "key": form_key,
        "name": form.name,
        "description": form.description,
        "submit_label": form.submit_label.as_deref().unwrap_or("Submit"),
        "confirmation": form.confirmation.as_deref().unwrap_or("Thank you for your submission."),
        "honeypot": form.honeypot,
        "fields": form.fields,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct FormSubmitRequest {
    data: Value,
}

fn check_form_rate_limit(bucket_key: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static BUCKETS: OnceLock<Mutex<HashMap<String, Vec<Instant>>>> = OnceLock::new();
    let map = BUCKETS.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    let window = Duration::from_secs(60);
    let Ok(mut guard) = map.lock() else {
        return true;
    };
    let entries = guard.entry(bucket_key.to_string()).or_default();
    entries.retain(|ts| now.duration_since(*ts) < window);
    if entries.len() >= 10 {
        return false;
    }
    entries.push(now);
    true
}

async fn submit_form(
    Extension(state): Extension<AppState>,
    Path(form_key): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<FormSubmitRequest>,
) -> Response {
    let Some(form) = state.registry.forms.get(&form_key).cloned() else {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown form '{form_key}'."),
            None,
        );
    };
    let client_ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local");
    let ip_hash = auth::hash_token(client_ip);
    let bucket_key = format!("{form_key}:{ip_hash}");
    if !check_form_rate_limit(&bucket_key) {
        return problem(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many requests",
            "Please wait a moment before submitting this form again.",
            None,
        );
    }

    let confirmation = form
        .confirmation
        .as_deref()
        .unwrap_or("Thank you for your submission.");

    // Honeypot check: silently accept without persisting or notifying if a bot filled the trap.
    if let Some(honeypot) = &form.honeypot {
        let trapped = payload
            .data
            .as_object()
            .and_then(|obj| obj.get(honeypot))
            .and_then(Value::as_str)
            .is_some_and(|val| !val.trim().is_empty());
        if trapped {
            return (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "accepted": true,
                    "message": confirmation,
                })),
            )
                .into_response();
        }
    }

    if let Err(errors) = schema::validate::validate_form_submission(&form, &payload.data) {
        let invalid: Vec<Value> = errors
            .into_iter()
            .map(|e| serde_json::json!({ "path": e.path, "message": e.message }))
            .collect();
        return problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Validation failed",
            "One or more form fields are invalid.",
            Some(Value::Array(invalid)),
        );
    }

    let mut clean_data = payload.data;
    if let (Some(honeypot), Some(obj)) = (&form.honeypot, clean_data.as_object_mut()) {
        obj.remove(honeypot);
    }
    let id = match auth::random_hex(16) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("form submission id error: {error}");
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error",
                "Could not store form submission.",
                None,
            );
        }
    };
    let submission = application::FormSubmission {
        id: id.clone(),
        form_key: form_key.clone(),
        data: clean_data,
        status: "unread".to_string(),
        submitted_at: auth::now_timestamp(),
        ip_hash: Some(ip_hash),
    };
    if let Err(error) = state.service.create_form_submission(&submission).await {
        return map_app_error(error);
    }

    // Non-blocking notifications: SMTP email + optional webhook.
    let form_clone = form.clone();
    let form_key_clone = form_key.clone();
    let submission_clone = submission.clone();
    tokio::spawn(async move {
        let mailer = application::mailer::Mailer::from_env();
        if let Err(error) = mailer
            .send_form_notification(&form_key_clone, &form_clone, &submission_clone)
            .await
        {
            eprintln!("form email notification failed for '{form_key_clone}': {error}");
        }
        if let Some(webhook_url) = &form_clone.webhook_url {
            if let Err(error) = application::mailer::send_form_webhook(
                webhook_url,
                &form_key_clone,
                &submission_clone,
            )
            .await
            {
                eprintln!("form webhook failed for '{form_key_clone}': {error}");
            }
        }
    });

    (
        StatusCode::CREATED,
        Json(serde_json::json!({
            "id": id,
            "form": form_key,
            "message": confirmation,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(rename = "type")]
    record_type: Option<String>,
    locale: Option<String>,
    limit: Option<usize>,
}

#[derive(Serialize)]
struct RestSearchHit {
    id: String,
    #[serde(rename = "type")]
    record_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    slug: Option<String>,
    rank: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<String>,
}

impl From<application::SearchResult> for RestSearchHit {
    fn from(hit: application::SearchResult) -> Self {
        Self {
            id: hit.id,
            record_type: hit.record_type,
            locale: hit.locale,
            title: hit.title,
            slug: hit.slug,
            rank: hit.rank,
            snippet: hit.snippet,
        }
    }
}

async fn search_published(
    Extension(state): Extension<AppState>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let record_type = query
        .record_type
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let locale = query
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match state
        .service
        .search(
            query.q.trim(),
            record_type,
            locale,
            application::SearchScope::Published,
            false,
            limit,
        )
        .await
    {
        Ok(results) => {
            let results: Vec<RestSearchHit> = results.into_iter().map(Into::into).collect();
            let mut response = Json(serde_json::json!({
                "query": query.q.trim(),
                "results": results,
            }))
            .into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                public_cache_control(&state, record_type),
            );
            response
        }
        Err(error) => map_app_error(error),
    }
}

async fn suggest_published(
    Extension(state): Extension<AppState>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(8).clamp(1, 20);
    let record_type = query
        .record_type
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let locale = query
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match state
        .service
        .search(
            query.q.trim(),
            record_type,
            locale,
            application::SearchScope::Published,
            true,
            limit,
        )
        .await
    {
        Ok(suggestions) => {
            let suggestions: Vec<RestSearchHit> = suggestions.into_iter().map(Into::into).collect();
            let mut response = Json(serde_json::json!({
                "query": query.q.trim(),
                "suggestions": suggestions,
            }))
            .into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                public_cache_control(&state, record_type),
            );
            response
        }
        Err(error) => map_app_error(error),
    }
}

#[derive(Serialize)]
struct RestAlternate {
    locale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    slug: Option<String>,
    is_default: bool,
}

#[derive(Serialize)]
struct RestRecord {
    id: String,
    #[serde(rename = "type")]
    record_type: String,
    data: Value,
    derived_fields: Vec<String>,
    seo_overridden_fields: Vec<&'static str>,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    base_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    requested_locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_locale: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    field_locales: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    alternates: Vec<RestAlternate>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    constants: std::collections::BTreeMap<String, Value>,
    #[serde(
        rename = "_expanded",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    expanded: std::collections::BTreeMap<String, Value>,
}

impl From<ResolvedRecord> for RestRecord {
    fn from(view: ResolvedRecord) -> Self {
        Self {
            id: view.record.id,
            record_type: view.record.record_type,
            data: view.record.data,
            derived_fields: view.derived_fields,
            seo_overridden_fields: view.seo_overridden_fields,
            created_at: view.record.created_at,
            updated_at: view.record.updated_at,
            locale: view.record.locale,
            base_id: view.record.base_id,
            requested_locale: view.requested_locale,
            resolved_locale: view.resolved_locale,
            field_locales: view.field_locales,
            alternates: view
                .alternates
                .into_iter()
                .map(|item| RestAlternate {
                    locale: item.locale,
                    slug: item.slug,
                    is_default: item.is_default,
                })
                .collect(),
            constants: view.constants,
            expanded: std::collections::BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
struct ListQuery {
    limit: Option<usize>,
    offset: Option<usize>,
    locale: Option<String>,
    sort: Option<String>,
    references_id: Option<String>,
    filter: Option<String>,
    predicates: Option<String>,
    expand: Option<String>,
}

#[derive(Deserialize)]
struct PredicateInput {
    field: String,
    operator: String,
    value: Value,
}

#[derive(Default, Deserialize)]
struct ReadQuery {
    #[serde(default)]
    draft: bool,
    locale: Option<String>,
    format: Option<String>,
    expand: Option<String>,
}

#[derive(Deserialize)]
struct CreatePayload {
    data: Value,
    locale: Option<String>,
    base_id: Option<String>,
    #[serde(default)]
    publish: bool,
}

#[derive(Deserialize)]
struct UpdatePayload {
    data: Value,
    #[serde(default)]
    publish: bool,
    expected_revision: Option<i64>,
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
        ApplicationError::ScheduleConflict | ApplicationError::InvalidSchedule(_) => problem(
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

async fn list_content(
    Extension(state): Extension<AppState>,
    Path(record_type): Path<String>,
    Query(query): Query<ListQuery>,
) -> Response {
    if !known_collection_or_taxonomy(&state, &record_type) {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown content type '{record_type}'."),
            None,
        );
    }
    let filter_value = match query.filter.as_deref() {
        Some(raw) => match serde_json::from_str::<Value>(raw) {
            Ok(value) => Some(value),
            Err(error) => {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "Invalid filter",
                    format!("Invalid filter JSON: {error}"),
                    None,
                )
            }
        },
        None => None,
    };
    let predicates = match query.predicates.as_deref() {
        Some(raw) => match serde_json::from_str::<Vec<PredicateInput>>(raw) {
            Ok(inputs) => {
                let mut parsed = Vec::with_capacity(inputs.len());
                for input in inputs {
                    let operator = match input.operator.to_ascii_lowercase().as_str() {
                        "eq" | "equal" => Operator::Equal,
                        "contains" => Operator::Contains,
                        other => {
                            return problem(
                                StatusCode::BAD_REQUEST,
                                "Invalid predicate",
                                format!("Unsupported predicate operator '{other}'."),
                                None,
                            )
                        }
                    };
                    parsed.push(Predicate {
                        field: input.field,
                        operator,
                        value: input.value,
                    });
                }
                parsed
            }
            Err(error) => {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "Invalid predicates",
                    format!("Invalid predicates JSON: {error}"),
                    None,
                )
            }
        },
        None => Vec::new(),
    };
    let sort = query.sort.as_deref().and_then(|raw| {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        if let Some(field) = raw.strip_prefix('-') {
            Some(Sort {
                field,
                direction: Direction::Descending,
            })
        } else {
            Some(Sort {
                field: raw,
                direction: Direction::Ascending,
            })
        }
    });
    let limit = query.limit.unwrap_or(10).min(100);
    let offset = query.offset.unwrap_or(0);
    match state
        .service
        .query_published(
            &record_type,
            PublishedQuery {
                legacy_filter: filter_value.as_ref(),
                predicates: &predicates,
                locale: query.locale.as_deref(),
                references_id: query.references_id.as_deref(),
                sort,
                limit,
                offset,
            },
        )
        .await
    {
        Ok(records) => {
            let mut items: Vec<RestRecord> = records.into_iter().map(RestRecord::from).collect();
            let expand_specs = parse_expand_param(query.expand.as_deref());
            if !expand_specs.is_empty() {
                for item in &mut items {
                    expand_rest_record(&state, item, query.locale.as_deref(), &expand_specs).await;
                }
            }
            let count = items.len();
            let mut response = (
                StatusCode::OK,
                Json(json!({
                    "items": items,
                    "meta": { "limit": limit, "offset": offset, "count": count }
                })),
            )
                .into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                public_cache_control(&state, Some(&record_type)),
            );
            response
        }
        Err(error) => map_app_error(error),
    }
}

#[derive(Default, Deserialize)]
struct SlugQuery {
    locale: Option<String>,
    format: Option<String>,
    expand: Option<String>,
}

async fn get_content_by_slug(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, slug)): Path<(String, String)>,
    Query(query): Query<SlugQuery>,
) -> Response {
    if !known_collection_or_taxonomy(&state, &record_type) {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown content type '{record_type}'."),
            None,
        );
    }
    match state
        .service
        .public_record_by_slug(&record_type, &slug, query.locale.as_deref())
        .await
    {
        Ok(Some(resolved)) => {
            public_record_response(
                &state,
                &headers,
                resolved,
                query.format.as_deref(),
                query.locale.as_deref(),
                query.expand.as_deref(),
            )
            .await
        }
        Ok(None) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Published record with slug '{slug}' was not found in '{record_type}'."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn get_content(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
    Query(query): Query<ReadQuery>,
) -> Response {
    if !known_collection_or_taxonomy(&state, &record_type) {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown content type '{record_type}'."),
            None,
        );
    }
    if query.draft {
        let (user, policy) =
            match authenticate_type_policy(&state, &headers, &record_type, Action::Read).await {
                Ok(pair) => pair,
                Err(denied) => return *denied,
            };
        return match state
            .service
            .preview_record_view_localized(&id, query.locale.as_deref())
            .await
        {
            Ok(Some(mut resolved)) if resolved.record.record_type == record_type => {
                if !policy.allows_record(
                    Action::Read,
                    Some(&user.id),
                    resolved.record.created_by.as_deref(),
                ) {
                    return forbidden_ownership_response(&user.role, &record_type);
                }
                resolved.record = policy.filter_read_record(resolved.record);
                if crate::llms::wants_markdown(&headers, query.format.as_deref()) {
                    return crate::llms::markdown_record_response(
                        &state.content_registry,
                        &resolved,
                        false,
                    );
                }
                let etag = format!("\"{}\"", resolved.record.revision);
                let mut response =
                    (StatusCode::OK, Json(RestRecord::from(resolved))).into_response();
                response.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, no-store"),
                );
                if let Ok(value) = HeaderValue::from_str(&etag) {
                    response.headers_mut().insert(header::ETAG, value);
                }
                response
            }
            Ok(_) => problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            ),
            Err(error) => map_app_error(error),
        };
    }
    match state
        .service
        .public_record_view_localized(&id, query.locale.as_deref())
        .await
    {
        Ok(Some(resolved)) if resolved.record.record_type == record_type => {
            public_record_response(
                &state,
                &headers,
                resolved,
                query.format.as_deref(),
                query.locale.as_deref(),
                query.expand.as_deref(),
            )
            .await
        }
        Ok(_) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Published record '{id}' was not found in '{record_type}'."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn get_singleton(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path(record_type): Path<String>,
    Query(query): Query<ReadQuery>,
) -> Response {
    if !state.content_registry.singletons.contains_key(&record_type) {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown singleton '{record_type}'."),
            None,
        );
    }
    if query.draft {
        let (user, policy) =
            match authenticate_type_policy(&state, &headers, &record_type, Action::Read).await {
                Ok(pair) => pair,
                Err(denied) => return *denied,
            };
        let draft = match state.service.repository().list(&record_type, 1, 0).await {
            Ok(records) => match records.into_iter().next() {
                Some(record) => record,
                None => {
                    return problem(
                        StatusCode::NOT_FOUND,
                        "Not found",
                        format!("Singleton '{record_type}' has no saved draft."),
                        None,
                    )
                }
            },
            Err(error) => return map_app_error(ApplicationError::Storage(error)),
        };
        if !policy.allows_record(Action::Read, Some(&user.id), draft.created_by.as_deref()) {
            return forbidden_ownership_response(&user.role, &record_type);
        }
        return match state
            .service
            .preview_record_view_localized(&draft.id, query.locale.as_deref())
            .await
        {
            Ok(Some(mut resolved)) => {
                resolved.record = policy.filter_read_record(resolved.record);
                if crate::llms::wants_markdown(&headers, query.format.as_deref()) {
                    return crate::llms::markdown_record_response(
                        &state.content_registry,
                        &resolved,
                        false,
                    );
                }
                let mut response =
                    (StatusCode::OK, Json(RestRecord::from(resolved))).into_response();
                response.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, no-store"),
                );
                response
            }
            Ok(None) => problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Singleton '{record_type}' has no saved draft for the requested locale."),
                None,
            ),
            Err(error) => map_app_error(error),
        };
    }
    match state
        .service
        .public_singleton_view_localized(&record_type, query.locale.as_deref())
        .await
    {
        Ok(Some(resolved)) => {
            public_record_response(
                &state,
                &headers,
                resolved,
                query.format.as_deref(),
                query.locale.as_deref(),
                query.expand.as_deref(),
            )
            .await
        }
        Ok(None) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Singleton '{record_type}' is not published."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn create_content(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path(record_type): Path<String>,
    Json(payload): Json<CreatePayload>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Create).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    if payload.publish && !policy.scope_for(Action::Publish).allows_any() {
        return problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            format!(
                "Role '{}' does not permit publishing '{}' records.",
                user.role.as_str(),
                record_type
            ),
            None,
        );
    }
    if let Err(fields) = policy.check_write_data(&payload.data, None) {
        return forbidden_fields_response(&fields);
    }
    let record = match state
        .service
        .create_draft_localized_by(
            &record_type,
            payload.data,
            payload.locale,
            payload.base_id,
            Some(user.id.clone()),
        )
        .await
    {
        Ok(record) => record,
        Err(error) => return map_app_error(error),
    };
    state
        .service
        .record_audit(
            Some(&user.id),
            &user.username,
            "create",
            &record_type,
            &record.id,
            json!({ "revision": record.revision }),
        )
        .await;
    if payload.publish {
        if let Err(error) = state.service.publish_snapshot(&record).await {
            return map_app_error(error);
        }
        state
            .service
            .record_audit(
                Some(&user.id),
                &user.username,
                "publish",
                &record_type,
                &record.id,
                json!({ "revision": record.revision }),
            )
            .await;
    }
    match state.service.resolve_record(record).await {
        Ok(mut resolved) => {
            resolved.record = policy.filter_read_record(resolved.record);
            (StatusCode::CREATED, Json(RestRecord::from(resolved))).into_response()
        }
        Err(error) => map_app_error(error),
    }
}

async fn update_content(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
    Json(payload): Json<UpdatePayload>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Update).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Update,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    if payload.publish
        && !policy.allows_record(
            Action::Publish,
            Some(&user.id),
            existing.created_by.as_deref(),
        )
    {
        return problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            format!(
                "Role '{}' does not permit publishing this '{}' record.",
                user.role.as_str(),
                record_type
            ),
            None,
        );
    }
    if let Err(fields) = policy.check_write_data(&payload.data, Some(&existing.data)) {
        return forbidden_fields_response(&fields);
    }
    let merged_data = policy.preserve_unwritable_fields(&payload.data, Some(&existing.data));
    let if_match_revision = headers
        .get(header::IF_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(|raw| raw.trim().trim_matches('"'))
        .and_then(|raw| raw.parse::<i64>().ok());
    let expected_revision = payload.expected_revision.or(if_match_revision);
    let record = match state
        .service
        .update_draft_checked(&id, merged_data, expected_revision)
        .await
    {
        Ok(record) => record,
        Err(error) => return map_app_error(error),
    };
    state
        .service
        .record_audit(
            Some(&user.id),
            &user.username,
            "update",
            &record_type,
            &record.id,
            json!({ "revision": record.revision }),
        )
        .await;
    if payload.publish {
        if let Err(error) = state.service.publish_snapshot(&record).await {
            return map_app_error(error);
        }
        state
            .service
            .record_audit(
                Some(&user.id),
                &user.username,
                "publish",
                &record_type,
                &record.id,
                json!({ "revision": record.revision }),
            )
            .await;
    }
    match state.service.resolve_record(record).await {
        Ok(mut resolved) => {
            resolved.record = policy.filter_read_record(resolved.record);
            (StatusCode::OK, Json(RestRecord::from(resolved))).into_response()
        }
        Err(error) => map_app_error(error),
    }
}

async fn publish_content(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Publish).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Publish,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.publish(&id).await {
        Ok(true) => {
            state
                .service
                .record_audit(
                    Some(&user.id),
                    &user.username,
                    "publish",
                    &record_type,
                    &id,
                    json!({}),
                )
                .await;
            if let Some(mirror) = &state.git_mirror {
                mirror.notify(format!("content({record_type}): publish {id}"));
            }
            (StatusCode::OK, Json(json!({ "id": id, "published": true }))).into_response()
        }
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn unpublish_content(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Publish).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Publish,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.unpublish(&id).await {
        Ok(true) => (
            StatusCode::OK,
            Json(json!({ "id": id, "published": false })),
        )
            .into_response(),
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn delete_content(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Delete).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Delete,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.delete_draft(&id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn save_translation(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id, locale)): Path<(String, String, String)>,
    Json(payload): Json<UpdatePayload>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Update).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Update,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    if payload.publish
        && !policy.allows_record(
            Action::Publish,
            Some(&user.id),
            existing.created_by.as_deref(),
        )
    {
        return problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            "Your role does not allow publishing content.",
            None,
        );
    }
    if let Err(fields) = policy.check_write_data(&payload.data, Some(&existing.data)) {
        return forbidden_fields_response(&fields);
    }
    if let Err(error) = state
        .service
        .save_translation(&id, &locale, payload.data)
        .await
    {
        return map_app_error(error);
    }
    if payload.publish {
        if let Err(error) = state.service.publish_translation(&id, &locale).await {
            return map_app_error(error);
        }
    }
    match state
        .service
        .preview_record_view_localized(&id, Some(&locale))
        .await
    {
        Ok(Some(resolved)) => (StatusCode::OK, Json(RestRecord::from(resolved))).into_response(),
        Ok(None) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Translation '{locale}' for '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn publish_translation(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id, locale)): Path<(String, String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Publish).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Publish,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.publish_translation(&id, &locale).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Translation '{locale}' for '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn unpublish_translation(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id, locale)): Path<(String, String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Publish).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Publish,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.unpublish_translation(&id, &locale).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Translation '{locale}' for '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn delete_translation(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id, locale)): Path<(String, String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Delete).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Delete,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.delete_translation(&id, &locale).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Translation '{locale}' for '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

async fn list_revisions(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Read).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(Action::Read, Some(&user.id), existing.created_by.as_deref()) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    match state.service.list_revisions(&id).await {
        Ok(revisions) => {
            let items: Vec<_> = revisions
                .into_iter()
                .map(|mut rev| {
                    rev.data = policy.filter_read_data(&rev.data);
                    rev
                })
                .collect();
            (StatusCode::OK, Json(json!({ "items": items }))).into_response()
        }
        Err(error) => map_app_error(error),
    }
}

async fn restore_revision(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id, revision)): Path<(String, String, i64)>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Update).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(
        Action::Update,
        Some(&user.id),
        existing.created_by.as_deref(),
    ) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    let restored = match state.service.restore_revision(&id, revision).await {
        Ok(record) => record,
        Err(error) => return map_app_error(error),
    };
    state
        .service
        .record_audit(
            Some(&user.id),
            &user.username,
            "restore",
            &record_type,
            &id,
            json!({ "restored_from": revision, "revision": restored.revision }),
        )
        .await;
    match state.service.resolve_record(restored).await {
        Ok(resolved) => (StatusCode::OK, Json(RestRecord::from(resolved))).into_response(),
        Err(error) => map_app_error(error),
    }
}

#[derive(Default, Deserialize)]
struct PreviewTokenPayload {
    locale: Option<String>,
}

async fn create_preview_token(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Path((record_type, id)): Path<(String, String)>,
    payload: Option<Json<PreviewTokenPayload>>,
) -> Response {
    let (user, policy) =
        match authenticate_type_policy(&state, &headers, &record_type, Action::Read).await {
            Ok(pair) => pair,
            Err(denied) => return *denied,
        };
    let existing = match state.service.preview(&id).await {
        Ok(Some(existing)) if existing.record_type == record_type => existing,
        Ok(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found in '{record_type}'."),
                None,
            )
        }
        Err(error) => return map_app_error(error),
    };
    if !policy.allows_record(Action::Read, Some(&user.id), existing.created_by.as_deref()) {
        return forbidden_ownership_response(&user.role, &record_type);
    }
    let locale = payload
        .and_then(|Json(body)| body.locale)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let (token, expires_at) =
        state
            .preview
            .sign_now(&existing.id, &existing.record_type, locale.as_deref());
    let type_override = state
        .content_registry
        .get_type(&existing.record_type)
        .and_then(|def| def.preview_url.as_deref());
    let slug = existing.data.get("slug").and_then(Value::as_str);
    let consumer_url = state.preview.render_consumer_url(
        type_override,
        &token,
        &existing.record_type,
        &existing.id,
        slug,
        locale.as_deref(),
    );
    let mut response = (
        StatusCode::OK,
        Json(json!({
            "token": token,
            "expires_at": expires_at,
            "preview_api_url": format!("/api/v1/preview/{token}"),
            "consumer_url": consumer_url,
        })),
    )
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

async fn get_signed_preview(
    Extension(state): Extension<AppState>,
    Path(token): Path<String>,
) -> Response {
    let Some(claims) = state.preview.verify_now(&token) else {
        return problem(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            "Preview token is invalid or has expired.",
            None,
        );
    };
    match state
        .service
        .preview_record_view_localized(&claims.sub, claims.loc.as_deref())
        .await
    {
        Ok(Some(resolved)) if resolved.record.record_type == claims.typ => {
            let mut response = (StatusCode::OK, Json(RestRecord::from(resolved))).into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            response
        }
        Ok(_) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{}' was not found.", claims.sub),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

#[derive(Default, Deserialize)]
struct AuditQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn list_audit_events(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Query(query): Query<AuditQuery>,
) -> Response {
    let user = match authenticate_bearer(&state, &headers).await {
        Ok(user) => user,
        Err(denied) => return *denied,
    };
    if !user.role.can_manage_users() {
        return problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            "Administrator role is required to view audit events.",
            None,
        );
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0);
    match state.service.list_audit_events(limit, offset).await {
        Ok(events) => {
            let count = events.len();
            (
                StatusCode::OK,
                Json(json!({
                    "items": events,
                    "meta": { "limit": limit, "offset": offset, "count": count }
                })),
            )
                .into_response()
        }
        Err(error) => map_app_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::auth_router;
    use crate::graphql::{MutationRoot, QueryRoot};
    use async_graphql::{EmptySubscription, Schema};
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use schema::Registry;
    use std::{path::PathBuf, sync::Arc};
    use storage::{sqlite::SqliteRepository, Repository, Role, User};
    use tower::ServiceExt;

    async fn setup() -> (Router, Arc<dyn Repository>, String, String, String) {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true, max_length: 80}
      slug: {type: slug, uses: title}
      topic: {type: relation, to: topics}
      priority: {type: integer}
taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    fields:
      name: {type: text, required: true}
singletons:
  site_settings:
    name: Site settings
    singular_name: Site settings
    fields:
      site_name: {type: text, required: true}
"#,
            )
            .unwrap(),
        );
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            Arc::clone(&repo),
        ));
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            service,
            Arc::clone(&registry),
            gql,
            Some("legacy-graphql-secret".to_string()),
            None,
            PathBuf::new(),
            false,
        );
        let app = auth_router(state, false);

        let mut tokens = Vec::new();
        for (id, name, role) in [
            ("u-admin", "admin", Role::Admin),
            ("u-editor", "editor", Role::Editor),
            ("u-viewer", "viewer", Role::Viewer),
        ] {
            repo.create_user(&User {
                id: id.into(),
                username: name.into(),
                password_hash: "hash".into(),
                role,
                active: true,
                created_at: "0".into(),
                updated_at: "0".into(),
            })
            .await
            .unwrap();
            let (_, raw) = auth::create_user_api_token(repo.as_ref(), id, name)
                .await
                .unwrap();
            tokens.push(raw);
        }
        (
            app,
            repo,
            tokens[0].clone(),
            tokens[1].clone(),
            tokens[2].clone(),
        )
    }

    async fn send_json(app: &Router, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
        let res = app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, headers, body)
    }

    #[tokio::test]
    async fn rest_enforces_visibility_roles_validation_and_queries() {
        let (app, _, admin_tok, editor_tok, viewer_tok) = setup().await;

        // 1. Legacy GRAPHQL_ADMIN_TOKEN is NOT accepted on /api/v1 (ADR 0066).
        let (status, headers, body) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/topics")
                .header(header::AUTHORIZATION, "Bearer legacy-graphql-secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{"name":"Nope"}}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(headers[header::CONTENT_TYPE], "application/problem+json");
        assert_eq!(body["status"], 401);

        // 2. Viewer cannot create content (403 Forbidden).
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/topics")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{"name":"Nope"}}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // 3. Editor creates a published topic and a draft article.
        let (status, _, topic) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/topics")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{"name":"Rust"},"publish":true}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let topic_id = topic["id"].as_str().unwrap().to_string();

        let (status, _, draft) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"data": {"title": "Draft only", "topic": topic_id, "priority": 2}})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let article_id = draft["id"].as_str().unwrap().to_string();

        // 4. Draft is hidden from public reads, visible with ?draft=true for Viewer.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{article_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, headers, draft_read) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{article_id}?draft=true"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(draft_read["data"]["title"], "Draft only");

        // 5. Validation error returns 422 application/problem+json with structured errors.
        let (status, headers, invalid) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{}}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(headers[header::CONTENT_TYPE], "application/problem+json");
        assert!(invalid["errors"].as_array().is_some_and(|e| !e.is_empty()));

        // 6. Publish article, then query via list + inverse references_id + sort.
        let (status, _, pub_res) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{article_id}/publish"))
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pub_res["published"], true);

        let (status, _, list) = send_json(
            &app,
            Request::builder()
                .uri(format!(
                    "/api/v1/content/articles?references_id={topic_id}&sort=-priority&limit=5"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["meta"]["count"], 1);
        assert_eq!(list["items"][0]["id"], article_id);

        // 7. Editor cannot delete (403); Admin gets 409 Conflict when deleting referenced topic.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/content/topics/{topic_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, conflict) = send_json(
            &app,
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/content/topics/{topic_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(conflict["status"], 409);

        // 8. Admin deletes article (204), then deletes unreferenced topic (204).
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/content/articles/{article_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/content/topics/{topic_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        // 9. Singleton public endpoint returns 404 until published, then 200.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/singletons/site_settings")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/site_settings")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"site_name":"Seder"},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, _, singleton) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/singletons/site_settings")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(singleton["data"]["site_name"], "Seder");
    }

    #[tokio::test]
    async fn slug_uniqueness_visibility_changes_and_id_compatibility() {
        let (app, _, _, editor_tok, _) = setup().await;

        // 1. Draft slug is hidden from public lookup, yet blocks a duplicate draft.
        let (status, _, first) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Hello World","slug":"hello-world"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let first_id = first["id"].as_str().unwrap().to_string();

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/hello-world")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _, conflict) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Another","slug":"hello-world"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(conflict["errors"][0]["path"], "slug");

        // 2. Same slug in a different locale is allowed.
        let (status, _, pl_doc) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Witaj","slug":"hello-world"},"locale":"pl","publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let pl_id = pl_doc["id"].as_str().unwrap().to_string();

        // 3. Publish first record -> resolves by slug (unlocalised) AND by ID.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{first_id}/publish"))
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, by_slug) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/hello-world")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(by_slug["id"], first_id);

        let (status, _, pl_by_slug) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/hello-world?locale=pl")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pl_by_slug["id"], pl_id);

        // GraphQL getDocumentBySlug and getDocument(id) both resolve the same record.
        let (status, _, gql_res) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/graphql")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"query":"query {{ bySlug: getDocumentBySlug(type: \"articles\", slug: \"hello-world\") {{ id }} byId: getDocument(id: \"{first_id}\") {{ id }} }}"}}"#
                )))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(gql_res["data"]["bySlug"]["id"], first_id);
        assert_eq!(gql_res["data"]["byId"]["id"], first_id);

        // 4. Changing draft slug keeps published slug live until republished;
        // another record cannot hijack the still-live published slug.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/articles/{first_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Hello World","slug":"renamed-slug"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, hijack) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Hijack","slug":"hello-world"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(hijack["errors"][0]["path"], "slug");

        // Publish renamed slug -> new slug resolves, old slug returns 404, ID still works.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{first_id}/publish"))
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/hello-world")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _, renamed) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/renamed-slug")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(renamed["id"], first_id);

        let (status, _, by_id) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{first_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(by_id["data"]["slug"], "renamed-slug");

        // 5. Type without a slug field returns 400 Bad Request on by-slug lookup.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/topics/by-slug/rust")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn localisation_rest_and_graphql_policies_work_end_to_end() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pt, pt-BR, pl]
  fallbacks:
    pt-BR: [pt, en]
    pl: [en]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: chain
      public_fallback: chain
    fields:
      title: {type: text, required: true, localized: true}
      subtitle: {type: text, localized: true}
      slug: {type: slug, uses: title, localized: true}
      views: {type: integer, default: 0}
  pages:
    name: Pages
    singular_name: Page
    localisation:
      mode: document
      fallback: chain
      public_fallback: none
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      summary: {type: text}
singletons:
  site:
    name: Site
    singular_name: Site
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      brand: {type: text, required: true}
      tagline: {type: text, localized: true}
"#,
            )
            .unwrap(),
        );
        schema::validate::validate_registry(&registry).unwrap();
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            registry.clone(),
            repo.clone(),
        ));
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(registry.clone())
            .data(service.clone())
            .finish();
        let state = AppState::new(
            service.clone(),
            registry,
            graphql_schema,
            None,
            None,
            PathBuf::from("schema.yaml"),
            false,
        );

        let now = "1700000000";
        let editor = User {
            id: "u-loc-editor".to_string(),
            username: "loc-editor".to_string(),
            password_hash: auth::hash_password("editor-pass-123".to_string())
                .await
                .unwrap(),
            role: Role::Editor,
            active: true,
            created_at: now.to_string(),
            updated_at: now.to_string(),
        };
        repo.create_user(&editor).await.unwrap();
        let token = "seder_loc_editor_token".to_string();
        repo.create_api_token(&storage::ApiToken {
            id: "tok-loc-editor".to_string(),
            user_id: editor.id.clone(),
            name: "editor".to_string(),
            token_hash: auth::hash_token(&token),
            created_at: now.to_string(),
            revoked_at: None,
        })
        .await
        .unwrap();

        let app = auth_router(state.clone(), false);

        // 1. Create and publish English article.
        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Hello","subtitle":"EN sub","views":7},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let article_id = created["id"].as_str().unwrap().to_string();

        // 2. Save & publish Portuguese overlay via REST.
        let (status, _, saved_pt) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!(
                    "/api/v1/content/articles/{article_id}/translations/pt"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Olá","slug":"ola"},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(saved_pt["data"]["title"], "Olá");
        assert_eq!(saved_pt["data"]["subtitle"], "EN sub");
        assert_eq!(saved_pt["field_locales"]["title"], "pt");
        assert_eq!(saved_pt["field_locales"]["subtitle"], "en");

        // 3. Public REST read for `pt-BR` falls back through chain `pt-BR -> pt -> en`.
        let (status, _, pt_br) = send_json(
            &app,
            Request::builder()
                .uri(format!(
                    "/api/v1/content/articles/{article_id}?locale=pt-BR"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pt_br["data"]["title"], "Olá");
        assert_eq!(pt_br["data"]["subtitle"], "EN sub");
        assert_eq!(pt_br["data"]["views"], 7);
        assert_eq!(pt_br["requested_locale"], "pt-BR");

        // 4. By-slug lookup resolves Portuguese published slug and reports alternates.
        let (status, _, by_slug) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/ola?locale=pt")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(by_slug["id"], article_id);
        assert_eq!(by_slug["resolved_locale"], "pt");
        assert_eq!(by_slug["alternates"].as_array().unwrap().len(), 2);

        // 5. Document mode (`pages`, `public_fallback: none`): unpublished `pl` returns 404 publicly,
        // 200 with `draft=true` (authenticated), and 200 publicly after publishing `pl`.
        let (status, _, created_page) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/pages")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"About","summary":"EN only"},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let page_id = created_page["id"].as_str().unwrap().to_string();

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/pages/{page_id}?locale=pl"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _, draft_pl) = send_json(
            &app,
            Request::builder()
                .uri(format!(
                    "/api/v1/content/pages/{page_id}?locale=pl&draft=true"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(draft_pl["resolved_locale"], "en");

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/pages/{page_id}/translations/pl"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{"title":"O nas"},"publish":false}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/content/pages/{page_id}/translations/pl/publish"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, _, pub_pl) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/pages/{page_id}?locale=pl"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pub_pl["resolved_locale"], "pl");
        assert_eq!(pub_pl["data"]["title"], "O nas");
        assert!(pub_pl["data"].get("summary").is_none());

        // 6. GraphQL `getDocument(id, locale)` resolves the published Polish edition.
        let gql = state
            .graphql_schema
            .execute(format!(
                r#"query {{ getDocument(id: "{page_id}", locale: "pl") {{ id resolvedLocale data alternates {{ locale slug isDefault }} }} }}"#
            ))
            .await;
        assert!(gql.errors.is_empty(), "{:?}", gql.errors);
        let gql_data = gql.data.into_json().unwrap();
        assert_eq!(gql_data["getDocument"]["resolvedLocale"], "pl");
        assert_eq!(gql_data["getDocument"]["data"]["title"], "O nas");
    }

    #[tokio::test]
    async fn editorial_maturity_revisions_concurrency_permissions_and_audit() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  press_releases:
    name: Press releases
    singular_name: Press release
    permissions:
      publish: [admin]
      delete: [admin]
    fields:
      title: {type: text, required: true}
      body: {type: text}
"#,
            )
            .unwrap(),
        );
        schema::validate::validate_registry(&registry).unwrap();
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            registry.clone(),
            repo.clone(),
        ));
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(registry.clone())
            .data(service.clone())
            .finish();
        let state = AppState::new(
            service.clone(),
            registry,
            graphql_schema,
            None,
            None,
            PathBuf::from("schema.yaml"),
            false,
        );

        let now = "1700000000";
        for (id, username, role, token_id, raw_token) in [
            (
                "u-em-admin",
                "em-admin",
                Role::Admin,
                "t-em-admin",
                "seder_em_admin",
            ),
            (
                "u-em-editor",
                "em-editor",
                Role::Editor,
                "t-em-editor",
                "seder_em_editor",
            ),
        ] {
            repo.create_user(&User {
                id: id.to_string(),
                username: username.to_string(),
                password_hash: auth::hash_password("pass-123456".to_string())
                    .await
                    .unwrap(),
                role,
                active: true,
                created_at: now.to_string(),
                updated_at: now.to_string(),
            })
            .await
            .unwrap();
            repo.create_api_token(&storage::ApiToken {
                id: token_id.to_string(),
                user_id: id.to_string(),
                name: username.to_string(),
                token_hash: auth::hash_token(raw_token),
                created_at: now.to_string(),
                revoked_at: None,
            })
            .await
            .unwrap();
        }

        let app = auth_router(state, false);

        // 1. Collection permissions: editor can create draft, but CANNOT publish `press_releases`.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/press_releases")
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{"title":"Draft 1"},"publish":true}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/press_releases")
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Version 1","body":"First"},"publish":false}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = created["id"].as_str().unwrap().to_string();

        // 2. Read draft returns ETag "1".
        let (status, headers, _) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/press_releases/{id}?draft=true"))
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get(header::ETAG).unwrap(), "\"1\"");

        // 3. Optimistic concurrency: stale If-Match "99" fails with 409 Conflict; matching "1" succeeds -> rev 2.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/press_releases/{id}"))
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::IF_MATCH, "\"99\"")
                .body(Body::from(r#"{"data":{"title":"Stale","body":"Oops"}}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, _, updated) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/press_releases/{id}"))
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::IF_MATCH, "\"1\"")
                .body(Body::from(
                    r#"{"data":{"title":"Version 2","body":"Second"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(updated["data"]["title"], "Version 2");

        // 4. Revision history lists revisions 2 and 1; restoring revision 1 creates revision 3 (non-destructive).
        let (status, _, revs) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/press_releases/{id}/revisions"))
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rev_items = revs["items"].as_array().unwrap();
        assert_eq!(rev_items.len(), 2);
        assert_eq!(rev_items[0]["revision"], 2);
        assert_eq!(rev_items[1]["revision"], 1);

        let (status, _, restored) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/content/press_releases/{id}/revisions/1/restore"
                ))
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(restored["data"]["title"], "Version 1");

        let (status, _, revs_after) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/press_releases/{id}/revisions"))
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(revs_after["items"].as_array().unwrap().len(), 3);

        // 5. Admin can publish `press_releases` and read the audit log; editor gets 403 on `/api/v1/audit`.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/press_releases/{id}/publish"))
                .header(header::AUTHORIZATION, "Bearer seder_em_admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/audit")
                .header(header::AUTHORIZATION, "Bearer seder_em_editor")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, audit) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/audit")
                .header(header::AUTHORIZATION, "Bearer seder_em_admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let actions: Vec<&str> = audit["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["action"].as_str().unwrap())
            .collect();
        assert!(actions.contains(&"create"), "{actions:?}");
        assert!(actions.contains(&"update"), "{actions:?}");
        assert!(actions.contains(&"restore"), "{actions:?}");
        assert!(actions.contains(&"publish"), "{actions:?}");
    }

    #[tokio::test]
    async fn integration_json_field_and_constants_contract() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pl]
collections:
  products:
    name: Products
    singular_name: Product
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    constants:
      layout: product-detail
      schema_version: 2
    fields:
      title: {type: text, required: true, localized: true}
      sync_meta:
        type: json
        shape: object
        write: api
        max_bytes: 256
        max_depth: 3
        localized: true
"#,
            )
            .unwrap(),
        );
        schema::validate::validate_registry(&registry).unwrap();
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            registry.clone(),
            repo.clone(),
        ));
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(registry.clone())
            .data(service.clone())
            .finish();
        let state = AppState::new(
            service.clone(),
            registry,
            graphql_schema,
            None,
            None,
            PathBuf::from("schema.yaml"),
            false,
        );

        let now = "1700000000";
        repo.create_user(&User {
            id: "u-json-ed".to_string(),
            username: "json-ed".to_string(),
            password_hash: auth::hash_password("pass-123456".to_string())
                .await
                .unwrap(),
            role: Role::Editor,
            active: true,
            created_at: now.to_string(),
            updated_at: now.to_string(),
        })
        .await
        .unwrap();
        repo.create_api_token(&storage::ApiToken {
            id: "t-json-ed".to_string(),
            user_id: "u-json-ed".to_string(),
            name: "editor".to_string(),
            token_hash: auth::hash_token("seder_json_ed"),
            created_at: now.to_string(),
            revoked_at: None,
        })
        .await
        .unwrap();

        let app = auth_router(state.clone(), false);

        // 1. Reject wrong JSON shape (array instead of object) and excessive depth (> 3).
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/products")
                .header(header::AUTHORIZATION, "Bearer seder_json_ed")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Widget","sync_meta":[1,2,3]}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/products")
                .header(header::AUTHORIZATION, "Bearer seder_json_ed")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Widget","sync_meta":{"a":{"b":{"c":{"d":1}}}}}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        // 2. Valid API write succeeds and exposes `constants` in REST, GraphQL, and templates.
        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/products")
                .header(header::AUTHORIZATION, "Bearer seder_json_ed")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Widget","sync_meta":{"sku":"W-1","tier":1}},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["constants"]["layout"], "product-detail");
        assert_eq!(created["constants"]["schema_version"], 2);
        let id = created["id"].as_str().unwrap().to_string();

        // 3. `sync_meta` participates in field-level localisation.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/products/{id}/translations/pl"))
                .header(header::AUTHORIZATION, "Bearer seder_json_ed")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Widżet","sync_meta":{"sku":"W-1-PL"}},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // 4. GraphQL exposes `constants` and localised `sync_meta`.
        let gql = state
            .graphql_schema
            .execute(format!(
                r#"query {{ getDocument(id: "{id}", locale: "pl") {{ data constants }} }}"#
            ))
            .await;
        assert!(gql.errors.is_empty(), "{:?}", gql.errors);
        let gql_json = gql.data.into_json().unwrap();
        assert_eq!(
            gql_json["getDocument"]["data"]["sync_meta"]["sku"],
            "W-1-PL"
        );
        assert_eq!(
            gql_json["getDocument"]["constants"]["layout"],
            "product-detail"
        );

        // 5. MiniJinja templates receive `constants`.
        let pub_rec = service
            .public_record_view_localized(&id, Some("en"))
            .await
            .unwrap()
            .unwrap();
        let rendered = service
            .render_composition(
                "{{ constants.layout }}:{{ constants.schema_version }}:{{ record.data.sync_meta.sku }}",
                &pub_rec.record,
                application::RenderMode::Published,
            )
            .await
            .unwrap();
        assert_eq!(rendered, "product-detail:2:W-1");
    }

    #[tokio::test]
    async fn location_field_rest_graphql_and_template_contract() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  venues:
    name: Venues
    singular_name: Venue
    fields:
      name: {type: text, required: true}
      location: {type: location, required: true}
"#,
            )
            .unwrap(),
        );
        schema::validate::validate_registry(&registry).unwrap();
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            registry.clone(),
            repo.clone(),
        ));
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(registry.clone())
            .data(service.clone())
            .finish();
        let state = AppState::new(
            service.clone(),
            registry,
            graphql_schema,
            None,
            None,
            PathBuf::from("schema.yaml"),
            false,
        );
        let now = "1700000000";
        repo.create_user(&User {
            id: "u-loc-1".to_string(),
            username: "loc-ed".to_string(),
            password_hash: auth::hash_password("pass-123456".to_string())
                .await
                .unwrap(),
            role: Role::Editor,
            active: true,
            created_at: now.to_string(),
            updated_at: now.to_string(),
        })
        .await
        .unwrap();
        repo.create_api_token(&storage::ApiToken {
            id: "t-loc-1".to_string(),
            user_id: "u-loc-1".to_string(),
            name: "editor".to_string(),
            token_hash: auth::hash_token("seder_loc_1"),
            created_at: now.to_string(),
            revoked_at: None,
        })
        .await
        .unwrap();

        let app = auth_router(state, false);

        // Out-of-bounds latitude fails with 422.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/venues")
                .header(header::AUTHORIZATION, "Bearer seder_loc_1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"name":"Bad","location":{"lat":120.0,"lng":18.6}}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        // Valid location saves, publishes, and renders via the `location` template filter.
        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/venues")
                .header(header::AUTHORIZATION, "Bearer seder_loc_1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"name":"Town Hall","location":{"lat":54.352,"lng":18.6466,"label":"Gdańsk Town Hall","address":"Długa 46"}},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = created["id"].as_str().unwrap();

        let pub_rec = service.public_record(id).await.unwrap().unwrap();
        let html = service
            .render_composition(
                "{{ record.data.location | location }}",
                &pub_rec,
                application::RenderMode::Published,
            )
            .await
            .unwrap();
        assert!(html.contains("openstreetmap.org/?mlat=54.352000"));
        assert!(html.contains("Gdańsk Town Hall"));
        assert!(html.contains("<figcaption>Długa 46</figcaption>"));
    }

    #[tokio::test]
    async fn fulltext_search_and_autocomplete_contract() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true, searchable: true}
      slug: {type: slug, uses: title, searchable: true}
      body: {type: richtext, searchable: true}
      internal_note: {type: text, searchable: false}
"#,
            )
            .unwrap(),
        );
        let repo = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            repo.clone(),
        ));
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            Arc::clone(&service),
            Arc::clone(&registry),
            gql,
            None,
            None,
            PathBuf::new(),
            false,
        );
        let app = auth_router(state, false);

        // 1. Draft-only article: hidden from public search, visible in draft search.
        let draft = service
            .create_draft(
                "articles",
                serde_json::json!({
                    "title": "Gdańsk Shipyard Guide",
                    "body": {
                        "type": "doc",
                        "content": [
                            { "type": "paragraph", "content": [{ "type": "text", "text": "Cranes and Baltic architecture." }] }
                        ]
                    },
                    "internal_note": "secret_unindexed_keyword"
                }),
            )
            .await
            .unwrap();

        let (status, _, empty_public) = send_json(
            &app,
            Request::builder()
                .method("GET")
                .uri("/api/v1/search?q=baltic")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(empty_public["results"].as_array().unwrap().is_empty());

        let draft_hits = service
            .search(
                "baltic",
                None,
                None,
                application::SearchScope::Draft,
                false,
                10,
            )
            .await
            .unwrap();
        assert_eq!(draft_hits.len(), 1);
        assert_eq!(draft_hits[0].id, draft.id);

        // 2. Publish: searchable richtext & diacritic-insensitive prefix autocomplete work.
        service.publish(&draft.id).await.unwrap();

        let (status, _, full_res) = send_json(
            &app,
            Request::builder()
                .method("GET")
                .uri("/api/v1/search?q=architecture&type=articles")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(full_res["results"].as_array().unwrap().len(), 1);
        assert_eq!(full_res["results"][0]["id"], draft.id);

        // Diacritic-insensitive prefix autocomplete (`gdan` -> `Gdańsk Shipyard Guide`).
        let (status, _, suggest_res) = send_json(
            &app,
            Request::builder()
                .method("GET")
                .uri("/api/v1/search/suggest?q=gdan")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(suggest_res["suggestions"].as_array().unwrap().len(), 1);
        assert_eq!(
            suggest_res["suggestions"][0]["title"],
            "Gdańsk Shipyard Guide"
        );

        // 3. Non-searchable field is excluded from index.
        let (_, _, secret_res) = send_json(
            &app,
            Request::builder()
                .method("GET")
                .uri("/api/v1/search?q=secret_unindexed_keyword")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(secret_res["results"].as_array().unwrap().is_empty());

        // 4. Unpublish removes from public search index.
        service.unpublish(&draft.id).await.unwrap();
        let (_, _, after_unpub) = send_json(
            &app,
            Request::builder()
                .method("GET")
                .uri("/api/v1/search?q=architecture")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(after_unpub["results"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn forms_rest_validation_honeypot_and_storage_contract() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
forms:
  contact:
    name: Contact form
    submit_label: Send
    confirmation: Thanks!
    honeypot: website
    fields:
      name: {type: text, required: true, max_length: 80}
      email: {type: email, required: true}
      message: {type: textarea, required: true, max_length: 2000}
"#,
            )
            .unwrap(),
        );
        let repo = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            repo.clone(),
        ));
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            Arc::clone(&service),
            Arc::clone(&registry),
            gql,
            None,
            None,
            PathBuf::new(),
            false,
        );
        let app = auth_router(state, false);

        // 1. Fetch public form definition.
        let (status, _, def) = send_json(
            &app,
            Request::builder()
                .method("GET")
                .uri("/api/v1/forms/contact")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(def["name"], "Contact form");
        assert_eq!(def["honeypot"], "website");

        // 2. Invalid submission returns 422 RFC 9457 with per-field errors.
        let (status, _, invalid) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/forms/contact/submissions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "198.51.100.10")
                .body(Body::from(
                    r#"{"data":{"name":"Ada","email":"not-an-email"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(invalid["errors"].as_array().unwrap().len() >= 2);

        // 3. Honeypot submission returns 202 Accepted without storing.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/forms/contact/submissions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "198.51.100.11")
                .body(Body::from(
                    r#"{"data":{"name":"Bot","email":"bot@spam.test","message":"Buy","website":"http://spam"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            service.count_form_submissions("contact").await.unwrap(),
            (0, 0)
        );

        // 4. Valid submission persists as unread.
        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/forms/contact/submissions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "198.51.100.12")
                .body(Body::from(
                    r#"{"data":{"name":"Ada Lovelace","email":"ada@example.com","message":"Hello Seder!"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["message"], "Thanks!");
        let id = created["id"].as_str().unwrap();
        assert_eq!(
            service.count_form_submissions("contact").await.unwrap(),
            (1, 1)
        );

        service
            .set_form_submission_status(id, "read")
            .await
            .unwrap();
        assert_eq!(
            service.count_form_submissions("contact").await.unwrap(),
            (1, 0)
        );
        service.delete_form_submission(id).await.unwrap();
        assert_eq!(
            service.count_form_submissions("contact").await.unwrap(),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn custom_roles_ownership_and_field_permissions_contract() {
        let (app, repo, _admin_token, _editor_token, _viewer_token) = setup().await;

        // 1. Define a custom `copywriter` role with own-only access and field rules.
        repo.upsert_role(storage::RoleDefinition {
            slug: "copywriter".to_string(),
            name: "Copywriter".to_string(),
            description: "Drafts own articles without editing slugs or internal body.".to_string(),
            is_system: false,
            is_admin: false,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();

        let mut field_rules = std::collections::BTreeMap::new();
        field_rules.insert("slug".to_string(), storage::FieldAccess::ReadOnly);
        field_rules.insert("priority".to_string(), storage::FieldAccess::Hidden);
        repo.upsert_role_permission(storage::RolePermission {
            role_slug: "copywriter".to_string(),
            record_type: "articles".to_string(),
            create_scope: storage::AccessScope::Own,
            read_scope: storage::AccessScope::Own,
            update_scope: storage::AccessScope::Own,
            delete_scope: storage::AccessScope::None,
            publish_scope: storage::AccessScope::None,
            field_rules,
        })
        .await
        .unwrap();

        let mut tokens = Vec::new();
        for (id, username) in [("u-copy-a", "alice_copy"), ("u-copy-b", "bob_copy")] {
            repo.create_user(&User {
                id: id.to_string(),
                username: username.to_string(),
                password_hash: "unused".to_string(),
                role: Role::Custom("copywriter".to_string()),
                active: true,
                created_at: "1".to_string(),
                updated_at: "1".to_string(),
            })
            .await
            .unwrap();
            let (_, raw) = auth::create_user_api_token(repo.as_ref(), id, "rest")
                .await
                .unwrap();
            tokens.push(raw);
        }
        let alice_token = &tokens[0];
        let bob_token = &tokens[1];

        // 2. Alice creates an article (leaving read-only slug unset so auto-slug runs).
        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{"title":"Alice Draft"}}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "body: {created}");
        let id = created["id"].as_str().unwrap().to_string();
        assert!(created["data"].get("priority").is_none());

        // 3. Alice can read her own draft; Bob receives 403 due to `read = own`.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{id}?draft=true"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{id}?draft=true"))
                .header(header::AUTHORIZATION, format!("Bearer {bob_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // 4. Alice cannot mutate read-only `slug` (403), nor delete or publish (403).
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/articles/{id}"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Alice Draft","slug":"tampered-slug"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // 5. Alice can update `title` while keeping `slug` unchanged.
        let (status, _, updated) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/articles/{id}"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":{"title":"Alice Revised"}}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {updated}");
        assert_eq!(updated["data"]["title"], "Alice Revised");

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/content/articles/{id}"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn locale_aware_fulltext_search_and_autocomplete_contract() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: {type: text, required: true, localized: true, searchable: true}
      slug: {type: slug, uses: title, localized: true}
      summary: {type: textarea, localized: true, searchable: true}
"#,
            )
            .unwrap(),
        );
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            Arc::clone(&repo),
        ));
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            Arc::clone(&service),
            Arc::clone(&registry),
            gql,
            None,
            None,
            PathBuf::new(),
            false,
        );
        let app = auth_router(state, false);

        // 1. Create and publish an English base article.
        let rec = service
            .create_draft(
                "articles",
                json!({
                    "title": "Baltic Lighthouse",
                    "summary": "A coastal guide to northern harbours."
                }),
            )
            .await
            .unwrap();
        assert!(service.publish(&rec.id).await.unwrap());

        // 2. Save and publish a Polish translation.
        service
            .save_translation(
                &rec.id,
                "pl",
                json!({
                    "title": "Latarnia Morska w Gdańsku",
                    "summary": "Przewodnik po portach Bałtyku."
                }),
            )
            .await
            .unwrap();
        assert!(service.publish_translation(&rec.id, "pl").await.unwrap());

        // 3. Polish search matches Polish translation with Polish title and locale.
        let (status, _, pl_res) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/search?q=latarnia&locale=pl")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {pl_res}");
        let items = pl_res["results"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["locale"], "pl");
        assert_eq!(items[0]["title"], "Latarnia Morska w Gdańsku");

        // 4. English search does NOT return Polish-only terms.
        let (status, _, en_miss) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/search?q=latarnia&locale=en")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(en_miss["results"].as_array().unwrap().len(), 0);

        // 5. Diacritic-insensitive prefix autocomplete works for Polish (`gdans` -> `Gdańsku`).
        let (status, _, suggest) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/search/suggest?q=gdans&locale=pl")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {suggest}");
        let suggestions = suggest["suggestions"].as_array().unwrap();
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0]["title"], "Latarnia Morska w Gdańsku");

        // 6. Unpublishing Polish removes it from published Polish search without affecting English.
        assert!(service.unpublish_translation(&rec.id, "pl").await.unwrap());
        let (_, _, after_unpub) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/search?q=latarnia&locale=pl")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(after_unpub["results"].as_array().unwrap().len(), 0);

        let (_, _, en_still_ok) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/search?q=lighthouse&locale=en")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(en_still_ok["results"].as_array().unwrap().len(), 1);
        assert_eq!(en_still_ok["results"][0]["title"], "Baltic Lighthouse");
    }

    #[tokio::test]
    async fn signed_consumer_preview_token_and_redemption_contract() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
"#,
            )
            .unwrap(),
        );
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            Arc::clone(&repo),
        ));
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            service,
            Arc::clone(&registry),
            gql,
            None,
            None,
            PathBuf::new(),
            false,
        )
        .with_preview(crate::preview_token::PreviewConfig::from_env().with_template(Some(
            "https://preview.example.com/api/draft?token={token}&type={type}&id={id}&slug={slug}"
                .into(),
        )));
        let app = auth_router(state, false);

        repo.create_user(&User {
            id: "u-editor".into(),
            username: "editor".into(),
            password_hash: "hash".into(),
            role: Role::Editor,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        })
        .await
        .unwrap();
        let (_, editor_tok) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor")
            .await
            .unwrap();

        // Create an unpublished draft article.
        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Upcoming Release","slug":"upcoming-release"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "body: {created}");
        let id = created["id"].as_str().unwrap();

        // 1. Unauthenticated minting is rejected (401).
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{id}/preview-token"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // 2. Public GET on the unpublished draft is still 404.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // 3. Editor mints a signed preview token and receives expanded consumer_url.
        let (status, headers, minted) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{id}/preview-token"))
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {minted}");
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
        let token = minted["token"].as_str().unwrap();
        assert!(minted["expires_at"].as_i64().unwrap() > 0);
        assert_eq!(
            minted["preview_api_url"].as_str().unwrap(),
            format!("/api/v1/preview/{token}")
        );
        let consumer_url = minted["consumer_url"].as_str().unwrap();
        assert!(consumer_url.starts_with("https://preview.example.com/api/draft?token="));
        assert!(consumer_url.contains("type=articles"));
        assert!(consumer_url.contains(&format!("id={id}")));
        assert!(consumer_url.contains("slug=upcoming-release"));

        // 4. Unauthenticated consumer redeems the signed token and receives the draft.
        let (status, headers, preview) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/preview/{token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {preview}");
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(preview["id"], id);
        assert_eq!(preview["data"]["title"], "Upcoming Release");

        // 5. Tampered token is rejected with 401.
        let tampered = format!("{token}x");
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/preview/{tampered}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn public_rest_supports_conditional_304_and_cache_control_constants() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    constants:
      cache_seconds: 120
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            registry.clone(),
            repo.clone(),
        ));
        let graphql = crate::build_schema(registry.clone(), service.clone());
        let state = crate::admin::AppState::new(
            service,
            registry,
            graphql,
            None,
            None,
            std::path::PathBuf::from("themes/default/templates/record.html"),
            false,
        );
        let runtime = Arc::new(crate::admin::settings::Runtime::new(state.clone(), None));
        let app = crate::admin::router(state, runtime, false);
        repo.create_user(&User {
            id: "u-editor".into(),
            username: "editor".into(),
            password_hash: "hash".into(),
            role: Role::Editor,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        })
        .await
        .unwrap();
        let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor")
            .await
            .unwrap();

        let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Cacheable Post","slug":"cacheable-post"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = created["id"].as_str().unwrap();

        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{id}/publish"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // 1. Public GET emits ETag, Vary: Accept, and per-type constants.cache_seconds.
        let (status, headers, _) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/cacheable-post")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers[header::CACHE_CONTROL],
            "public, max-age=120, stale-while-revalidate=600"
        );
        assert_eq!(headers[header::VARY], "Accept");
        let etag = headers[header::ETAG].to_str().unwrap().to_string();

        // 2. Conditional GET with matching ETag (and weak W/ ETag) returns 304 Not Modified.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/content/articles/by-slug/cacheable-post")
                    .header(header::IF_NONE_MATCH, format!("W/{etag}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(resp.headers()[header::ETAG], etag.as_str());
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(body.is_empty());

        // 3. Updating and re-publishing advances ETag so old If-None-Match gets 200 OK.
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/content/articles/{id}"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"title":"Cacheable Post v2","slug":"cacheable-post"}}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{id}/publish"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, headers2, body2) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/cacheable-post")
                .header(header::IF_NONE_MATCH, etag.as_str())
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body2["data"]["title"], "Cacheable Post v2");
        assert_ne!(headers2[header::ETAG].to_str().unwrap(), etag);
    }

    #[tokio::test]
    async fn public_rest_openapi_and_bounded_expand_contract() {
        let yaml = r#"
collections:
  teams:
    name: Teams
    singular_name: Team
    fields:
      name: { type: text, required: true }
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
      team: { type: relation, to: teams }
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      author: { type: relation, to: authors }
"#;
        let registry: Registry = serde_yaml::from_str(yaml).unwrap();
        let repo: Arc<dyn Repository> =
            Arc::from(storage::create_repository(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            Arc::new(registry.clone()),
            repo.clone(),
        ));
        let schema = async_graphql::Schema::build(
            crate::graphql::QueryRoot,
            crate::graphql::MutationRoot,
            async_graphql::EmptySubscription,
        )
        .data(service.clone())
        .finish();
        let state = AppState::new(
            service,
            Arc::new(registry),
            schema,
            None,
            None,
            std::path::PathBuf::from("themes/default/templates/record.html"),
            false,
        );
        let runtime = Arc::new(crate::admin::settings::Runtime::new(state.clone(), None));
        let app = crate::admin::router(state, runtime, false);
        repo.create_user(&User {
            id: "u-editor".into(),
            username: "editor".into(),
            password_hash: "hash".into(),
            role: Role::Editor,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        })
        .await
        .unwrap();
        let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor")
            .await
            .unwrap();

        // 1. OpenAPI 3.1 endpoint exposes typed schemas for declared collections.
        let (status, _, spec) = send_json(
            &app,
            Request::builder()
                .uri("/api/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(spec["openapi"], "3.1.0");
        assert!(spec["components"]["schemas"]["ArticlesData"].is_object());

        // 2. Create & publish team -> author -> article chain.
        let (_, _, team) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/teams")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"name":"Editorial"},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
        let team_id = team["id"].as_str().unwrap();

        let (_, _, author) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/authors")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"data":{{"name":"Ada","team":"{team_id}"}},"publish":true}}"#
                )))
                .unwrap(),
        )
        .await;
        let author_id = author["id"].as_str().unwrap();

        let (_, _, article) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"data":{{"title":"Deep Links","author":"{author_id}"}},"publish":true}}"#
                )))
                .unwrap(),
        )
        .await;
        let article_id = article["id"].as_str().unwrap();

        // 3. Without ?expand=, _expanded is omitted (backwards-compatible).
        let (status, _, plain) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{article_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(plain.get("_expanded").is_none());

        // 4. With ?expand=author.team, depth-2 relations hydrate cleanly.
        let (status, _, expanded) = send_json(
            &app,
            Request::builder()
                .uri(format!(
                    "/api/v1/content/articles/{article_id}?expand=author.team"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(expanded["_expanded"]["author"]["data"]["name"], "Ada");
        assert_eq!(
            expanded["_expanded"]["author"]["_expanded"]["team"]["data"]["name"],
            "Editorial"
        );
    }
}
