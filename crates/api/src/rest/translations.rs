//! Per-locale translation save, publish, unpublish and delete.

use super::{
    authenticate_type_policy, forbidden_fields_response, forbidden_ownership_response,
    map_app_error, problem, Action, AppState, Extension, HeaderMap, IntoResponse, Json, Path,
    Response, RestRecord, StatusCode, UpdatePayload,
};

pub(super) async fn save_translation(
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
        return forbidden_ownership_response(&user, &record_type);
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
            format!("{} does not allow publishing content.", user.your_role()),
            None,
        );
    }
    if let Err(fields) = policy.check_write_data(&payload.data, Some(&existing.data)) {
        return forbidden_fields_response(&user, &fields);
    }
    if let Err(error) = state
        .service
        .save_translation_as(&id, &locale, payload.data, &policy)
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
        Ok(Some(mut resolved)) => {
            resolved.record = policy.filter_read_record(resolved.record);
            (StatusCode::OK, Json(RestRecord::from(resolved))).into_response()
        }
        Ok(None) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Translation '{locale}' for '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

pub(super) async fn publish_translation(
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
        return forbidden_ownership_response(&user, &record_type);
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

pub(super) async fn unpublish_translation(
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
        return forbidden_ownership_response(&user, &record_type);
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

pub(super) async fn delete_translation(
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
        return forbidden_ownership_response(&user, &record_type);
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
