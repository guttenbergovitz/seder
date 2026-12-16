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
mod tests;
