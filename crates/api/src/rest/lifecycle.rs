//! Publish, unpublish, delete and revision handling.

use super::{
    authenticate_type_policy, claim_idempotency, forbidden_ownership_response, header,
    idempotency_hash, idempotency_scope, json, map_app_error, parse_idempotency_key, problem,
    release_idempotency, serialize_json_string, Action, AppState, Extension, HeaderMap,
    HeaderValue, IdempotencyGate, IntoResponse, Json, Path, Response, RestRecord, StatusCode,
};

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
    let idempotency_claim = match parse_idempotency_key(&headers) {
        Ok(Some(key)) => {
            let scope = idempotency_scope(
                &user.id,
                "POST",
                &format!("/api/v1/content/{record_type}/{id}/publish"),
                &key,
            );
            let req_hash = idempotency_hash(format!("publish:{expected:?}").as_bytes());
            match claim_idempotency(&state, &scope, &req_hash).await {
                Ok(IdempotencyGate::Acquired { claim_token }) => Some((scope, claim_token)),
                Ok(IdempotencyGate::Replay(replayed)) => return replayed,
                Ok(IdempotencyGate::RecoverCreated { claim_token, .. }) => {
                    Some((scope, claim_token))
                }
                Err(conflict) => return *conflict,
            }
        }
        Ok(None) => None,
        Err(bad) => return *bad,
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
        Err(error) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            return map_app_error(error);
        }
    };
    let body = match serialize_json_string(&json!({ "id": id, "published": true })) {
        Ok(body) => body,
        Err(response) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            return *response;
        }
    };
    let idem_complete =
        idempotency_claim
            .as_ref()
            .map(|(scope, token)| storage::IdempotencyComplete {
                scope_key: scope.clone(),
                claim_token: token.clone(),
                status_code: StatusCode::OK.as_u16(),
                response_body: body.clone(),
                pending_publish: false,
            });
    let outcome = match expected {
        Some(revision) => {
            state
                .service
                .publish_expected_audited_idempotent(&id, revision, &audit, idem_complete.as_ref())
                .await
        }
        None => {
            state
                .service
                .publish_audited_idempotent(&id, &audit, idem_complete.as_ref())
                .await
        }
    };
    match outcome {
        Ok(true) => (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            )],
            body,
        )
            .into_response(),
        Ok(false) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found."),
                None,
            )
        }
        Err(error) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            map_app_error(error)
        }
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
    let idempotency_claim = match parse_idempotency_key(&headers) {
        Ok(Some(key)) => {
            let scope = idempotency_scope(
                &user.id,
                "POST",
                &format!("/api/v1/content/{record_type}/{id}/unpublish"),
                &key,
            );
            let req_hash = idempotency_hash(b"unpublish");
            match claim_idempotency(&state, &scope, &req_hash).await {
                Ok(IdempotencyGate::Acquired { claim_token }) => Some((scope, claim_token)),
                Ok(IdempotencyGate::Replay(replayed)) => return replayed,
                Ok(IdempotencyGate::RecoverCreated { claim_token, .. }) => {
                    Some((scope, claim_token))
                }
                Err(conflict) => return *conflict,
            }
        }
        Ok(None) => None,
        Err(bad) => return *bad,
    };
    let audit = match state.service.build_audit_event(
        Some(&user.id),
        &user.username,
        "unpublish",
        &record_type,
        &id,
        json!({}),
    ) {
        Ok(event) => event,
        Err(error) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            return map_app_error(error);
        }
    };
    let body = match serialize_json_string(&json!({ "id": id, "published": false })) {
        Ok(body) => body,
        Err(response) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            return *response;
        }
    };
    let idem_complete =
        idempotency_claim
            .as_ref()
            .map(|(scope, token)| storage::IdempotencyComplete {
                scope_key: scope.clone(),
                claim_token: token.clone(),
                status_code: StatusCode::OK.as_u16(),
                response_body: body.clone(),
                pending_publish: false,
            });
    match state
        .service
        .unpublish_audited_idempotent(&id, &audit, idem_complete.as_ref())
        .await
    {
        Ok(true) => (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            )],
            body,
        )
            .into_response(),
        Ok(false) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Record '{id}' was not found."),
                None,
            )
        }
        Err(error) => {
            if let Some((scope, token)) = idempotency_claim.as_ref() {
                release_idempotency(&state, scope, token).await;
            }
            map_app_error(error)
        }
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
