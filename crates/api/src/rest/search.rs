//! Published search and suggestions.

use super::{
    header, map_app_error, pagination_link_header, problem, public_cache_control, AppState,
    Deserialize, Extension, IntoResponse, Json, Query, Response, Serialize, StatusCode,
};

#[derive(Deserialize)]
pub(super) struct SearchQuery {
    #[serde(default)]
    pub(super) q: String,
    #[serde(rename = "type")]
    pub(super) record_type: Option<String>,
    pub(super) locale: Option<String>,
    pub(super) limit: Option<i64>,
    pub(super) offset: Option<i64>,
}

#[derive(Serialize)]
pub(super) struct RestSearchHit {
    pub(super) id: String,
    #[serde(rename = "type")]
    pub(super) record_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) locale: Option<String>,
    pub(super) title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) slug: Option<String>,
    pub(super) rank: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) snippet: Option<String>,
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

pub(super) async fn search_published(
    Extension(state): Extension<AppState>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    Query(query): Query<SearchQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return problem(
            StatusCode::BAD_REQUEST,
            "Invalid limit",
            "limit must be between 1 and 50.",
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
    let (limit, offset) = (
        usize::try_from(limit).unwrap_or(usize::MAX),
        usize::try_from(offset).unwrap_or(usize::MAX),
    );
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
        .search_page(
            query.q.trim(),
            record_type,
            locale,
            application::SearchScope::Published,
            false,
            limit,
            offset,
        )
        .await
    {
        Ok(page) => {
            let results: Vec<RestSearchHit> = page.results.into_iter().map(Into::into).collect();
            let mut response = Json(serde_json::json!({
                "query": query.q.trim(),
                "results": results,
                "meta": {
                    "limit": limit,
                    "offset": offset,
                    "has_next": page.has_next,
                },
            }))
            .into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                public_cache_control(&state, record_type),
            );
            if let Some(link) =
                pagination_link_header(uri.path(), uri.query(), limit, offset, page.has_next)
            {
                response.headers_mut().insert(header::LINK, link);
            }
            response
        }
        Err(error) => map_app_error(error),
    }
}

pub(super) async fn suggest_published(
    Extension(state): Extension<AppState>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let limit = usize::try_from(query.limit.unwrap_or(8).clamp(1, 20)).unwrap_or(1);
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
