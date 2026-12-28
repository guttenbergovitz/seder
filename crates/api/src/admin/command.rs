//! Command palette search.

use super::{
    editable_taxonomies, Action, AppState, AuthenticatedSession, Extension, HashMap, IntoResponse,
    Json, Query, Response, MEDIA_TYPE,
};

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn command_search(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let q = query.get("q").map_or_default(|s| s.trim().to_lowercase());
    let matches_q = |text: &str| q.is_empty() || text.to_lowercase().contains(&q);

    let mut workspace_items = Vec::new();
    let mut push_workspace = |title: &str, href: &str, meta: &str| {
        if matches_q(title) || matches_q(meta) {
            workspace_items.push(serde_json::json!({
                "title": title,
                "href": href,
                "meta": meta,
            }));
        }
    };
    push_workspace("Overview", "/admin/dashboard", "Dashboard");
    push_workspace("My account", "/admin/account", "Profile & tokens");
    if session.role.can_manage_users() {
        push_workspace("Users & access", "/admin/settings/users", "Settings");
        push_workspace("Audit log", "/admin/settings/audit", "Settings");
        push_workspace("Webhook deliveries", "/admin/settings/webhooks", "Settings");
        if !state.registry.sources.is_empty() {
            push_workspace("External sources", "/admin/settings/sources", "Settings");
        }
        push_workspace("Trash", "/admin/settings/trash", "Settings");
        push_workspace("Agent access (MCP)", "/admin/settings/mcp", "Settings");
        push_workspace("AI assistant", "/admin/settings/ai", "Settings");
    }
    push_workspace("Content schema", "/admin/settings/schema", "Settings");

    let mut type_items = Vec::new();
    for (key, def) in &state.registry.collections {
        // A type the role cannot read is not offered, not even its "New" entry.
        let read = state.service.resolve_policy(key, &session.role).await;
        if !read.scope_for(Action::Read).allows_any() {
            continue;
        }
        let kind = if key == MEDIA_TYPE {
            "Library"
        } else {
            "Collection"
        };
        if matches_q(&def.name) || matches_q(key) || matches_q(kind) {
            type_items.push(serde_json::json!({
                "title": def.name,
                "href": format!("/admin/{key}"),
                "meta": kind,
            }));
        }
        if key != MEDIA_TYPE
            && state
                .service
                .can_perform(key, &session.role, Action::Create)
                .await
        {
            let new_title = format!("New {}", def.singular_name);
            if matches_q(&new_title) || matches_q(&def.name) {
                type_items.push(serde_json::json!({
                    "title": new_title,
                    "href": format!("/admin/{key}/new"),
                    "meta": "Create",
                }));
            }
        }
    }
    for (key, def) in editable_taxonomies(&state.registry) {
        if matches_q(&def.name) || matches_q(key) || matches_q("Vocabulary") {
            type_items.push(serde_json::json!({
                "title": def.name,
                "href": format!("/admin/{key}"),
                "meta": "Vocabulary",
            }));
        }
    }
    for (key, def) in &state.registry.singletons {
        if matches_q(&def.name) || matches_q(key) || matches_q("Singleton") {
            type_items.push(serde_json::json!({
                "title": def.name,
                "href": format!("/admin/settings/content/{key}"),
                "meta": "Singleton",
            }));
        }
    }
    for (key, def) in state
        .registry
        .forms
        .iter()
        .filter(|(_, def)| super::forms_inbox::may_read_inbox(def, &session.role))
    {
        if matches_q(&def.name) || matches_q(key) || matches_q("Form") {
            type_items.push(serde_json::json!({
                "title": def.name,
                "href": format!("/admin/forms/{key}"),
                "meta": "Form inbox",
            }));
        }
    }

    let mut record_items = Vec::new();
    if q.is_empty() {
        for (key, def) in &state.registry.collections {
            let policy = state.service.resolve_policy(key, &session.role).await;
            if !policy.scope_for(Action::Read).allows_any() {
                continue;
            }
            if let Ok(records) = state.service.draft_records(key, 12, 0).await {
                for rec in records {
                    if !policy.allows_record(
                        Action::Read,
                        Some(&session.user_id),
                        rec.created_by.as_deref(),
                    ) {
                        continue;
                    }
                    let label = state.service.record_label(&rec);
                    record_items.push(serde_json::json!({
                        "title": label,
                        "href": format!("/admin/records/{}/edit", rec.id),
                        "meta": def.name,
                    }));
                    if record_items.len() >= 12 {
                        break;
                    }
                }
            }
            if record_items.len() >= 12 {
                break;
            }
        }
    } else if let Ok(hits) = state
        .service
        .search(&q, None, None, application::SearchScope::Draft, true, 12)
        .await
    {
        for hit in hits {
            let policy = state
                .service
                .resolve_policy(&hit.record_type, &session.role)
                .await;
            if !policy.scope_for(Action::Read).allows_any() {
                continue;
            }
            if policy.scope_for(Action::Read) == application::AccessScope::Own {
                let allowed = state
                    .service
                    .preview(&hit.id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|rec| {
                        policy.allows_record(
                            Action::Read,
                            Some(&session.user_id),
                            rec.created_by.as_deref(),
                        )
                    });
                if !allowed {
                    continue;
                }
            }
            let type_name = state
                .registry
                .get_type(&hit.record_type)
                .map_or(hit.record_type.as_str(), |def| def.name.as_str());
            let (href, meta) = match &hit.locale {
                Some(loc) => (
                    format!("/admin/records/{}/edit?locale={loc}", hit.id),
                    format!("{type_name} · {loc}"),
                ),
                None => (
                    format!("/admin/records/{}/edit", hit.id),
                    type_name.to_string(),
                ),
            };
            record_items.push(serde_json::json!({
                "title": hit.title,
                "href": href,
                "meta": meta,
            }));
        }
    }

    Json(serde_json::json!({
        "groups": [
            { "label": "Records", "items": record_items },
            { "label": "Content types", "items": type_items },
            { "label": "Workspace", "items": workspace_items },
        ]
    }))
    .into_response()
}
