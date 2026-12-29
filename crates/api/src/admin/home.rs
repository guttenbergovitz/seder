//! Health probes, the welcome page and the dashboard.

use super::{
    admin_page, badge, document, editable_taxonomies, escape_html, fields, header, icon,
    internal_error, theme_toggle, ui, Action, AppState, AuthenticatedSession, BadgeTone, Extension,
    HashMap, Html, Icon, IntoResponse, Json, PublicationStatus, Response, StatusCode, MEDIA_TYPE,
};
use std::fmt::Write as _;

pub(super) async fn health() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

pub(super) async fn ready(Extension(state): Extension<AppState>) -> Response {
    let version = env!("CARGO_PKG_VERSION");
    match state.service.identity().count_users().await {
        Ok(_) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({
                "status": "ready",
                "database": "ok",
                "version": version,
            })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({
                "status": "not_ready",
                "database": "error",
                "version": version,
            })),
        )
            .into_response(),
    }
}

pub(super) async fn welcome_page(
    Extension(state): Extension<AppState>,
    catalogue_enabled: bool,
) -> Html<String> {
    let version = env!("CARGO_PKG_VERSION");
    let collections_count = state
        .registry
        .collections
        .keys()
        .filter(|key| key.as_str() != MEDIA_TYPE)
        .count();
    let taxonomies_count = editable_taxonomies(&state.registry).count();
    let forms_count = state.registry.forms.len();
    let locales_value = match &state.registry.locales {
        Some(cfg) => cfg.supported.join(", "),
        None => "Default".to_string(),
    };

    let catalogue_link = if catalogue_enabled {
        format!(
            "<a class='button button-secondary' href='/design-system'>{}<span>Design system</span></a>",
            icon(Icon::Layers),
        )
    } else {
        String::new()
    };

    let instance_summary = ui::stat_grid(
        "Instance summary",
        &[
            ("Collections", collections_count.to_string(), None),
            ("Vocabularies", taxonomies_count.to_string(), None),
            ("Forms", forms_count.to_string(), None),
            ("Locales", locales_value, None),
        ],
    );

    let body = format!(
        "<div class='welcome-page'>\
          <header class='welcome-topbar'>\
            <a class='brand' href='/'><span class='brand-mark'><svg viewBox='0 0 128 128' fill='currentColor' aria-hidden='true'><path fill-rule='evenodd' d='M19 18Q29 31 49 31H85C99 31 106 48 106 64C106 93 88 111 64 111C27 111 11 69 36 48C22 46 25 35 19 18ZM60 47H53C43 47 36 55 36 65C36 81 49 93 66 93C83 93 93 82 93 67C93 55 85 47 73 47V69L66.5 62.5 60 69Z'/></svg></span><span class='brand-text'><strong>Seder</strong><small>A little order.</small></span></a>\
            <div class='ui-cluster u-gap-small'>\
              {}\
              {}\
            </div>\
          </header>\
          <main class='welcome-main ui-stack u-gap-large'>\
            <section class='welcome-hero ui-stack'>\
              <p class='eyebrow'>Headless content engine</p>\
              <h1>A little order in a world of content.</h1>\
              <p class='welcome-lead'>Your Seder instance is running. Open the editorial workspace to manage content, media, forms, and roles — or connect your consuming application directly via REST, GraphQL, or MCP.</p>\
              <div class='ui-cluster u-gap-small'>\
                <a class='button button-primary' href='/admin/dashboard'>{}<span>Open Admin</span></a>\
                <a class='button button-secondary' href='/graphql'>{}<span>GraphQL Playground</span></a>\
                {catalogue_link}\
              </div>\
            </section>\
            {instance_summary}\
            <section class='ui-grid ui-grid--three' aria-label='API endpoints'>\
              <article class='ui-box ui-stack u-gap-small'>\
                <div class='ui-cluster u-gap-small'>{}<h3>REST API</h3></div>\
                <p class='field-note'>Published delivery, full-text search, autocomplete, and public form submissions.</p>\
                <code class='welcome-endpoint'>GET /api/v1/content/{{type}}</code>\
              </article>\
              <article class='ui-box ui-stack u-gap-small'>\
                <div class='ui-cluster u-gap-small'>{}<h3>GraphQL</h3></div>\
                <p class='field-note'>Typed queries, relation filtering, inverse lookups, and authenticated mutations.</p>\
                <code class='welcome-endpoint'>POST /graphql</code>\
              </article>\
              <article class='ui-box ui-stack u-gap-small'>\
                <div class='ui-cluster u-gap-small'>{}<h3>Agent access (MCP)</h3></div>\
                <p class='field-note'>Native Streamable HTTP JSON-RPC 2.0 server with live dry-run schema validation.</p>\
                <code class='welcome-endpoint'>POST /mcp</code>\
              </article>\
            </section>\
            <footer class='welcome-footer'>\
              <span>Seder v{version}</span>\
              <a class='ui-link' href='/health'>Health check</a>\
              <a class='ui-link' href='/admin/login'>Sign in</a>\
            </footer>\
          </main>\
        </div>",
        badge(&format!("v{version}"), BadgeTone::Neutral),
        theme_toggle(),
        icon(Icon::Layout),
        icon(Icon::Code),
        icon(Icon::File),
        icon(Icon::Code),
        icon(Icon::Key),
    );
    Html(document("Welcome", &body))
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn dashboard(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    struct CollectionSummary<'a> {
        key: &'a str,
        name: &'a str,
        singular_name: &'a str,
        total: usize,
        published: usize,
    }

    let mut summaries: Vec<CollectionSummary<'_>> = Vec::new();
    let mut all_scope_keys: Vec<String> = Vec::new();
    let mut own_scope_keys: Vec<String> = Vec::new();
    let mut policies: HashMap<&str, application::TypePolicy> = HashMap::new();
    let mut readable_collections: Vec<(&str, &schema::RecordType)> = Vec::new();

    for (key, definition) in &state.registry.collections {
        if key == MEDIA_TYPE {
            continue;
        }
        let policy = state.service.resolve_policy(key, &session.role).await;
        match policy.scope_for(Action::Read) {
            application::AccessScope::All => {
                all_scope_keys.push(key.clone());
                policies.insert(key.as_str(), policy);
                readable_collections.push((key.as_str(), definition));
            }
            application::AccessScope::Own => {
                own_scope_keys.push(key.clone());
                policies.insert(key.as_str(), policy);
                readable_collections.push((key.as_str(), definition));
            }
            application::AccessScope::None => {}
        }
    }

    let mut stats_by_type = match state
        .service
        .collection_dashboard_stats(&all_scope_keys, None)
        .await
    {
        Ok(rows) => rows,
        Err(error) => return internal_error(error),
    };
    if !own_scope_keys.is_empty() {
        let own_stats = match state
            .service
            .collection_dashboard_stats(&own_scope_keys, Some(&session.user_id))
            .await
        {
            Ok(rows) => rows,
            Err(error) => return internal_error(error),
        };
        stats_by_type.extend(own_stats);
    }

    let mut total_entries = 0usize;
    let mut published_entries = 0usize;
    let mut pending_entries = 0usize;
    let mut scheduled_entries = 0usize;
    for (key, definition) in &readable_collections {
        let col = stats_by_type.get(*key).cloned().unwrap_or_default();
        total_entries += col.total;
        published_entries += col.published;
        pending_entries += col.pending;
        scheduled_entries += col.scheduled;
        summaries.push(CollectionSummary {
            key,
            name: definition.name.as_str(),
            singular_name: definition.singular_name.as_str(),
            total: col.total,
            published: col.published,
        });
    }

    let mut raw_pending = match state
        .service
        .recent_dashboard_records(&all_scope_keys, None, true, 8)
        .await
    {
        Ok(rows) => rows,
        Err(error) => return internal_error(error),
    };
    if !own_scope_keys.is_empty() {
        match state
            .service
            .recent_dashboard_records(&own_scope_keys, Some(&session.user_id), true, 8)
            .await
        {
            Ok(rows) => raw_pending.extend(rows),
            Err(error) => return internal_error(error),
        }
    }
    raw_pending.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    raw_pending.truncate(8);

    let mut raw_recent = match state
        .service
        .recent_dashboard_records(&all_scope_keys, None, false, 6)
        .await
    {
        Ok(rows) => rows,
        Err(error) => return internal_error(error),
    };
    if !own_scope_keys.is_empty() {
        match state
            .service
            .recent_dashboard_records(&own_scope_keys, Some(&session.user_id), false, 6)
            .await
        {
            Ok(rows) => raw_recent.extend(rows),
            Err(error) => return internal_error(error),
        }
    }
    raw_recent.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    raw_recent.truncate(6);

    let mut display_ids: Vec<String> = raw_pending
        .iter()
        .chain(raw_recent.iter())
        .map(|rec| rec.id.clone())
        .collect();
    display_ids.sort();
    display_ids.dedup();
    let pub_map = if display_ids.is_empty() {
        HashMap::new()
    } else {
        match state.service.publication(&display_ids).await {
            Ok(map) => map,
            Err(error) => return internal_error(error),
        }
    };

    let map_display =
        |rows: Vec<storage::Record>| -> Vec<(storage::Record, String, PublicationStatus)> {
            rows.into_iter()
                .filter_map(|rec| {
                    let policy = policies.get(rec.record_type.as_str())?;
                    let type_name = state
                        .registry
                        .collections
                        .get(&rec.record_type)
                        .map_or_else(|| rec.record_type.clone(), |def| def.name.clone());
                    let status = pub_map
                        .get(&rec.id)
                        .map_or(PublicationStatus::Draft, |p| p.status);
                    Some((policy.filter_read_record(rec), type_name, status))
                })
                .collect()
        };
    let pending_items = map_display(raw_pending);
    let recent_items = map_display(raw_recent);

    let subtitle = if total_entries == 0 {
        String::from("No entries yet. Create your first document to begin.")
    } else if pending_entries == 0 {
        format!("{published_entries} published · everything up to date")
    } else {
        format!("{pending_entries} pending publication · {published_entries} published")
    };

    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><h1>Overview</h1><p class='dashboard-subtitle'>{}</p></div><div class='page-actions'>",
        escape_html(&subtitle),
    );
    if let Some(primary) = summaries.first() {
        if state
            .service
            .can_perform(primary.key, &session.role, Action::Create)
            .await
        {
            let _ = write!(
                content,
                "<a class='button button-primary' href='/admin/{}/new'>{}<span>New {}</span></a>",
                escape_html(primary.key),
                icon(Icon::Plus),
                escape_html(primary.singular_name),
            );
        }
    }
    content.push_str("</div></div>");

    // Quiet, typographic editorial KPI strip using the shared UI library primitive.
    content.push_str(&ui::stat_grid(
        "Workspace summary",
        &[
            ("Total entries", total_entries.to_string(), None),
            ("Published", published_entries.to_string(), None),
            ("Drafts & changes", pending_entries.to_string(), None),
            ("Scheduled", scheduled_entries.to_string(), None),
        ],
    ));

    let mut draft_rows = String::new();
    for (rec, type_name, status) in pending_items.into_iter().take(8) {
        let label = escape_html(&state.service.record_label(&rec));
        let id = escape_html(&rec.id);
        let status_badge = match status {
            PublicationStatus::Changed => badge("Changed", BadgeTone::Accent),
            _ => badge("Draft", BadgeTone::Neutral),
        };
        let _ = write!(draft_rows, "<li class='dashboard-entry-row'><a class='dashboard-entry-link' href='/admin/records/{id}/edit'><strong>{label}</strong><small>{}</small></a><div class='dashboard-entry-meta'>{status_badge}<span class='dashboard-time'>{}</span></div></li>",
            escape_html(&type_name),
            escape_html(&fields::display_timestamp(&rec.updated_at)),
        );
    }

    let mut recent_rows = String::new();
    for (rec, type_name, status) in recent_items.into_iter().take(6) {
        let label = escape_html(&state.service.record_label(&rec));
        let id = escape_html(&rec.id);
        let status_badge = match status {
            PublicationStatus::Published => badge("Published", BadgeTone::Success),
            PublicationStatus::Changed => badge("Changed", BadgeTone::Accent),
            PublicationStatus::Draft => badge("Draft", BadgeTone::Neutral),
        };
        let _ = write!(recent_rows, "<li class='dashboard-entry-row'><a class='dashboard-entry-link' href='/admin/records/{id}/edit'><strong>{label}</strong><small>{}</small></a><div class='dashboard-entry-meta'>{status_badge}<span class='dashboard-time'>{}</span></div></li>",
            escape_html(&type_name),
            escape_html(&fields::display_timestamp(&rec.updated_at)),
        );
    }

    content.push_str("<div class='dashboard-workbench'><div class='dashboard-main ui-stack'>");
    content.push_str(&super::users::expiring_token_notices(&state, &session).await);
    content.push_str(&super::sources::dashboard_notices(&state, &session).await);
    content.push_str("<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>Needs attention</h2><span class='field-note'>Drafts &amp; unpublished edits</span></div>");
    if draft_rows.is_empty() {
        content.push_str(
            "<p class='field-note'>All collection entries are published and up to date.</p>",
        );
    } else {
        let _ = write!(
            content,
            "<ul class='dashboard-entry-list'>{draft_rows}</ul>"
        );
    }
    content.push_str("</section>");

    content.push_str("<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>Recently updated</h2></div>");
    if recent_rows.is_empty() {
        content.push_str("<p class='field-note'>No entries created yet.</p>");
    } else {
        let _ = write!(
            content,
            "<ul class='dashboard-entry-list'>{recent_rows}</ul>"
        );
    }
    content.push_str("</section></div>");

    // Secondary editorial column: compact collection index + recent audit log.
    content.push_str("<div class='dashboard-aside ui-stack'>");
    if !summaries.is_empty() {
        content.push_str("<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>Collections</h2></div><ul class='dashboard-type-list'>");
        for item in &summaries {
            let create_link = if state
                .service
                .can_perform(item.key, &session.role, Action::Create)
                .await
            {
                format!(
                    "<a class='nav-pane__icon-btn' href='/admin/{}/new' aria-label='New {}' title='New {}'>{}</a>",
                    escape_html(item.key),
                    escape_html(item.singular_name),
                    escape_html(item.singular_name),
                    icon(Icon::Plus),
                )
            } else {
                String::new()
            };
            let _ = write!(content, "<li class='dashboard-type-row'><a class='dashboard-type-row__link' href='/admin/{}'><strong>{}</strong><span class='dashboard-type-row__counts'>{} / {} published</span></a>{create_link}</li>",
                escape_html(item.key),
                escape_html(item.name),
                item.published,
                item.total,
            );
        }
        content.push_str("</ul></section>");
    }

    let vocabularies: Vec<_> = editable_taxonomies(&state.registry).collect();
    if !vocabularies.is_empty() {
        content.push_str("<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>Vocabularies</h2></div><ul class='dashboard-type-list'>");
        for (key, definition) in vocabularies {
            let create_link = if state
                .service
                .can_perform(key, &session.role, Action::Create)
                .await
            {
                format!(
                    "<a class='nav-pane__icon-btn' href='/admin/{}/new' aria-label='New {}' title='New {}'>{}</a>",
                    escape_html(key),
                    escape_html(&definition.singular_name),
                    escape_html(&definition.singular_name),
                    icon(Icon::Plus),
                )
            } else {
                String::new()
            };
            let _ = write!(content, "<li class='dashboard-type-row'><a class='dashboard-type-row__link' href='/admin/{}'><strong>{}</strong><span class='dashboard-type-row__counts'>{}</span></a>{create_link}</li>",
                escape_html(key),
                escape_html(&definition.name),
                escape_html(&definition.singular_name),
            );
        }
        content.push_str("</ul></section>");
    }

    if session.role.can_manage_users() {
        content.push_str("<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>Recent activity</h2><a class='dashboard-panel__more' href='/admin/settings/audit'>View all →</a></div>");
        if let Ok(events) = state.service.list_audit_events(8, 0).await {
            if events.is_empty() {
                content.push_str("<p class='field-note'>No recent audit events.</p>");
            } else {
                let mut audit_rows = String::new();
                for event in &events {
                    let _ = write!(audit_rows, "<li class='dashboard-activity-row'><div class='dashboard-activity-row__top'><strong>{}</strong>{}</div><code class='dashboard-activity-row__resource'>{}/{}</code></li>",
                        escape_html(&event.actor_username),
                        badge(&event.action, BadgeTone::Neutral),
                        escape_html(&event.resource_type),
                        escape_html(&event.resource_id[..event.resource_id.len().min(8)]),
                    );
                }
                let _ = write!(
                    content,
                    "<ul class='dashboard-activity-list'>{audit_rows}</ul>"
                );
            }
        }
        content.push_str("</section>");
    }
    content.push_str("</div></div>");

    Html(admin_page(
        &state.registry,
        &session.role,
        &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
        Some("dashboard"),
        "Overview",
        &content,
        &session.csrf_token,
    ))
    .into_response()
}
