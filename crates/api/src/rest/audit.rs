//! Audit event listing.

use super::{
    authenticate_bearer, header, json, map_app_error, pagination_link_header, problem, AppState,
    Deserialize, Extension, HeaderMap, IntoResponse, Json, Query, Response, StatusCode,
};

#[derive(Default, Deserialize)]
pub(super) struct AuditQuery {
    pub(super) limit: Option<usize>,
    pub(super) offset: Option<usize>,
}

pub(super) async fn list_audit_events(
    Extension(state): Extension<AppState>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: HeaderMap,
    Query(query): Query<AuditQuery>,
) -> Response {
    let user = match authenticate_bearer(&state, &headers).await {
        Ok(user) => user,
        Err(denied) => return *denied,
    };
    if !user.is_unlimited_admin() {
        return problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            "Viewing audit events needs an administrator's token without a role limit.",
            None,
        );
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0);
    // One extra row tells whether another page exists (`meta.has_next`).
    match state.service.list_audit_events(limit + 1, offset).await {
        Ok(mut events) => {
            let has_next = events.len() > limit;
            events.truncate(limit);
            let count = events.len();
            let mut response = (
                StatusCode::OK,
                Json(json!({
                    "items": events,
                    "meta": {
                        "limit": limit,
                        "offset": offset,
                        "count": count,
                        "has_next": has_next
                    }
                })),
            )
                .into_response();
            if let Some(link) =
                pagination_link_header(uri.path(), uri.query(), limit, offset, has_next)
            {
                response.headers_mut().insert(header::LINK, link);
            }
            response
        }
        Err(error) => map_app_error(error),
    }
}
