//! `GET /api/v1/redirects`: former slugs of public records (ADR 0105).

use super::{
    body_etag, header, if_none_match_matches, json, known_collection_or_taxonomy, map_app_error,
    not_modified_response, pagination_link_header, problem, public_cache_control,
    records::list_body, serialize_json_vec, with_cache_headers, AppState, Deserialize, Extension,
    HeaderMap, HeaderValue, IntoResponse, Query, Response, StatusCode, Value,
};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RedirectsQuery {
    #[serde(rename = "type")]
    record_type: Option<String>,
    locale: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

/// Lists each former slug with the present one, for sites that write their redirects in advance.
pub(super) async fn list_redirects(
    Extension(state): Extension<AppState>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: HeaderMap,
    Query(query): Query<RedirectsQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(100);
    if !(1..=100).contains(&limit) {
        return problem(
            StatusCode::BAD_REQUEST,
            "Invalid limit",
            "limit must be between 1 and 100.",
            None,
        );
    }
    let offset = query.offset.unwrap_or(0);
    // The same types that `by-slug` answers for.
    let types: Vec<String> = match &query.record_type {
        Some(requested) if !known_collection_or_taxonomy(&state, requested) => {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Unknown content type '{requested}'."),
                None,
            );
        }
        Some(requested) => vec![requested.clone()],
        None => state
            .content_registry
            .all_types()
            .map(|(key, _)| key.to_owned())
            .filter(|key| known_collection_or_taxonomy(&state, key))
            .collect(),
    };
    let redirects = match state
        .service
        .slug_redirects(&types, query.locale.as_deref())
        .await
    {
        Ok(redirects) => redirects,
        Err(error) => return map_app_error(error),
    };
    let page = redirects.get(offset..).unwrap_or_default();
    let has_next = page.len() > limit;
    let items: Vec<Value> = page
        .iter()
        .take(limit)
        .map(|redirect| {
            json!({
                "type": redirect.record_type,
                "id": redirect.id,
                "locale": redirect.locale,
                "from": redirect.from,
                "to": redirect.to,
            })
        })
        .collect();
    let body = match serialize_json_vec(&list_body(&items, limit, offset, has_next, None)) {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let cache_control = public_cache_control(&state, query.record_type.as_deref());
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
    if let Some(link) = pagination_link_header(uri.path(), uri.query(), limit, offset, has_next) {
        response.headers_mut().insert(header::LINK, link);
    }
    with_cache_headers(response, cache_control, &etag)
}
