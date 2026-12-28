//! Record list, singleton editor, drawers, create, edit and update.

use super::{
    actor_name, admin_page, badge, csrf_valid, data_table, display_timestamp, drawer_form_response,
    editable_taxonomy, editable_type, editor, editor_response, escape_html, format_field_error,
    header, icon, internal_error, media, panel_start, record_data, render_template, schedule, ui,
    validation_alert, Action, AppState, ApplicationError, AuthenticatedSession, BadgeTone,
    Deserialize, Extension, Form, HashMap, HeaderValue, Html, Icon, IntoResponse, Json,
    MutationForm, Path, PublicationStatus, Query, Redirect, Registry, RenderMode, Response, Role,
    StatusCode, Value, MEDIA_TYPE,
};
use std::fmt::Write as _;

pub(super) async fn singleton_editor(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
) -> Response {
    if !state.registry.singletons.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if !policy.scope_for(Action::Read).allows_any() {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state.service.draft_records(&record_type, 2, 0).await {
        Ok(records) if records.len() > 1 => (
            StatusCode::CONFLICT,
            "This singleton has multiple records. Resolve the duplicates first.",
        )
            .into_response(),
        Ok(records) => match records.first() {
            Some(record) => {
                Redirect::to(&format!("/admin/records/{}/edit", record.id)).into_response()
            }
            None => {
                editor_response(
                    &state,
                    &record_type,
                    None,
                    None,
                    &session.role,
                    &session.csrf_token,
                    &[],
                    Some(&session.user_id),
                )
                .await
            }
        },
        Err(error) => internal_error(error),
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn record_list(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if state.registry.singletons.contains_key(&record_type) {
        return Redirect::to(&format!("/admin/settings/content/{record_type}")).into_response();
    }
    let Some(definition) = editable_type(&state.registry, &record_type) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if !policy.scope_for(Action::Read).allows_any() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let all_records: Vec<storage::Record> =
        match state.service.all_draft_records(&record_type).await {
            Ok(records) => records
                .into_iter()
                .filter(|record| {
                    policy.allows_record(
                        Action::Read,
                        Some(&session.user_id),
                        record.created_by.as_deref(),
                    )
                })
                .collect(),
            Err(error) => return internal_error(error),
        };
    let all_ids: Vec<String> = all_records.iter().map(|record| record.id.clone()).collect();
    let states = if all_ids.is_empty() {
        HashMap::new()
    } else {
        match state.service.publication(&all_ids).await {
            Ok(states) => states,
            Err(error) => return internal_error(error),
        }
    };

    let is_media = record_type == MEDIA_TYPE;
    let search_q = query.get("q").map_or_default(|s| s.trim());
    let status_filter = query
        .get("status")
        .map(|s| s.trim())
        .filter(|s| matches!(*s, "draft" | "published" | "changed"))
        .unwrap_or("all");
    let kind_filter = if is_media {
        query
            .get("kind")
            .map(|s| s.trim())
            .filter(|s| matches!(*s, "images" | "files"))
            .unwrap_or("all")
    } else {
        "all"
    };
    let view_mode = if is_media {
        query
            .get("view")
            .map(|s| s.trim())
            .filter(|s| matches!(*s, "grid" | "table"))
            .unwrap_or("grid")
    } else {
        "table"
    };
    let sort_by = query
        .get("sort")
        .map(|s| s.trim())
        .filter(|s| {
            matches!(
                *s,
                "updated_desc" | "updated_asc" | "title_asc" | "title_desc"
            )
        })
        .unwrap_or("updated_desc");
    let page: usize = query
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1);

    // Library folders group uploads (ADR 0086 follow-up). A folder includes its subfolders.
    let folder_filter = if is_media {
        query
            .get("folder")
            .map(|s| s.trim().to_string())
            .filter(|s| schema::is_valid_folder(s))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let mut folders: Vec<String> = all_records
        .iter()
        .filter_map(|record| record.data["folder"].as_str().map(str::to_string))
        .collect();
    folders.sort();
    folders.dedup();

    let total_unfiltered = all_records.len();
    let search_lower = search_q.to_lowercase();
    let mut filtered: Vec<(storage::Record, String)> = all_records
        .into_iter()
        .map(|record| {
            let label = state.service.record_label(&record);
            (record, label)
        })
        .filter(|(record, label)| {
            if !search_lower.is_empty()
                && !label.to_lowercase().contains(&search_lower)
                && !record.id.to_lowercase().contains(&search_lower)
            {
                return false;
            }
            if is_media && !folder_filter.is_empty() {
                let folder = record.data["folder"].as_str().unwrap_or_default();
                if folder != folder_filter && !folder.starts_with(&format!("{folder_filter}/")) {
                    return false;
                }
            }
            if is_media && kind_filter != "all" {
                let is_image = record.data["mime"]
                    .as_str()
                    .is_some_and(|mime| mime.starts_with("image/"));
                if (kind_filter == "images" && !is_image) || (kind_filter == "files" && is_image) {
                    return false;
                }
            }
            if status_filter != "all" {
                let st = states
                    .get(&record.id)
                    .map_or(PublicationStatus::Draft, |s| s.status);
                let matches_status = match status_filter {
                    "published" => st == PublicationStatus::Published,
                    "changed" => st == PublicationStatus::Changed,
                    "draft" => st == PublicationStatus::Draft,
                    _ => true,
                };
                if !matches_status {
                    return false;
                }
            }
            true
        })
        .collect();

    match sort_by {
        "updated_asc" => filtered.sort_by(|a, b| a.0.updated_at.cmp(&b.0.updated_at)),
        "title_asc" => filtered.sort_by_key(|a| a.1.to_lowercase()),
        "title_desc" => filtered.sort_by_key(|a| std::cmp::Reverse(a.1.to_lowercase())),
        _ => filtered.sort_by(|a, b| b.0.updated_at.cmp(&a.0.updated_at)),
    }

    #[expect(
        clippy::items_after_statements,
        reason = "declared next to its only use"
    )]
    const PAGE_SIZE: usize = 25;
    let record_count = filtered.len();
    let total_pages = record_count.div_ceil(PAGE_SIZE).max(1);
    let current_page = page.min(total_pages);
    let start = (current_page - 1) * PAGE_SIZE;
    let page_items: Vec<(storage::Record, String)> =
        filtered.into_iter().skip(start).take(PAGE_SIZE).collect();

    let name = escape_html(&definition.name);
    let name_lower = escape_html(&definition.name.to_lowercase());
    let singular_name = escape_html(&definition.singular_name);
    let record_type_html = escape_html(&record_type);
    let (kind, intro) = if record_type == MEDIA_TYPE {
        (
            "Library",
            "Upload images and documents once and use them across your content.".to_string(),
        )
    } else if editable_taxonomy(&state.registry, &record_type).is_some() {
        (
            "Vocabulary",
            "Manage the terms editors can reference in content.".to_string(),
        )
    } else {
        let kind = if state.registry.components.contains_key(&record_type) {
            "Reusable components"
        } else {
            "Content collection"
        };
        (
            kind,
            format!("Write, review and publish {name_lower} from one quiet workspace."),
        )
    };
    let can_create = policy.scope_for(Action::Create).allows_any();
    let new_link = if can_create {
        format!(
            "<a class='button button-primary' href='/admin/{record_type_html}/new'>{} New {singular_name}</a>",
            icon(Icon::Plus)
        )
    } else {
        String::new()
    };
    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><p class='eyebrow'>{kind}</p><h1>{name}</h1><p>{intro}</p></div><div class='page-actions'>{}</div></div>",
        if record_type == MEDIA_TYPE {
            media::upload_form(&session.csrf_token)
        } else {
            new_link.clone()
        },
    );
    if let Some(message) = query
        .get("upload_error")
        .filter(|_| record_type == MEDIA_TYPE)
    {
        content.push_str(&validation_alert(&[message]));
    }
    if let Some(bulk_msg) = query.get("bulk").filter(|msg| !msg.trim().is_empty()) {
        content.push_str(&ui::notice(bulk_msg));
    }
    if is_media
        && state
            .service
            .can_perform(MEDIA_TYPE, &session.role, Action::Create)
            .await
    {
        content.push_str("<div class='ui-stack u-gap-large'>");
        content.push_str(&media::dropzone_form(&session.csrf_token));
        if !folders.is_empty() {
            content.push_str("<nav class='ui-row u-gap-small' aria-label='Media folders'>");
            let _ = write!(
                content,
                "<a class='button button-secondary' href='/admin/{record_type_html}'>All</a>"
            );
            for folder in &folders {
                let _ = write!(content, "<a class='button button-secondary' href='/admin/{record_type_html}?folder={}'>{}</a>",
                    escape_html(folder),
                    escape_html(folder)
                );
            }
            content.push_str("</nav>");
        }
    }
    let count_label = if record_count == total_unfiltered {
        format!(
            "{record_count} {}",
            if record_count == 1 {
                "entry"
            } else {
                "entries"
            }
        )
    } else {
        format!("{record_count} of {total_unfiltered} entries")
    };
    content.push_str(&panel_start(
        "records-title",
        &format!("All {}", definition.name),
        Some(&count_label),
    ));

    let has_active_filter = !search_q.is_empty()
        || status_filter != "all"
        || kind_filter != "all"
        || sort_by != "updated_desc";
    if total_unfiltered > 0 || has_active_filter {
        let selected = |val: &str, cur: &str| if val == cur { " selected" } else { "" };
        let reset_link = if has_active_filter {
            format!("<a class='button button-secondary' href='/admin/{record_type_html}'>Reset</a>")
        } else {
            String::new()
        };
        let kind_select = if is_media {
            format!(
                "<select class='ui-select ui-filter-bar__select' name='kind' aria-label='Filter by file type'>\
                <option value='all'{}>All files</option>\
                <option value='images'{}>Images</option>\
                <option value='files'{}>Documents</option>\
                </select>\
                <select class='ui-select ui-filter-bar__select' name='view' aria-label='Display mode'>\
                <option value='grid'{}>Gallery grid</option>\
                <option value='table'{}>Table list</option>\
                </select>",
                selected("all", kind_filter),
                selected("images", kind_filter),
                selected("files", kind_filter),
                selected("grid", view_mode),
                selected("table", view_mode),
            )
        } else {
            String::new()
        };
        let _ = write!(content, "<form method='get' action='/admin/{record_type_html}' class='ui-filter-bar' role='search' aria-label='Filter {name}'>\
            <input class='ui-input ui-filter-bar__search' type='search' name='q' value='{}' placeholder='Search by title or ID…' aria-label='Search records'>\
            {kind_select}\
            <select class='ui-select ui-filter-bar__select' name='status' aria-label='Filter by status'>\
            <option value='all'{}>All statuses</option>\
            <option value='published'{}>Published</option>\
            <option value='changed'{}>Changed</option>\
            <option value='draft'{}>Draft</option>\
            </select>\
            <select class='ui-select ui-filter-bar__select' name='sort' aria-label='Sort records'>\
            <option value='updated_desc'{}>Recently updated</option>\
            <option value='updated_asc'{}>Oldest updated</option>\
            <option value='title_asc'{}>Title A–Z</option>\
            <option value='title_desc'{}>Title Z–A</option>\
            </select>\
            <button type='submit' class='button button-secondary'>Filter</button>{reset_link}</form>",
            escape_html(search_q),
            selected("all", status_filter),
            selected("published", status_filter),
            selected("changed", status_filter),
            selected("draft", status_filter),
            selected("updated_desc", sort_by),
            selected("updated_asc", sort_by),
            selected("title_asc", sort_by),
            selected("title_desc", sort_by),
        );
    }

    if total_unfiltered == 0 {
        if is_media {
            let _ = write!(content, "<div class='empty-state'><span class='record-icon'>{}</span><h3>No media uploaded yet.</h3><p class='field-note'>Use the upload zone above to add images or documents.</p></div>",
                icon(Icon::File),
            );
        } else {
            let _ = write!(content, "<div class='empty-state'><span class='record-icon'>{}</span><h3>Nothing here yet.</h3>{new_link}</div>",
                icon(Icon::File),
            );
        }
    } else if page_items.is_empty() {
        let _ = write!(content, "<div class='empty-state'><span class='record-icon'>{}</span><h3>No matching entries.</h3><a class='button button-secondary' href='/admin/{record_type_html}'>Clear filters</a></div>",
            icon(Icon::File),
        );
    } else if is_media && view_mode == "grid" {
        let has_thumb = state
            .service
            .media_store()
            .is_some_and(|store| store.preset_names().iter().any(|name| name == "thumb"));
        content.push_str("<div class='ui-media-grid'>");
        for (record, label) in page_items {
            let href = format!("/admin/records/{}/edit", record.id);
            let status_badge = match states.get(&record.id).map(|state| state.status) {
                Some(PublicationStatus::Published) => badge("Published", BadgeTone::Success),
                Some(PublicationStatus::Changed) => badge("Changed", BadgeTone::Accent),
                _ => badge("Draft", BadgeTone::Neutral),
            };
            let thumb = media::thumbnail(&record, has_thumb);
            let meta = media::card_meta(&record);
            content.push_str(&ui::media_card(&href, &thumb, &label, &meta, &status_badge));
        }
        content.push_str("</div>");
    } else {
        let mut rows = String::new();
        for (record, label) in page_items {
            let id = escape_html(&record.id);
            let label_html = escape_html(&label);
            let status_badge = match states.get(&record.id).map(|state| state.status) {
                Some(PublicationStatus::Published) => badge("Published", BadgeTone::Success),
                Some(PublicationStatus::Changed) => badge("Changed", BadgeTone::Accent),
                _ => badge("Draft", BadgeTone::Neutral),
            };
            let schedule_badge = states
                .get(&record.id)
                .map_or_default(|state| schedule::badge(&state.schedule));
            let record_icon = if is_media {
                media::thumbnail(
                    &record,
                    state.service.media_store().is_some_and(|store| {
                        store.preset_names().iter().any(|name| name == "thumb")
                    }),
                )
            } else {
                icon(Icon::File)
            };
            let _ = write!(rows, "<tr><td><div class='record-title-cell'><input type='checkbox' name='ids' value='{id}' aria-label='Select {label_html}'><a class='record-title' href='/admin/records/{id}/edit'><span class='record-icon'>{record_icon}</span><span><strong>{label_html}</strong><small>{id}</small></span></a></div></td><td>{status_badge}{schedule_badge}</td><td><span class='record-date'>{}</span></td><td><div class='record-actions'><a class='icon-button' href='/admin/records/{id}/edit' aria-label='Edit {label_html}' title='Edit record'>{}</a></div></td></tr>",
                escape_html(&display_timestamp(&record.updated_at)),
                icon(Icon::Edit)
            );
        }
        let _ = write!(content, "<form method='post' action='/admin/{record_type_html}/bulk' data-bulk-form>\
            <input type='hidden' name='csrf_token' value='{}'>\
            <div class='ui-bulk-bar' data-bulk-bar hidden>\
              <span class='badge badge--accent' data-bulk-count>0 selected</span>\
              <div class='ui-cluster u-gap-small'>\
                <button type='submit' name='action' value='publish' class='button button-secondary button-small'>Publish</button>\
                <button type='submit' name='action' value='unpublish' class='button button-secondary button-small'>Unpublish</button>\
                <button type='submit' name='action' value='delete' class='button button-secondary button-small' data-confirm='Delete selected records permanently? Referenced records will be skipped.'>Delete</button>\
              </div>\
            </div>",
            escape_html(&session.csrf_token),
        );
        content.push_str(&data_table(
            "record-table",
            &[
                "<label class='ui-bulk-select-all'><input type='checkbox' data-bulk-select-all aria-label='Select all records on this page'><span>Title</span></label>",
                "Status",
                "Last modified",
                "<span class='sr-only'>Actions</span>",
            ],
            &rows,
        ));
        content.push_str("</form>");
    }
    if total_unfiltered > 0 && total_pages > 1 {
        let page_url = |target: usize| {
            if is_media {
                format!(
                    "/admin/{record_type_html}?q={}&status={}&kind={}&view={}&sort={}&page={target}",
                    escape_html(search_q),
                    escape_html(status_filter),
                    escape_html(kind_filter),
                    escape_html(view_mode),
                    escape_html(sort_by),
                )
            } else {
                format!(
                    "/admin/{record_type_html}?q={}&status={}&sort={}&page={target}",
                    escape_html(search_q),
                    escape_html(status_filter),
                    escape_html(sort_by),
                )
            }
        };
        let prev = if current_page > 1 {
            format!(
                "<a class='button button-secondary' href='{}'>Previous</a>",
                page_url(current_page - 1)
            )
        } else {
            String::from(
                "<span class='button button-secondary' aria-disabled='true'>Previous</span>",
            )
        };
        let next = if current_page < total_pages {
            format!(
                "<a class='button button-secondary' href='{}'>Next</a>",
                page_url(current_page + 1)
            )
        } else {
            String::from("<span class='button button-secondary' aria-disabled='true'>Next</span>")
        };
        let _ = write!(content, "<nav class='list-pagination' aria-label='Pagination'>{prev}<span class='field-note'>Page {current_page} of {total_pages}</span>{next}</nav>"
        );
    }
    content.push_str("</section>");
    if is_media
        && state
            .service
            .can_perform(MEDIA_TYPE, &session.role, Action::Create)
            .await
    {
        content.push_str("</div>");
    }
    Html(admin_page(
        &state.registry,
        &session.role,
        &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
        Some(&record_type),
        &definition.name,
        &content,
        &session.csrf_token,
    ))
    .into_response()
}

#[derive(Deserialize)]
pub(super) struct DrawerFilterQuery {
    #[serde(default)]
    filter: Option<String>,
}

pub(super) async fn drawer_new_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Query(query): Query<DrawerFilterQuery>,
) -> Response {
    if editable_type(&state.registry, &record_type).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !state
        .service
        .can_perform(&record_type, &session.role, Action::Create)
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let prefill = query
        .filter
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(Value::is_object);
    drawer_form_response(
        &state,
        &record_type,
        prefill.as_ref(),
        None,
        &session.role,
        Some(&session.user_id),
        &session.csrf_token,
        &[],
        StatusCode::OK,
    )
    .await
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn drawer_create_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if !policy.scope_for(Action::Create).allows_any()
        || (form.intent == "publish" && !policy.scope_for(Action::Publish).allows_any())
    {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Insufficient permissions." })),
        )
            .into_response();
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Invalid CSRF token." })),
        )
            .into_response();
    }
    if editable_type(&state.registry, &record_type).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (raw_data, errors) = record_data(&state.registry, &record_type, &form.fields);
    let data = policy.preserve_unwritable_fields(&raw_data, None);
    if !errors.is_empty() {
        return drawer_form_response(
            &state,
            &record_type,
            Some(&data),
            None,
            &session.role,
            Some(&session.user_id),
            &session.csrf_token,
            &errors,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let actor = actor_name(&state, &session).await;
    let create_audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "create",
        &record_type,
        "",
        serde_json::json!({ "revision": 1 }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    let record = match state
        .service
        .create_draft_audited(
            &record_type,
            data.clone(),
            None,
            None,
            Some(session.user_id.clone()),
            &create_audit,
        )
        .await
    {
        Ok(record) => record,
        Err(error) => {
            if let Some(messages) = editor_error_messages(&error) {
                return drawer_form_response(
                    &state,
                    &record_type,
                    Some(&data),
                    None,
                    &session.role,
                    Some(&session.user_id),
                    &session.csrf_token,
                    &messages,
                    StatusCode::UNPROCESSABLE_ENTITY,
                )
                .await;
            }
            return internal_error(error);
        }
    };
    let status = if form.intent == "publish" {
        let publish_audit = match state.service.build_audit_event(
            Some(&session.user_id),
            &actor,
            "publish",
            &record_type,
            &record.id,
            serde_json::json!({ "revision": record.revision }),
        ) {
            Ok(event) => event,
            Err(error) => return internal_error(error),
        };
        if let Err(error) = state
            .service
            .publish_snapshot_audited(&record, &publish_audit)
            .await
        {
            if let Some(messages) = editor_error_messages(&error) {
                return drawer_form_response(
                    &state,
                    &record_type,
                    Some(&record.data),
                    Some(&record.id),
                    &session.role,
                    Some(&session.user_id),
                    &session.csrf_token,
                    &messages,
                    StatusCode::UNPROCESSABLE_ENTITY,
                )
                .await;
            }
            return internal_error(error);
        }
        "published"
    } else {
        "draft"
    };
    (
        StatusCode::CREATED,
        Json(serde_json::json!({
            "id": record.id,
            "label": state.service.record_label(&record),
            "status": status,
        })),
    )
        .into_response()
}

pub(super) async fn drawer_edit_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !record_is_readable(&state, &session, &record).await {
        return StatusCode::FORBIDDEN.into_response();
    }
    drawer_form_response(
        &state,
        &record.record_type,
        Some(&record.data),
        Some(&record.id),
        &session.role,
        Some(&session.user_id),
        &session.csrf_token,
        &[],
        StatusCode::OK,
    )
    .await
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn drawer_update_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Invalid CSRF token." })),
        )
            .into_response();
    }
    let existing = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let policy = state
        .service
        .resolve_policy(&existing.record_type, &session.role)
        .await;
    if !policy.allows_record(
        Action::Update,
        Some(&session.user_id),
        existing.created_by.as_deref(),
    ) || (form.intent == "publish"
        && !policy.allows_record(
            Action::Publish,
            Some(&session.user_id),
            existing.created_by.as_deref(),
        ))
    {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Insufficient permissions." })),
        )
            .into_response();
    }
    let (mut data, errors) = record_data(&state.registry, &existing.record_type, &form.fields);
    keep_stored_values(
        &state.registry,
        &existing.record_type,
        &mut data,
        &existing.data,
    );
    let data = policy.preserve_unwritable_fields(&data, Some(&existing.data));
    if !errors.is_empty() {
        return drawer_form_response(
            &state,
            &existing.record_type,
            Some(&data),
            Some(&existing.id),
            &session.role,
            Some(&session.user_id),
            &session.csrf_token,
            &errors,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let actor = actor_name(&state, &session).await;
    let update_audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "update",
        &existing.record_type,
        &id,
        serde_json::json!({ "revision": null }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    let record = match state
        .service
        .update_draft_audited(&id, data.clone(), None, &update_audit)
        .await
    {
        Ok(record) => record,
        Err(error) => {
            if let Some(messages) = editor_error_messages(&error) {
                return drawer_form_response(
                    &state,
                    &existing.record_type,
                    Some(&data),
                    Some(&existing.id),
                    &session.role,
                    Some(&session.user_id),
                    &session.csrf_token,
                    &messages,
                    StatusCode::UNPROCESSABLE_ENTITY,
                )
                .await;
            }
            return internal_error(error);
        }
    };
    let status = if form.intent == "publish" {
        let publish_audit = match state.service.build_audit_event(
            Some(&session.user_id),
            &actor,
            "publish",
            &existing.record_type,
            &record.id,
            serde_json::json!({ "revision": record.revision }),
        ) {
            Ok(event) => event,
            Err(error) => return internal_error(error),
        };
        if let Err(error) = state
            .service
            .publish_snapshot_audited(&record, &publish_audit)
            .await
        {
            if let Some(messages) = editor_error_messages(&error) {
                return drawer_form_response(
                    &state,
                    &existing.record_type,
                    Some(&record.data),
                    Some(&record.id),
                    &session.role,
                    Some(&session.user_id),
                    &session.csrf_token,
                    &messages,
                    StatusCode::UNPROCESSABLE_ENTITY,
                )
                .await;
            }
            return internal_error(error);
        }
        "published"
    } else {
        "draft"
    };
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "id": record.id,
            "label": state.service.record_label(&record),
            "status": status,
        })),
    )
        .into_response()
}

pub(super) async fn new_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
) -> Response {
    if editable_type(&state.registry, &record_type).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if record_type == MEDIA_TYPE {
        return Redirect::to("/admin/media").into_response();
    }
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if !policy.scope_for(Action::Create).allows_any() {
        return StatusCode::FORBIDDEN.into_response();
    }
    editor::editor_response_with_policy(
        &state,
        &session.role,
        &record_type,
        None,
        None,
        &session.csrf_token,
        &[],
        None,
        &policy,
        Some(&session.user_id),
    )
    .await
}

pub(super) async fn create_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if !policy.scope_for(Action::Create).allows_any()
        || (form.intent == "publish" && !policy.scope_for(Action::Publish).allows_any())
        || !csrf_valid(&form.csrf_token, &session.csrf_token)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (raw_data, input_errors) = record_data(&state.registry, &record_type, &form.fields);
    let data = policy.preserve_unwritable_fields(&raw_data, None);
    if !input_errors.is_empty() {
        return editor::editor_response_with_policy(
            &state,
            &session.role,
            &record_type,
            Some(&data),
            None,
            &session.csrf_token,
            &input_errors,
            None,
            &policy,
            Some(&session.user_id),
        )
        .await;
    }
    let actor = actor_name(&state, &session).await;
    let create_audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "create",
        &record_type,
        "",
        serde_json::json!({ "revision": 1 }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state
        .service
        .create_draft_audited(
            &record_type,
            data,
            None,
            None,
            Some(session.user_id.clone()),
            &create_audit,
        )
        .await
    {
        Ok(record) => finish_write(&state, &session, &record, &form.intent).await,
        Err(error) => {
            render_write_error(
                &state,
                &record_type,
                None,
                &form.fields,
                &session.role,
                &session.csrf_token,
                Some(&session.user_id),
                error,
            )
            .await
        }
    }
}

#[derive(Default, Deserialize)]
pub(super) struct EditLocaleQuery {
    pub(super) locale: Option<String>,
}

pub(super) async fn edit_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Query(query): Query<EditLocaleQuery>,
) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let access_policy = state
        .service
        .resolve_policy(&record.record_type, &session.role)
        .await;
    if !access_policy.allows_record(
        Action::Read,
        Some(&session.user_id),
        record.created_by.as_deref(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let completeness = match state.service.translation_completeness(&id).await {
        Ok(list) => list,
        Err(error) => return internal_error(error),
    };
    if let Some(locales) = state.service.locales() {
        let policy = state
            .registry
            .get_type(&record.record_type)
            .map_or_default(schema::RecordType::localisation_policy);
        if policy.mode != schema::localisation::LocalisationMode::Shared {
            let active = match query.locale.as_deref() {
                Some(loc) if locales.is_supported(loc) => loc.to_owned(),
                Some(_) => return StatusCode::BAD_REQUEST.into_response(),
                None => locales.default.clone(),
            };
            let is_default = active == locales.default;
            let (data, field_locales) = if is_default {
                (record.data, std::collections::BTreeMap::new())
            } else {
                match state
                    .service
                    .preview_record_view_localized(&id, Some(&active))
                    .await
                {
                    Ok(Some(resolved)) => (resolved.record.data, resolved.field_locales),
                    Ok(None) => (record.data, std::collections::BTreeMap::new()),
                    Err(error) => return internal_error(error),
                }
            };
            return editor::editor_response_with_policy(
                &state,
                &session.role,
                &record.record_type,
                Some(&data),
                Some(&record.id),
                &session.csrf_token,
                &[],
                Some(editor::EditorLocaleContext {
                    active_locale: active,
                    default_locale: locales.default.clone(),
                    is_default,
                    completeness,
                    field_locales,
                }),
                &access_policy,
                Some(&session.user_id),
            )
            .await;
        }
    }
    editor::editor_response_with_policy(
        &state,
        &session.role,
        &record.record_type,
        Some(&record.data),
        Some(&record.id),
        &session.csrf_token,
        &[],
        None,
        &access_policy,
        Some(&session.user_id),
    )
    .await
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn update_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Query(query): Query<EditLocaleQuery>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let current = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let access_policy = state
        .service
        .resolve_policy(&current.record_type, &session.role)
        .await;
    if !access_policy.allows_record(
        Action::Update,
        Some(&session.user_id),
        current.created_by.as_deref(),
    ) || (form.intent == "publish"
        && !access_policy.allows_record(
            Action::Publish,
            Some(&session.user_id),
            current.created_by.as_deref(),
        ))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (mut data, input_errors) = record_data(&state.registry, &current.record_type, &form.fields);
    keep_stored_values(
        &state.registry,
        &current.record_type,
        &mut data,
        &current.data,
    );
    let data = access_policy.preserve_unwritable_fields(&data, Some(&current.data));
    if !input_errors.is_empty() {
        return editor_response(
            &state,
            &current.record_type,
            Some(&data),
            Some(&id),
            &session.role,
            &session.csrf_token,
            &input_errors,
            Some(&session.user_id),
        )
        .await;
    }

    if let (Some(locales), Some(requested_locale)) =
        (state.service.locales(), query.locale.as_deref())
    {
        if requested_locale != locales.default && locales.is_supported(requested_locale) {
            if let Some(definition) = state.registry.get_type(&current.record_type) {
                let policy = definition.localisation_policy();
                if policy.mode != schema::localisation::LocalisationMode::Shared {
                    let payload = if policy.mode == schema::localisation::LocalisationMode::Fields {
                        let existing_overlay = state
                            .service
                            .get_translation(&id, requested_locale)
                            .await
                            .ok()
                            .flatten()
                            .and_then(|t| t.data.as_object().cloned())
                            .unwrap_or_default();
                        let baseline = state
                            .service
                            .preview_record_view_localized(&id, Some(requested_locale))
                            .await
                            .ok()
                            .flatten()
                            .and_then(|r| r.record.data.as_object().cloned())
                            .unwrap_or_default();
                        let mut overlay = serde_json::Map::new();
                        if let Some(submitted) = data.as_object() {
                            for (field_name, field_def) in &definition.fields {
                                // Translators keep the overlay value of fields they may not
                                // write, and cannot clear it.
                                if !field_def.is_localized()
                                    || !access_policy.is_field_writable(field_name)
                                {
                                    continue;
                                }
                                if let Some(val) = submitted.get(field_name) {
                                    let was_translated = existing_overlay.contains_key(field_name);
                                    let changed_from_baseline =
                                        baseline.get(field_name) != Some(val);
                                    if was_translated || changed_from_baseline {
                                        overlay.insert(field_name.clone(), val.clone());
                                    }
                                }
                            }
                        }
                        Value::Object(overlay)
                    } else {
                        data
                    };

                    return match state
                        .service
                        .save_translation_as(&id, requested_locale, payload, &access_policy)
                        .await
                    {
                        Ok(_) => {
                            let notice = if form.intent == "publish" {
                                if let Err(error) = state
                                    .service
                                    .publish_translation(&id, requested_locale)
                                    .await
                                {
                                    return render_write_error(
                                        &state,
                                        &current.record_type,
                                        Some(&id),
                                        &form.fields,
                                        &session.role,
                                        &session.csrf_token,
                                        Some(&session.user_id),
                                        error,
                                    )
                                    .await;
                                }
                                "published"
                            } else {
                                "saved"
                            };
                            Redirect::to(&format!(
                                "/admin/records/{id}/edit?locale={requested_locale}&notice={notice}"
                            ))
                            .into_response()
                        }
                        Err(error) => {
                            render_write_error(
                                &state,
                                &current.record_type,
                                Some(&id),
                                &form.fields,
                                &session.role,
                                &session.csrf_token,
                                Some(&session.user_id),
                                error,
                            )
                            .await
                        }
                    };
                }
            }
        }
    }

    let expected_revision = form
        .expected_revision
        .as_deref()
        .and_then(|raw| raw.trim().parse::<i64>().ok());
    let actor = actor_name(&state, &session).await;
    let audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "update",
        &current.record_type,
        &id,
        serde_json::json!({ "revision": null }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state
        .service
        .update_draft_audited(&id, data, expected_revision, &audit)
        .await
    {
        Ok(record) => finish_write(&state, &session, &record, &form.intent).await,
        Err(error) => {
            render_write_error(
                &state,
                &current.record_type,
                Some(&id),
                &form.fields,
                &session.role,
                &session.csrf_token,
                Some(&session.user_id),
                error,
            )
            .await
        }
    }
}

/// Saving from the editor keeps hidden and read-only values (ADR 0054).
pub(super) fn keep_stored_values(
    registry: &Registry,
    record_type: &str,
    data: &mut Value,
    stored: &Value,
) {
    let (Some(definition), Some(object)) = (registry.get_type(record_type), data.as_object_mut())
    else {
        return;
    };
    for (name, field) in &definition.fields {
        if field.keeps_stored_value_in_editor() {
            match stored.get(name) {
                Some(value) => object.insert(name.clone(), value.clone()),
                None => object.remove(name),
            };
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a distinct input of the write-error page; one shared call path"
)]
pub(super) async fn render_write_error(
    state: &AppState,
    record_type: &str,
    id: Option<&str>,
    fields: &HashMap<String, String>,
    role: &Role,
    csrf_token: &str,
    viewer: Option<&str>,
    error: ApplicationError,
) -> Response {
    let Some(messages) = editor_error_messages(&error) else {
        return internal_error(error);
    };
    let (mut preserved, _) = record_data(&state.registry, record_type, fields);
    if let Some(Ok(Some(current))) = match id {
        Some(id) => Some(state.service.preview(id).await),
        None => None,
    } {
        keep_stored_values(&state.registry, record_type, &mut preserved, &current.data);
    }
    editor_response(
        state,
        record_type,
        Some(&preserved),
        id,
        role,
        csrf_token,
        &messages,
        viewer,
    )
    .await
}

pub(super) fn editor_error_messages(error: &ApplicationError) -> Option<Vec<String>> {
    match error {
        ApplicationError::Validation(errors) => {
            Some(errors.iter().map(format_field_error).collect())
        }
        ApplicationError::InvalidRelation(message) => Some(vec![message.clone()]),
        ApplicationError::PublicationConflict | ApplicationError::RevisionConflict { .. } => {
            Some(vec![error.to_string()])
        }
        _ => None,
    }
}

pub(super) async fn preview_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !record_is_readable(&state, &session, &record).await {
        return StatusCode::FORBIDDEN.into_response();
    }
    let policy = state
        .service
        .resolve_policy(&record.record_type, &session.role)
        .await;
    let record = policy.filter_read_record(record);
    let mut response = render_template(&state, &record, RenderMode::Draft).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Publishes a just-saved draft when the form asked for it, then returns to
/// the editor with a notice for the completed action.
pub(super) async fn finish_write(
    state: &AppState,
    session: &AuthenticatedSession,
    record: &storage::Record,
    intent: &str,
) -> Response {
    let id = &record.id;
    if intent != "publish" {
        return Redirect::to(&format!("/admin/records/{id}/edit?notice=saved")).into_response();
    }
    let actor = actor_name(state, session).await;
    let publish_audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "publish",
        &record.record_type,
        id,
        serde_json::json!({ "revision": record.revision }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state
        .service
        .publish_snapshot_audited(record, &publish_audit)
        .await
    {
        Ok(()) => {
            Redirect::to(&format!("/admin/records/{id}/edit?notice=published")).into_response()
        }
        Err(error) => {
            let Some(messages) = editor_error_messages(&error) else {
                return internal_error(error);
            };
            let messages: Vec<String> = std::iter::once(
                "Your changes were saved as a draft but not published.".to_string(),
            )
            .chain(messages)
            .collect();
            match state.service.preview(id).await {
                Ok(Some(record)) => {
                    editor_response(
                        state,
                        &record.record_type,
                        Some(&record.data),
                        Some(id),
                        &session.role,
                        &session.csrf_token,
                        &messages,
                        Some(&session.user_id),
                    )
                    .await
                }
                Ok(None) => StatusCode::NOT_FOUND.into_response(),
                Err(error) => internal_error(error),
            }
        }
    }
}

/// Whether `session` may read `record` under its type policy, ownership included.
pub(super) async fn record_is_readable(
    state: &AppState,
    session: &AuthenticatedSession,
    record: &storage::Record,
) -> bool {
    state
        .service
        .resolve_policy(&record.record_type, &session.role)
        .await
        .allows_record(
            Action::Read,
            Some(&session.user_id),
            record.created_by.as_deref(),
        )
}
