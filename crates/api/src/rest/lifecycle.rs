//! Publish, unpublish, delete and revision handling.

use super::*;

pub(super) async fn publish_content(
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
    // `If-Match` pins the publish to a revision, as on record writes.
    let expected = match super::records::parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(response) => return *response,
    };
    let audit = match state.service.build_audit_event(
        Some(&user.id),
        &user.username,
        "publish",
        &record_type,
        &id,
        json!({}),
    ) {
        Ok(event) => event,
        Err(error) => return map_app_error(error),
    };
    let outcome = match expected {
        Some(revision) => {
            state
                .service
                .publish_expected_audited(&id, revision, &audit)
                .await
        }
        None => state.service.publish_audited(&id, &audit).await,
    };
    match outcome {
        Ok(true) => (StatusCode::OK, Json(json!({ "id": id, "published": true }))).into_response(),
        Ok(false) => problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Record '{id}' was not found."),
            None,
        ),
        Err(error) => map_app_error(error),
    }
}

pub(super) async fn unpublish_content(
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
    let audit = match state.service.build_audit_event(
        Some(&user.id),
        &user.username,
        "unpublish",
        &record_type,
        &id,
        json!({}),
    ) {
        Ok(event) => event,
        Err(error) => return map_app_error(error),
    };
    match state.service.unpublish_audited(&id, &audit).await {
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

pub(super) async fn delete_content(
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
    let audit = match state.service.build_audit_event(
        Some(&user.id),
        &user.username,
        "delete",
        &record_type,
        &id,
        json!({}),
    ) {
        Ok(event) => event,
        Err(error) => return map_app_error(error),
    };
    match state
        .service
        .delete_draft_audited(&id, Some(&user.id), &audit)
        .await
    {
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

pub(super) async fn list_revisions(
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

pub(super) async fn restore_revision(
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
    let audit = match state.service.build_audit_event(
        Some(&user.id),
        &user.username,
        "restore",
        &record_type,
        &id,
        json!({ "restored_from": revision, "revision": null }),
    ) {
        Ok(event) => event,
        Err(error) => return map_app_error(error),
    };
    let restored = match state
        .service
        .restore_revision_audited(&id, revision, &policy, &audit)
        .await
    {
        Ok(record) => record,
        Err(error) => return map_app_error(error),
    };
    match state.service.resolve_record(restored).await {
        Ok(resolved) => (StatusCode::OK, Json(RestRecord::from(resolved))).into_response(),
        Err(error) => map_app_error(error),
    }
}
