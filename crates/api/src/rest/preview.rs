//! Signed consumer preview tokens.

use super::{
    authenticate_type_policy, forbidden_ownership_response, header, json, map_app_error, problem,
    Action, AppState, Deserialize, Extension, HeaderMap, HeaderValue, IntoResponse, Json, Path,
    Response, RestRecord, StatusCode, Value,
};

#[derive(Default, Deserialize)]
pub(super) struct PreviewTokenPayload {
    pub(super) locale: Option<String>,
}

pub(super) async fn create_preview_token(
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
        return forbidden_ownership_response(&user, &record_type);
    }
    let locale = payload
        .and_then(|Json(body)| body.locale)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let (token, expires_at) = state.preview.sign_now(
        &existing.id,
        &existing.record_type,
        locale.as_deref(),
        &user.id,
        user.issuer_role(),
    );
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

pub(super) async fn get_signed_preview(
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
    // A token without its issuer cannot be checked against a policy, so it is refused.
    let Some(uid) = claims.uid.as_deref().filter(|_| claims.role.is_some()) else {
        return problem(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            "Preview token is invalid or has expired.",
            None,
        );
    };
    // The issuer as they are now: a deactivated or deleted issuer ends the link, and the
    // policy is their current role, not the one they had when the link was minted.
    let issuer = match state.service.identity().get_user_by_id(uid).await {
        Ok(Some(user)) if user.active => user,
        Ok(_) => {
            return problem(
                StatusCode::UNAUTHORIZED,
                "Unauthorized",
                "Preview token is invalid or has expired.",
                None,
            )
        }
        Err(error) => return map_app_error(application::ApplicationError::Storage(error)),
    };
    match state
        .service
        .preview_record_view_localized(&claims.sub, claims.loc.as_deref())
        .await
    {
        Ok(Some(mut resolved)) if resolved.record.record_type == claims.typ => {
            let policy = state
                .service
                .resolve_token_policy(&claims.typ, &issuer.role, claims.limit.as_ref())
                .await;
            if !policy.allows_record(
                Action::Read,
                Some(uid),
                resolved.record.created_by.as_deref(),
            ) {
                return problem(
                    StatusCode::NOT_FOUND,
                    "Not found",
                    format!("Record '{}' was not found.", claims.sub),
                    None,
                );
            }
            resolved.record = policy.filter_read_record(resolved.record);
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
