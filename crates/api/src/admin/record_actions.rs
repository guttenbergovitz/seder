//! Publish, unpublish, discard, duplicate, bulk actions and revision restore.

use super::{
    actor_name, csrf_valid, editor_error_messages, editor_response, internal_error, media, Action,
    AppState, ApplicationError, AuthenticatedSession, Extension, Form, IntoResponse, MutationForm,
    Path, Redirect, Response, Role, StatusCode, Value, MEDIA_TYPE,
};

pub(super) async fn unpublish_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !state
        .service
        .can_access_record(
            &record,
            &session.role,
            Some(&session.user_id),
            Action::Publish,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let actor = actor_name(&state, &session).await;
    let audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "unpublish",
        &record.record_type,
        &id,
        serde_json::json!({}),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state.service.unpublish_audited(&id, &audit).await {
        Ok(true) => {
            Redirect::to(&format!("/admin/records/{id}/edit?notice=unpublished")).into_response()
        }
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

#[derive(serde::Deserialize)]
pub(super) struct FormerSlugForm {
    csrf_token: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    locale: String,
    #[serde(default)]
    field: String,
    #[serde(default)]
    value: String,
}

/// Removes one former slug of a record, for example one published by mistake (ADR 0105).
pub(super) async fn remove_former_slug(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<FormerSlugForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !state
        .service
        .can_access_record(
            &record,
            &session.role,
            Some(&session.user_id),
            Action::Publish,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(scope) = storage::ClaimScope::parse(&form.scope) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let actor = actor_name(&state, &session).await;
    let audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "remove_former_slug",
        &record.record_type,
        &id,
        serde_json::json!({ "slug": form.value, "locale": form.locale }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    let former = storage::FormerSlug {
        record_type: record.record_type,
        scope,
        locale: form.locale,
        field: form.field,
        value: form.value,
        record_id: id.clone(),
        current: None,
    };
    match state
        .service
        .forget_former_slug_audited(&former, &audit)
        .await
    {
        // Already gone counts as done: the page shows what is left.
        Ok(_) => Redirect::to(&format!(
            "/admin/records/{id}/edit?notice=former-slug-removed"
        ))
        .into_response(),
        Err(error) => internal_error(error),
    }
}

pub(super) async fn discard_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !state
        .service
        .can_access_record(
            &record,
            &session.role,
            Some(&session.user_id),
            Action::Update,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state.service.discard_changes(&id).await {
        Ok(true) => {
            Redirect::to(&format!("/admin/records/{id}/edit?notice=discarded")).into_response()
        }
        // Not published: nothing to return to.
        Ok(false) => Redirect::to(&format!("/admin/records/{id}/edit")).into_response(),
        Err(error) => {
            record_action_error(
                &state,
                &id,
                &session.role,
                &session.csrf_token,
                Some(&session.user_id),
                error,
            )
            .await
        }
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn duplicate_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if record.record_type == MEDIA_TYPE
        || state.registry.singletons.contains_key(&record.record_type)
    {
        return (
            StatusCode::BAD_REQUEST,
            "Singletons and media items cannot be duplicated.",
        )
            .into_response();
    }
    let policy = state
        .service
        .resolve_policy(&record.record_type, &session.role)
        .await;
    if !policy.allows_record(
        Action::Read,
        Some(&session.user_id),
        record.created_by.as_deref(),
    ) || policy.scope_for(Action::Create) == application::AccessScope::None
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Hidden and read-only values of the source are not carried over to the copy.
    let mut cloned_data = policy.without_unwritable_fields(&record.data);
    if let (Some(def), Some(obj)) = (
        state.registry.get_type(&record.record_type),
        cloned_data.as_object_mut(),
    ) {
        let short_suffix = &id[..id.len().min(6)];
        for (field_name, field_def) in &def.fields {
            match field_def {
                schema::Field::Slug { max_length, .. } => {
                    if let Some(existing) = obj.get(field_name).and_then(Value::as_str) {
                        let base = existing.trim();
                        if !base.is_empty() {
                            let mut next = format!("{base}-copy-{short_suffix}");
                            if let Some(max) = max_length {
                                next = next.chars().take(*max).collect();
                            }
                            obj.insert(field_name.clone(), Value::String(next));
                        }
                    } else if !policy.is_field_writable(field_name) {
                        // The source slug was restricted and not copied: the copy gets a fresh one.
                        let mut next = format!("copy-{short_suffix}");
                        if let Some(max) = max_length {
                            next = next.chars().take(*max).collect();
                        }
                        obj.insert(field_name.clone(), Value::String(next));
                    }
                }
                schema::Field::Text { max_length, .. }
                    if def.label.as_deref() == Some(field_name.as_str())
                        || (def.label.is_none()
                            && (field_name == "title" || field_name == "name")) =>
                {
                    if let Some(existing) = obj.get(field_name).and_then(Value::as_str) {
                        let mut next = format!("{existing} (Copy)");
                        if let Some(max) = max_length {
                            next = next.chars().take(*max).collect();
                        }
                        obj.insert(field_name.clone(), Value::String(next));
                    }
                }
                _ => {}
            }
        }
    }
    let actor = actor_name(&state, &session).await;
    let audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "record_duplicated",
        &record.record_type,
        "",
        serde_json::json!({ "source_id": id }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state
        .service
        .create_draft_audited(
            &record.record_type,
            cloned_data,
            None,
            None,
            Some(session.user_id.clone()),
            &audit,
        )
        .await
    {
        Ok(created) => Redirect::to(&format!("/admin/records/{}/edit", created.id)).into_response(),
        Err(error) => internal_error(error),
    }
}

pub(super) async fn bulk_records(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Response {
    if state.registry.get_type(&record_type).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut csrf_token = String::new();
    let mut bulk_action = String::new();
    let mut ids: Vec<String> = Vec::new();
    for (k, v) in pairs {
        match k.as_str() {
            "csrf_token" => csrf_token = v,
            "action" => bulk_action = v,
            "ids" => {
                let id = v.trim();
                if !id.is_empty() && !ids.iter().any(|existing| existing == id) {
                    ids.push(id.to_string());
                }
            }
            _ => {}
        }
    }
    if !csrf_valid(&csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let required_action = match bulk_action.as_str() {
        "publish" | "unpublish" => Action::Publish,
        "delete" => Action::Delete,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    let actor = actor_name(&state, &session).await;
    let mut succeeded = 0usize;
    let mut skipped = 0usize;

    for id in ids.into_iter().take(100) {
        let Ok(Some(record)) = state.service.preview(&id).await else {
            skipped += 1;
            continue;
        };
        if record.record_type != record_type
            || !policy.allows_record(
                required_action,
                Some(&session.user_id),
                record.created_by.as_deref(),
            )
        {
            skipped += 1;
            continue;
        }
        let Ok(audit) = state.service.build_audit_event(
            Some(&session.user_id),
            &actor,
            &format!("bulk_{bulk_action}"),
            &record_type,
            &id,
            serde_json::json!({}),
        ) else {
            skipped += 1;
            continue;
        };
        let ok = match bulk_action.as_str() {
            "publish" => state
                .service
                .publish_audited(&id, &audit)
                .await
                .unwrap_or(false),
            "unpublish" => state
                .service
                .unpublish_audited(&id, &audit)
                .await
                .unwrap_or(false),
            "delete" => state
                .service
                .delete_draft_audited(&id, Some(&session.user_id), &audit)
                .await
                .unwrap_or(false),
            _ => false,
        };
        if ok {
            succeeded += 1;
        } else {
            skipped += 1;
        }
    }
    let verb = match bulk_action.as_str() {
        "publish" => "Published",
        "unpublish" => "Unpublished",
        _ => "Moved to Trash:",
    };
    let summary = if skipped > 0 {
        format!("{verb} {succeeded} record(s); skipped {skipped}.")
    } else {
        format!("{verb} {succeeded} record(s).")
    };
    let encoded = media::percent_encode(&summary);
    Redirect::to(&format!("/admin/{record_type}?bulk={encoded}")).into_response()
}

pub(super) async fn publish_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let record_type = record.record_type.clone();
    if !state
        .service
        .can_access_record(
            &record,
            &session.role,
            Some(&session.user_id),
            Action::Publish,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let actor = actor_name(&state, &session).await;
    let audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "publish",
        &record_type,
        &id,
        serde_json::json!({}),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state.service.publish_audited(&id, &audit).await {
        Ok(true) => Redirect::to(&format!("/admin/records/{id}/edit")).into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            record_action_error(
                &state,
                &id,
                &session.role,
                &session.csrf_token,
                Some(&session.user_id),
                error,
            )
            .await
        }
    }
}

pub(super) async fn restore_record_revision(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path((id, revision)): Path<(String, i64)>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let record_type = record.record_type.clone();
    if !state
        .service
        .can_access_record(
            &record,
            &session.role,
            Some(&session.user_id),
            Action::Update,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    let actor = actor_name(&state, &session).await;
    let audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "restore",
        &record_type,
        &id,
        serde_json::json!({ "restored_from": revision, "revision": null }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state
        .service
        .restore_revision_audited(&id, revision, &policy, &audit)
        .await
    {
        Ok(_restored) => {
            Redirect::to(&format!("/admin/records/{id}/edit?notice=saved")).into_response()
        }
        Err(error) => {
            record_action_error(
                &state,
                &id,
                &session.role,
                &session.csrf_token,
                Some(&session.user_id),
                error,
            )
            .await
        }
    }
}

pub(super) async fn record_action_error(
    state: &AppState,
    id: &str,
    role: &Role,
    csrf_token: &str,
    viewer: Option<&str>,
    error: ApplicationError,
) -> Response {
    let Some(messages) = editor_error_messages(&error) else {
        return internal_error(error);
    };
    match state.service.preview(id).await {
        Ok(Some(record)) => {
            editor_response(
                state,
                &record.record_type,
                Some(&record.data),
                Some(id),
                role,
                csrf_token,
                &messages,
                viewer,
            )
            .await
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}
