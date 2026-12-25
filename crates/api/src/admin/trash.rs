//! Admin Trash (`/admin/settings/trash`): restore or permanently purge records
//! that were moved to the Trash (ADR 0083). Access follows each record type's
//! policy: restoring needs `update`, purging needs `delete`.

use super::{
    actor_name, csrf_valid,
    fields::display_timestamp,
    internal_error,
    media::percent_encode,
    ui::{
        action, admin_page, badge, data_table, escape_html, inline_form, notice, BadgeTone,
        ButtonVariant, Icon,
    },
    AppState, AuthenticatedSession,
};
use application::{Action, ApplicationError};
use axum::{
    extract::{Form, Path, Query},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    Extension,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt::Write as _;

pub(super) const TRASH_PATH: &str = "/admin/settings/trash";
const PAGE_SIZE: usize = 50;

#[derive(Deserialize)]
pub(super) struct TrashForm {
    csrf_token: String,
    /// Present only when the purge checkbox was ticked.
    confirm: Option<String>,
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let page = query
        .get("page")
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|page| *page >= 1)
        .unwrap_or(1);
    // One extra row tells us whether a next page exists.
    let items = match state
        .service
        .list_trash(None, PAGE_SIZE + 1, (page - 1) * PAGE_SIZE)
        .await
    {
        Ok(items) => items,
        Err(error) => return internal_error(error),
    };
    let has_next = items.len() > PAGE_SIZE;
    let repository = state.service.identity();

    let mut rows = String::new();
    for item in items.into_iter().take(PAGE_SIZE) {
        let record = &item.record;
        if !state
            .service
            .can_access_record(record, &session.role, Some(&session.user_id), Action::Read)
            .await
        {
            continue;
        }
        let can_restore = state
            .service
            .can_access_record(
                record,
                &session.role,
                Some(&session.user_id),
                Action::Update,
            )
            .await;
        let can_purge = state
            .service
            .can_access_record(
                record,
                &session.role,
                Some(&session.user_id),
                Action::Delete,
            )
            .await;
        let deleted_by = match &item.deleted_by {
            Some(user_id) => repository
                .get_user_by_id(user_id)
                .await
                .ok()
                .flatten()
                .map_or_else(|| user_id.clone(), |user| user.username),
            None => String::from("—"),
        };
        let mut actions = String::new();
        if can_restore {
            actions.push_str(&inline_form(
                &format!("{TRASH_PATH}/{}/restore", record.id),
                &session.csrf_token,
                "",
                &action(
                    ButtonVariant::Secondary,
                    "Restore",
                    Some(Icon::ArrowUp),
                    true,
                    "",
                    "",
                ),
            ));
        }
        if can_purge {
            actions.push_str(&inline_form(
                &format!("{TRASH_PATH}/{}/purge", record.id),
                &session.csrf_token,
                "<label class='field-note'><input type='checkbox' name='confirm' value='yes' required> This cannot be undone</label>",
                &action(ButtonVariant::Danger, "Delete permanently", Some(Icon::Trash), true, "", ""),
            ));
        }
        let _ = write!(rows, "<tr><td><strong>{title}</strong><div>{kind}</div></td><td class='ui-table__cell--mono'>{deleted}</td><td>{by}</td><td>{actions}</td></tr>",
            title = escape_html(&record_label(&record.data, &record.id)),
            kind = badge(&record.record_type, BadgeTone::Neutral),
            deleted = escape_html(&display_timestamp(&item.deleted_at)),
            by = escape_html(&deleted_by),
            actions = actions,
        );
    }

    let mut content = String::from(
        "<div class='page-header'><div class='page-heading'><h1>Trash</h1><p class='dashboard-subtitle'>Records moved to the Trash are hidden from the site, the API and search. Restore them as drafts, or delete them permanently.</p></div></div><div class='ui-stack u-gap-large'>",
    );
    if let Some(message) = query
        .get("notice")
        .filter(|message| !message.trim().is_empty())
    {
        content.push_str(&notice(message));
    }
    content.push_str("<section class='ui-box ui-box--flush'>");
    if rows.is_empty() {
        content.push_str(
            "<div class='ui-panel-body'><p class='field-note'>The Trash is empty.</p></div>",
        );
    } else {
        content.push_str(&data_table(
            "ui-table",
            &["Record", "Deleted", "Deleted by", "Actions"],
            &rows,
        ));
    }
    if page > 1 || has_next {
        let prev = if page > 1 {
            format!(
                "<a class='button button-secondary' href='{TRASH_PATH}?page={}'>Previous</a>",
                page - 1
            )
        } else {
            String::from(
                "<span class='button button-secondary' aria-disabled='true'>Previous</span>",
            )
        };
        let next = if has_next {
            format!(
                "<a class='button button-secondary' href='{TRASH_PATH}?page={}'>Next</a>",
                page + 1
            )
        } else {
            String::from("<span class='button button-secondary' aria-disabled='true'>Next</span>")
        };
        let _ = write!(content, "<nav class='list-pagination' aria-label='Pagination'>{prev}<span class='field-note'>Page {page}</span>{next}</nav>"
        );
    }
    content.push_str("</section></div>");

    Html(admin_page(
        &state.registry,
        &session.role,
        &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
        Some("/settings/trash"),
        "Trash",
        &content,
        &session.csrf_token,
    ))
    .into_response()
}

pub(super) async fn restore(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<TrashForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let trashed = match state.service.read_trashed(&id).await {
        Ok(Some(trashed)) => trashed,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !state
        .service
        .can_access_record(
            &trashed.record,
            &session.role,
            Some(&session.user_id),
            Action::Update,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let label = record_label(&trashed.record.data, &id);
    let message = match state.service.restore_record(&id).await {
        Ok(Some(record)) => {
            let actor = actor_name(&state, &session).await;
            state
                .service
                .record_audit(
                    Some(&session.user_id),
                    &actor,
                    "restore",
                    &record.record_type,
                    &id,
                    json!({}),
                )
                .await;
            format!("Restored “{label}” as a draft.")
        }
        Ok(None) => String::from("This record is no longer in the Trash."),
        // Slug or relation clashes are reported to the editor; the record stays in the Trash.
        Err(ApplicationError::Validation(errors)) => format!(
            "“{label}” was not restored: {}",
            errors
                .iter()
                .map(|error| error.message.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        ),
        Err(error) => return internal_error(error),
    };
    Redirect::to(&format!("{TRASH_PATH}?notice={}", percent_encode(&message))).into_response()
}

pub(super) async fn purge(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Form(form): Form<TrashForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let trashed = match state.service.read_trashed(&id).await {
        Ok(Some(trashed)) => trashed,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !state
        .service
        .can_access_record(
            &trashed.record,
            &session.role,
            Some(&session.user_id),
            Action::Delete,
        )
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if form.confirm.as_deref() != Some("yes") {
        return Redirect::to(&format!(
            "{TRASH_PATH}?notice={}",
            percent_encode("Tick the confirmation to delete permanently.")
        ))
        .into_response();
    }
    let label = record_label(&trashed.record.data, &id);
    match state.service.purge_record(&id).await {
        Ok(true) => {
            let actor = actor_name(&state, &session).await;
            state
                .service
                .record_audit(
                    Some(&session.user_id),
                    &actor,
                    "purge",
                    &trashed.record.record_type,
                    &id,
                    json!({}),
                )
                .await;
            Redirect::to(&format!(
                "{TRASH_PATH}?notice={}",
                percent_encode(&format!("Permanently deleted “{label}”."))
            ))
            .into_response()
        }
        Ok(false) => Redirect::to(TRASH_PATH).into_response(),
        Err(error) => internal_error(error),
    }
}

/// Human label for a record: its title, name or slug, falling back to the id.
fn record_label(data: &Value, id: &str) -> String {
    ["title", "name", "slug"]
        .iter()
        .find_map(|key| data.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map_or_else(|| id.to_owned(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::TRASH_PATH;
    use crate::admin::{auth_router, AdminCredentials, AppState};
    use crate::graphql::{MutationRoot, QueryRoot};
    use application::ContentService;
    use async_graphql::{EmptySubscription, Schema};
    use axum::{
        body::{to_bytes, Body},
        http::{header, Request, StatusCode},
        Router,
    };
    use schema::Registry;
    use serde_json::json;
    use std::{path::PathBuf, sync::Arc};
    use storage::{sqlite::SqliteRepository, Repository};
    use tower::ServiceExt;

    async fn send(
        router: &Router,
        request: Request<Body>,
    ) -> (StatusCode, axum::http::HeaderMap, String) {
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, headers, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn trashed_records_are_restored_or_purged_with_csrf_and_confirmation() {
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n      slug: {type: slug}\n",
            )
            .unwrap(),
        );
        let repository: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(ContentService::new(Arc::clone(&registry), repository));
        let password_hash = {
            use argon2::{
                password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
                Argon2,
            };
            Argon2::default()
                .hash_password(b"pw", &SaltString::generate(&mut OsRng))
                .unwrap()
                .to_string()
        };
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            Arc::clone(&service),
            registry,
            graphql_schema,
            None,
            Some(AdminCredentials {
                username: "admin".to_string(),
                password_hash,
            }),
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../themes/default/templates/record.html"),
            false,
        );
        let router = auth_router(state, false);
        let (_, headers, _) = send(
            &router,
            Request::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=admin&password=pw"))
                .unwrap(),
        )
        .await;
        let cookie = headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let get = |uri: &str| {
            Request::builder()
                .uri(uri)
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap()
        };
        let post = |uri: &str, body: String| {
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap()
        };

        let record = service
            .create_draft("articles", json!({"title": "Trash me", "slug": "trash-me"}))
            .await
            .unwrap();
        assert!(service
            .delete_draft_by(&record.id, Some("someone"))
            .await
            .unwrap());

        let (status, _, page) = send(&router, get(TRASH_PATH)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains("Trash me"));
        assert!(page.contains("someone"));
        let csrf = page
            .split_once("name='csrf_token' value='")
            .and_then(|(_, rest)| rest.split_once('\''))
            .unwrap()
            .0
            .to_string();

        let restore = format!("{TRASH_PATH}/{}/restore", record.id);
        let (status, _, _) = send(&router, post(&restore, "csrf_token=wrong".into())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, headers, _) =
            send(&router, post(&restore, format!("csrf_token={csrf}"))).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(headers[header::LOCATION]
            .to_str()
            .unwrap()
            .starts_with("/admin/settings/trash?notice="));
        assert!(service.preview(&record.id).await.unwrap().is_some());

        assert!(service.delete_draft(&record.id).await.unwrap());
        let purge = format!("{TRASH_PATH}/{}/purge", record.id);
        // Without the confirmation tick nothing is purged.
        let (status, _, _) = send(&router, post(&purge, format!("csrf_token={csrf}"))).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(service.read_trashed(&record.id).await.unwrap().is_some());
        let (status, _, _) = send(
            &router,
            post(&purge, format!("csrf_token={csrf}&confirm=yes")),
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(service.read_trashed(&record.id).await.unwrap().is_none());
    }
}
