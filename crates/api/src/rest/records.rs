//! Content listing, reads, creation and updates.

use super::{
    authenticate_type_policy, body_etag, claim_idempotency, complete_idempotency,
    expand_rest_record, expand_rest_records_batch, expand_specs_for, forbidden_fields_response,
    forbidden_ownership_response, header, idempotency_hash, idempotency_scope,
    if_none_match_matches, json, known_collection_or_taxonomy, map_app_error,
    not_modified_response, pagination_link_header, parse_idempotency_key, problem,
    public_cache_control, public_record_response, release_idempotency, replayed_json_response,
    serialize_json_string, serialize_json_vec, with_cache_headers, Action, AppState, Comparison,
    Deserialize, Direction, ExpandBudget, Extension, HeaderMap, HeaderValue, IdempotencyGate,
    IntoResponse, Json, Operator, Path, Predicate, PublishedQuery, Query, ResolvedRecord, Response,
    Serialize, Sort, StatusCode, Value,
};
use std::fmt::Write as _;

#[derive(Serialize)]
pub(super) struct RestAlternate {
    pub(super) locale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) slug: Option<String>,
    pub(super) is_default: bool,
}

#[derive(Serialize)]
pub(super) struct RestRecord {
    pub(super) id: String,
    /// Draft revision. Send it back as `expected_revision` (or `If-Match`) to refuse a stale write.
    pub(super) revision: i64,
    /// `draft`, `published` or `changed`. Set on authenticated responses only: a public
    /// response does not reveal whether a newer draft exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) status: Option<&'static str>,
    #[serde(rename = "type")]
    pub(super) record_type: String,
    pub(super) data: Value,
    pub(super) derived_fields: Vec<String>,
    pub(super) seo_overridden_fields: Vec<&'static str>,
    pub(super) created_at: String,
    pub(super) updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) base_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) requested_locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) resolved_locale: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(super) field_locales: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) alternates: Vec<RestAlternate>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(super) constants: std::collections::BTreeMap<String, Value>,
    #[serde(
        rename = "_expanded",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub(super) expanded: std::collections::BTreeMap<String, Value>,
}

/// The response for an authenticated caller: the record with its publication status.
async fn authored_record(state: &AppState, resolved: ResolvedRecord) -> RestRecord {
    let id = resolved.record.id.clone();
    let mut rest = RestRecord::from(resolved);
    rest.status = state
        .service
        .publication(std::slice::from_ref(&id))
        .await
        .ok()
        .and_then(|map| {
            map.get(&id).map(|publication| match publication.status {
                storage::PublicationStatus::Draft => "draft",
                storage::PublicationStatus::Published => "published",
                storage::PublicationStatus::Changed => "changed",
            })
        });
    rest
}

impl From<ResolvedRecord> for RestRecord {
    fn from(view: ResolvedRecord) -> Self {
        Self {
            id: view.record.id,
            revision: view.record.revision,
            status: None,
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
#[serde(deny_unknown_fields)]
pub(super) struct ListQuery {
    #[serde(default)]
    pub(super) draft: bool,
    pub(super) limit: Option<i64>,
    pub(super) offset: Option<i64>,
    pub(super) locale: Option<String>,
    pub(super) sort: Option<String>,
    pub(super) references_id: Option<String>,
    pub(super) filter: Option<String>,
    pub(super) predicates: Option<String>,
    pub(super) expand: Option<String>,
    /// Also report how many records match, in `meta.total` (ADR 0100).
    #[serde(default)]
    pub(super) total: bool,
}

#[derive(Deserialize)]
pub(super) struct PredicateInput {
    pub(super) field: String,
    pub(super) operator: String,
    pub(super) value: Value,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadQuery {
    #[serde(default)]
    pub(super) draft: bool,
    pub(super) locale: Option<String>,
    pub(super) format: Option<String>,
    pub(super) expand: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct CreatePayload {
    pub(super) data: Value,
    pub(super) locale: Option<String>,
    pub(super) base_id: Option<String>,
    #[serde(default)]
    pub(super) publish: bool,
}

#[derive(Deserialize)]
pub(super) struct UpdatePayload {
    pub(super) data: Value,
    #[serde(default)]
    pub(super) publish: bool,
    pub(super) expected_revision: Option<i64>,
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn list_content(
    Extension(state): Extension<AppState>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: HeaderMap,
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
    let expand_specs = match expand_specs_for(&state, &record_type, query.expand.as_deref()) {
        Ok(specs) => specs,
        Err(detail) => return problem(StatusCode::BAD_REQUEST, "Invalid expand", detail, None),
    };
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
                        "gt" => Operator::Compare(Comparison::Greater),
                        "gte" => Operator::Compare(Comparison::GreaterOrEqual),
                        "lt" => Operator::Compare(Comparison::Less),
                        "lte" => Operator::Compare(Comparison::LessOrEqual),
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
    let limit = query.limit.unwrap_or(10);
    if !(1..=100).contains(&limit) {
        return problem(
            StatusCode::BAD_REQUEST,
            "Invalid limit",
            "limit must be between 1 and 100.",
            None,
        );
    }
    let offset = query.offset.unwrap_or(0);
    if offset < 0 {
        return problem(
            StatusCode::BAD_REQUEST,
            "Invalid offset",
            "offset must be 0 or more.",
            None,
        );
    }
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    if query.draft {
        if query.filter.is_some()
            || query.predicates.is_some()
            || query.references_id.is_some()
            || query.sort.is_some()
        {
            return problem(
                StatusCode::BAD_REQUEST,
                "Invalid query",
                "filter, predicates, references_id and sort are not supported with draft=true.",
                None,
            );
        }
        let (user, policy) =
            match authenticate_type_policy(&state, &headers, &record_type, Action::Read).await {
                Ok(pair) => pair,
                Err(denied) => return *denied,
            };
        let all_drafts: Vec<storage::Record> = match state
            .service
            .all_draft_records(&record_type)
            .await
        {
            Ok(rows) => rows
                .into_iter()
                .filter(|rec| {
                    policy.allows_record(Action::Read, Some(&user.id), rec.created_by.as_deref())
                })
                .collect(),
            Err(error) => return map_app_error(error),
        };
        let ordered_ids: Vec<String> = all_drafts.into_iter().map(|rec| rec.id).collect();
        let mut resolved_map = match state
            .service
            .preview_record_views_localized_batch(&ordered_ids, query.locale.as_deref())
            .await
        {
            Ok(map) => map,
            Err(error) => return map_app_error(error),
        };
        let mut resolved_drafts = Vec::with_capacity(resolved_map.len());
        for id in ordered_ids {
            if let Some(mut resolved) = resolved_map.remove(&id) {
                resolved.record = policy.filter_read_record(resolved.record);
                resolved_drafts.push(resolved);
            }
        }
        let total = query.total.then_some(resolved_drafts.len());
        let sliced: Vec<_> = resolved_drafts
            .into_iter()
            .skip(offset)
            .take(limit + 1)
            .collect();
        let has_next = sliced.len() > limit;
        let page_slice: Vec<_> = sliced.into_iter().take(limit).collect();
        let page_ids: Vec<String> = page_slice.iter().map(|r| r.record.id.clone()).collect();
        let pub_states = state
            .service
            .publication(&page_ids)
            .await
            .unwrap_or_default();
        let mut items = Vec::with_capacity(page_slice.len());
        for resolved in page_slice {
            let id = resolved.record.id.clone();
            let mut rest = RestRecord::from(resolved);
            rest.status = pub_states
                .get(&id)
                .map(|publication| match publication.status {
                    storage::PublicationStatus::Draft => "draft",
                    storage::PublicationStatus::Published => "published",
                    storage::PublicationStatus::Changed => "changed",
                });
            items.push(rest);
        }
        let budget = ExpandBudget::default();
        if !expand_specs.is_empty() {
            expand_rest_records_batch(
                &state,
                &mut items,
                query.locale.as_deref(),
                &expand_specs,
                &budget,
            )
            .await;
        }
        let body = match serialize_json_vec(&list_body(&items, limit, offset, has_next, total)) {
            Ok(body) => body,
            Err(response) => return *response,
        };
        let etag = body_etag(&body);
        if if_none_match_matches(&headers, &etag) {
            return private_not_modified(&etag);
        }
        let mut response = (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            )],
            body,
        )
            .into_response();
        if let Some(link) = pagination_link_header(uri.path(), uri.query(), limit, offset, has_next)
        {
            response.headers_mut().insert(header::LINK, link);
        }
        budget.mark(&mut response);
        return with_private_draft_headers(response, &etag);
    }
    let total = if query.total {
        let matching = PublishedQuery {
            legacy_filter: filter_value.as_ref(),
            predicates: &predicates,
            locale: query.locale.as_deref(),
            references_id: query.references_id.as_deref(),
            sort: None,
            limit,
            offset,
        };
        match state.service.count_published(&record_type, matching).await {
            Ok(total) => Some(total),
            Err(error) => return map_app_error(error),
        }
    } else {
        None
    };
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
                // One extra row tells whether another page exists (`meta.has_next`).
                limit: limit + 1,
                offset,
            },
        )
        .await
        .map(|list| {
            list.into_iter()
                .map(|r| state.service.public_resolved_view(r))
                .collect::<Vec<_>>()
        }) {
        Ok(mut records) => {
            let has_next = records.len() > limit;
            records.truncate(limit);
            let mut items: Vec<RestRecord> = records.into_iter().map(RestRecord::from).collect();
            let budget = ExpandBudget::default();
            if !expand_specs.is_empty() {
                expand_rest_records_batch(
                    &state,
                    &mut items,
                    query.locale.as_deref(),
                    &expand_specs,
                    &budget,
                )
                .await;
            }
            let cache_control = public_cache_control(&state, Some(&record_type));
            let body = match serialize_json_vec(&list_body(&items, limit, offset, has_next, total))
            {
                Ok(body) => body,
                Err(response) => return *response,
            };
            let etag = body_etag(&body);
            if if_none_match_matches(&headers, &etag) {
                return not_modified_response(cache_control, &etag);
            }
            let mut response = (
                StatusCode::OK,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                )],
                body,
            )
                .into_response();
            if let Some(link) =
                pagination_link_header(uri.path(), uri.query(), limit, offset, has_next)
            {
                response.headers_mut().insert(header::LINK, link);
            }
            budget.mark(&mut response);
            with_cache_headers(response, cache_control, &etag)
        }
        Err(error) => map_app_error(error),
    }
}

/// The body of a content list. `total` appears only when the request asked for it.
pub(super) fn list_body(
    items: &[impl Serialize],
    limit: usize,
    offset: usize,
    has_next: bool,
    total: Option<usize>,
) -> Value {
    let mut body = json!({
        "items": items,
        "meta": {
            "limit": limit,
            "offset": offset,
            "count": items.len(),
            "has_next": has_next
        }
    });
    if let Some(total) = total {
        body["meta"]["total"] = total.into();
    }
    body
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SlugQuery {
    pub(super) locale: Option<String>,
    pub(super) format: Option<String>,
    pub(super) expand: Option<String>,
}

pub(super) async fn get_content_by_slug(
    Extension(state): Extension<AppState>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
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
        .map(|found| found.map(|r| state.service.public_resolved_view(r)))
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
        Ok(None) => {
            match former_slug_location(&state, &uri, &record_type, &slug, query.locale.as_deref())
                .await
            {
                Ok(Some(location)) => (
                    StatusCode::TEMPORARY_REDIRECT,
                    [
                        (header::LOCATION, location),
                        (
                            header::CACHE_CONTROL,
                            public_cache_control(&state, Some(&record_type)),
                        ),
                    ],
                )
                    .into_response(),
                Ok(None) => problem(
                    StatusCode::NOT_FOUND,
                    "Not found",
                    format!(
                        "Published record with slug '{slug}' was not found in '{record_type}'."
                    ),
                    None,
                ),
                Err(error) => map_app_error(error),
            }
        }
        Err(error) => map_app_error(error),
    }
}

/// The requested address with the present slug of the record that `slug` used to lead to
/// (ADR 0105). The query parameters stay as they were sent.
async fn former_slug_location(
    state: &AppState,
    uri: &axum::http::Uri,
    record_type: &str,
    slug: &str,
    locale: Option<&str>,
) -> Result<Option<HeaderValue>, application::ApplicationError> {
    let found = state
        .service
        .public_record_by_former_slug(record_type, slug, locale)
        .await?;
    let Some(record) = found.map(|resolved| resolved.record) else {
        return Ok(None);
    };
    let current = state
        .content_registry
        .get_type(record_type)
        .and_then(application::localisation::primary_slug_field)
        .and_then(|field| record.data.get(field))
        .and_then(Value::as_str);
    let (Some(current), Some((parent, _))) = (current, uri.path().rsplit_once('/')) else {
        return Ok(None);
    };
    let query = uri.query().map_or_default(|query| format!("?{query}"));
    // A valid slug is plain ASCII. A value that is not cannot be an address, so it is a 404.
    Ok(HeaderValue::from_str(&format!("{parent}/{current}{query}")).ok())
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn get_content(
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
                let is_markdown = crate::llms::wants_markdown(&headers, query.format.as_deref());
                if is_markdown
                    && query
                        .expand
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                {
                    return problem(
                        StatusCode::BAD_REQUEST,
                        "Invalid expand",
                        "expand is not supported with Markdown responses.",
                        None,
                    );
                }
                let expand_specs = if is_markdown {
                    Vec::new()
                } else {
                    match expand_specs_for(&state, &record_type, query.expand.as_deref()) {
                        Ok(specs) => specs,
                        Err(detail) => {
                            return problem(StatusCode::BAD_REQUEST, "Invalid expand", detail, None)
                        }
                    }
                };
                if is_markdown {
                    let response =
                        crate::llms::markdown_record_response(&state, &resolved, false).await;
                    let (parts, body) = response.into_parts();
                    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
                        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    };
                    let etag = draft_etag(resolved.record.revision, &bytes);
                    if if_none_match_matches(&headers, &etag) {
                        return private_not_modified(&etag);
                    }
                    return with_private_draft_headers(
                        Response::from_parts(parts, axum::body::Body::from(bytes)),
                        &etag,
                    );
                }
                let mut rest_record = authored_record(&state, resolved).await;
                let budget = ExpandBudget::default();
                if !expand_specs.is_empty() {
                    expand_rest_record(
                        &state,
                        &mut rest_record,
                        query.locale.as_deref(),
                        &expand_specs,
                        &budget,
                    )
                    .await;
                }
                let body = match serialize_json_vec(&rest_record) {
                    Ok(body) => body,
                    Err(response) => return *response,
                };
                let etag = draft_etag(rest_record.revision, &body);
                if if_none_match_matches(&headers, &etag) {
                    return private_not_modified(&etag);
                }
                let mut response = (
                    StatusCode::OK,
                    [(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/json"),
                    )],
                    body,
                )
                    .into_response();
                budget.mark(&mut response);
                with_private_draft_headers(response, &etag)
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
        .map(|found| found.map(|r| state.service.public_resolved_view(r)))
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

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn get_singleton(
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
        let draft = match state.service.draft_records(&record_type, 1, 0).await {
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
            Err(error) => return map_app_error(error),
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
                let is_markdown = crate::llms::wants_markdown(&headers, query.format.as_deref());
                if is_markdown
                    && query
                        .expand
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                {
                    return problem(
                        StatusCode::BAD_REQUEST,
                        "Invalid expand",
                        "expand is not supported with Markdown responses.",
                        None,
                    );
                }
                let expand_specs = if is_markdown {
                    Vec::new()
                } else {
                    match expand_specs_for(&state, &record_type, query.expand.as_deref()) {
                        Ok(specs) => specs,
                        Err(detail) => {
                            return problem(StatusCode::BAD_REQUEST, "Invalid expand", detail, None)
                        }
                    }
                };
                if is_markdown {
                    let response =
                        crate::llms::markdown_record_response(&state, &resolved, false).await;
                    let (parts, body) = response.into_parts();
                    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
                        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    };
                    let etag = draft_etag(resolved.record.revision, &bytes);
                    if if_none_match_matches(&headers, &etag) {
                        return private_not_modified(&etag);
                    }
                    return with_private_draft_headers(
                        Response::from_parts(parts, axum::body::Body::from(bytes)),
                        &etag,
                    );
                }
                let mut rest_record = authored_record(&state, resolved).await;
                let budget = ExpandBudget::default();
                if !expand_specs.is_empty() {
                    expand_rest_record(
                        &state,
                        &mut rest_record,
                        query.locale.as_deref(),
                        &expand_specs,
                        &budget,
                    )
                    .await;
                }
                let body = match serialize_json_vec(&rest_record) {
                    Ok(body) => body,
                    Err(response) => return *response,
                };
                let etag = draft_etag(rest_record.revision, &body);
                if if_none_match_matches(&headers, &etag) {
                    return private_not_modified(&etag);
                }
                let mut response = (
                    StatusCode::OK,
                    [(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/json"),
                    )],
                    body,
                )
                    .into_response();
                budget.mark(&mut response);
                with_private_draft_headers(response, &etag)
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

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn create_content(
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
    let mut recovered: Option<(String, bool)> = None;
    let idempotency_claim = match parse_idempotency_key(&headers) {
        Ok(Some(key)) => {
            let scope = idempotency_scope(
                &user.id,
                "POST",
                &format!("/api/v1/content/{record_type}"),
                &key,
            );
            let req_bytes = match serialize_json_vec(&payload) {
                Ok(bytes) => bytes,
                Err(response) => return *response,
            };
            let req_hash = idempotency_hash(&req_bytes);
            match claim_idempotency(&state, &scope, &req_hash).await {
                Ok(IdempotencyGate::Acquired { claim_token }) => Some((scope, claim_token)),
                Ok(IdempotencyGate::Replay(replayed)) => return replayed,
                Ok(IdempotencyGate::RecoverCreated {
                    record_id,
                    pending_publish,
                    claim_token,
                }) => {
                    recovered = Some((record_id, pending_publish));
                    Some((scope, claim_token))
                }
                Err(conflict) => return *conflict,
            }
        }
        Ok(None) => None,
        Err(bad) => return *bad,
    };
    if let Some((created_id, pending_publish)) = recovered {
        if pending_publish {
            let existing = match state.service.preview(&created_id).await {
                Ok(Some(existing)) => existing,
                Ok(None) => {
                    return problem(
                        StatusCode::NOT_FOUND,
                        "Not found",
                        format!("Record '{created_id}' was not found in '{record_type}'."),
                        None,
                    )
                }
                Err(error) => return map_app_error(error),
            };
            let publish_outcome = match state.service.build_audit_event(
                Some(&user.id),
                &user.username,
                "publish",
                &record_type,
                &existing.id,
                json!({ "revision": existing.revision }),
            ) {
                Ok(publish_audit) => {
                    state
                        .service
                        .publish_snapshot_audited(&existing, &publish_audit)
                        .await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = publish_outcome {
                let (err_status, err_value) =
                    super::publish_after_save_error_payload(existing.revision, &existing.id, error);
                let err_body = match serialize_json_string(&err_value) {
                    Ok(body) => body,
                    Err(response) => return *response,
                };
                if let Some((scope, token)) = idempotency_claim.as_ref() {
                    complete_idempotency(&state, scope, token, err_status, &err_body).await;
                }
                return replayed_json_response(err_status, err_body);
            }
        }
        return match state
            .service
            .preview_record_view_localized(&created_id, payload.locale.as_deref())
            .await
        {
            Ok(Some(mut resolved)) => {
                resolved.record = policy.filter_read_record(resolved.record);
                let dto = authored_record(&state, resolved).await;
                let body = match serialize_json_string(&dto) {
                    Ok(body) => body,
                    Err(response) => return *response,
                };
                if let Some((scope, token)) = idempotency_claim.as_ref() {
                    complete_idempotency(&state, scope, token, StatusCode::CREATED, &body).await;
                }
                replayed_json_response(StatusCode::CREATED, body)
            }
            Ok(None) => problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{created_id}' was not found in '{record_type}'."),
                None,
            ),
            Err(error) => map_app_error(error),
        };
    }
    let create_audit = match state.service.build_audit_event(
        Some(&user.id),
        &user.username,
        "create",
        &record_type,
        "",
        json!({ "revision": 1 }),
    ) {
        Ok(event) => event,
        Err(error) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            return map_app_error(error);
        }
    };
    let idem_complete =
        idempotency_claim
            .as_ref()
            .map(|(scope, token)| storage::IdempotencyComplete {
                scope_key: scope.clone(),
                claim_token: token.clone(),
                status_code: StatusCode::CREATED.as_u16(),
                response_body: String::new(),
                pending_publish: payload.publish,
            });
    let record = match state
        .service
        .create_draft_audited_idempotent(
            &record_type,
            payload.data,
            payload.locale,
            payload.base_id,
            Some(user.id.clone()),
            &create_audit,
            idem_complete.as_ref(),
        )
        .await
    {
        Ok(record) => record,
        Err(error) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            return map_app_error(error);
        }
    };
    if payload.publish {
        let publish_outcome = match state.service.build_audit_event(
            Some(&user.id),
            &user.username,
            "publish",
            &record_type,
            &record.id,
            json!({ "revision": record.revision }),
        ) {
            Ok(publish_audit) => {
                state
                    .service
                    .publish_snapshot_audited(&record, &publish_audit)
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = publish_outcome {
            let (err_status, err_value) =
                super::publish_after_save_error_payload(record.revision, &record.id, error);
            let err_body = match serialize_json_string(&err_value) {
                Ok(body) => body,
                Err(response) => return *response,
            };
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                complete_idempotency(&state, scope, token, err_status, &err_body).await;
            }
            return (
                err_status,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                )],
                err_body,
            )
                .into_response();
        }
    }
    let created_locale = record.locale.clone();
    let created_id = record.id.clone();
    match state
        .service
        .preview_record_view_localized(&created_id, created_locale.as_deref())
        .await
    {
        Ok(Some(mut resolved)) => {
            resolved.record = policy.filter_read_record(resolved.record);
            let dto = authored_record(&state, resolved).await;
            let body = match serialize_json_string(&dto) {
                Ok(body) => body,
                Err(response) => return *response,
            };
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                complete_idempotency(&state, scope, token, StatusCode::CREATED, &body).await;
            }
            (
                StatusCode::CREATED,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                )],
                body,
            )
                .into_response()
        }
        Ok(None) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{created_id}' was not found in '{record_type}'."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn update_content(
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
    let incoming = application::policy::merge_record_data(&existing.data, &payload.data);
    let merged_data = policy.preserve_unwritable_fields(&incoming, Some(&existing.data));
    let if_match_revision = match parse_if_match(&headers) {
        Ok(revision) => revision,
        Err(response) => return *response,
    };
    if let (Some(body), Some(header)) = (payload.expected_revision, if_match_revision) {
        if body != header {
            return problem(
                StatusCode::BAD_REQUEST,
                "Conflicting preconditions",
                "expected_revision in the body and If-Match name different revisions.",
                None,
            );
        }
    }
    let expected_revision = payload.expected_revision.or(if_match_revision);
    let update_audit = match state.service.build_audit_event(
        Some(&user.id),
        &user.username,
        "update",
        &record_type,
        &id,
        json!({ "revision": null }),
    ) {
        Ok(event) => event,
        Err(error) => return map_app_error(error),
    };
    let record = match state
        .service
        .update_draft_audited(&id, merged_data, expected_revision, &update_audit)
        .await
    {
        Ok(record) => record,
        Err(error) => return map_app_error(error),
    };
    if payload.publish {
        let publish_audit = match state.service.build_audit_event(
            Some(&user.id),
            &user.username,
            "publish",
            &record_type,
            &record.id,
            json!({ "revision": record.revision }),
        ) {
            Ok(event) => event,
            Err(error) => {
                return super::publish_after_save_error(record.revision, &record.id, error)
            }
        };
        if let Err(error) = state
            .service
            .publish_snapshot_audited(&record, &publish_audit)
            .await
        {
            return super::publish_after_save_error(record.revision, &record.id, error);
        }
    }
    match state
        .service
        .preview_record_view_localized(&id, existing.locale.as_deref())
        .await
    {
        Ok(Some(mut resolved)) => {
            resolved.record = policy.filter_read_record(resolved.record);
            (
                StatusCode::OK,
                Json(authored_record(&state, resolved).await),
            )
                .into_response()
        }
        Ok(None) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{id}' was not found in '{record_type}'."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

/// Builds a strong draft `ETag` of the form `"<revision>-<sha256_prefix>"`.
///
/// The hash prefix distinguishes representations across locales, roles, expansions, and
/// formats (`If-None-Match`), while the leading revision lets clients copy the `ETag`
/// verbatim into `If-Match` for optimistic concurrency on writes and publishes (RFC 9110).
fn draft_etag(revision: i64, body: &[u8]) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(body);
    let mut prefix = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(prefix, "{byte:02x}");
    }
    format!("\"{revision}-{prefix}\"")
}

fn with_private_draft_headers(mut response: Response, etag: &str) -> Response {
    let h = response.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    h.insert(
        header::VARY,
        HeaderValue::from_static("Accept, Authorization"),
    );
    if let Ok(value) = HeaderValue::from_str(etag) {
        h.insert(header::ETAG, value);
    }
    response
}

fn private_not_modified(etag: &str) -> Response {
    with_private_draft_headers(StatusCode::NOT_MODIFIED.into_response(), etag)
}

/// Reads `If-Match` for an optimistic-concurrency check. `*` asks for no revision check.
/// Accepts either a quoted/bare revision (`"3"` or `3`) or a verbatim draft `ETag` emitted
/// by `GET ?draft=true` (`"3-<hex>"`). Any other value is refused with `400 Bad Request`.
pub(super) fn parse_if_match(headers: &HeaderMap) -> Result<Option<i64>, Box<Response>> {
    let Some(value) = headers.get(header::IF_MATCH) else {
        return Ok(None);
    };
    let raw = value.to_str().unwrap_or_default().trim();
    if raw == "*" {
        return Ok(None);
    }
    let unquoted = raw.trim_matches('"');
    let parsed = if let Some((rev_part, hash_part)) = unquoted.split_once('-') {
        if !hash_part.is_empty() && hash_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            rev_part.parse::<i64>().ok()
        } else {
            None
        }
    } else {
        unquoted.parse::<i64>().ok()
    };
    parsed.map(Some).ok_or_else(|| {
        Box::new(problem(
            StatusCode::BAD_REQUEST,
            "Invalid precondition",
            "If-Match must be the record's revision (for example \"3\"), a draft ETag (\"3-<hex>\"), or *.",
            None,
        ))
    })
}
