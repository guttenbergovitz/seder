use super::{
    editable_type, editor_field_error,
    fields::render_editor_field_with_readonly,
    internal_error, media, render_publish_panel, schedule, seo,
    ui::{
        self, action, admin_page, document, escape_html, icon, icon_action, validation_alert,
        ButtonVariant, Icon,
    },
    AppState, RICH_TEXT_ASSET,
};
use application::{
    ApplicationError, LocaleCompleteness, Publication, PublicationStatus, RecordRevision, Role,
    TypePolicy,
};
use axum::{
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
};
use schema::{
    BlockVariant, Field, FieldMap, FieldPlacement, Registry, MEDIA_FILE_FIELDS, MEDIA_TYPE,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

pub(super) struct EditorLocaleContext {
    pub(super) active_locale: String,
    pub(super) default_locale: String,
    pub(super) is_default: bool,
    pub(super) completeness: Vec<LocaleCompleteness>,
    pub(super) field_locales: BTreeMap<String, String>,
}

/// Renders the editor for `role`: hidden and read-only rules apply to every
/// error and re-render path, not only to the first render.
#[expect(
    clippy::too_many_arguments,
    reason = "editor page inputs are distinct request-scoped values"
)]
pub(super) async fn editor_response(
    state: &AppState,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    role: &Role,
    csrf_token: &str,
    errors: &[String],
    viewer: Option<&str>,
) -> Response {
    let policy = state.service.resolve_policy(record_type, role).await;
    editor_response_inner(
        state,
        role,
        record_type,
        data,
        record_id,
        csrf_token,
        errors,
        None,
        None,
        &policy,
        viewer,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "editor page inputs are distinct request-scoped values"
)]
pub(super) async fn editor_response_with_policy(
    state: &AppState,
    role: &Role,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    csrf_token: &str,
    errors: &[String],
    locale_ctx: Option<EditorLocaleContext>,
    policy: &TypePolicy,
    viewer: Option<&str>,
) -> Response {
    editor_response_inner(
        state,
        role,
        record_type,
        data,
        record_id,
        csrf_token,
        errors,
        None,
        locale_ctx,
        policy,
        viewer,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "editor page inputs are distinct request-scoped values"
)]
pub(super) async fn editor_response_with_schedule(
    state: &AppState,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    role: &Role,
    csrf_token: &str,
    errors: &[String],
    schedule_feedback: Option<&schedule::Feedback<'_>>,
    viewer: Option<&str>,
) -> Response {
    let policy = state.service.resolve_policy(record_type, role).await;
    editor_response_inner(
        state,
        role,
        record_type,
        data,
        record_id,
        csrf_token,
        errors,
        schedule_feedback,
        None,
        &policy,
        viewer,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "editor page inputs are distinct request-scoped values"
)]
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn editor_response_inner(
    state: &AppState,
    role: &Role,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    csrf_token: &str,
    errors: &[String],
    schedule_feedback: Option<&schedule::Feedback<'_>>,
    locale_ctx: Option<EditorLocaleContext>,
    policy: &TypePolicy,
    viewer: Option<&str>,
) -> Response {
    let mut datalists = match relation_datalists(state, role, viewer, record_type).await {
        Ok(datalists) => datalists,
        Err(error) => return internal_error(error),
    };
    let data = data.map(|data| policy.filter_read_data(data));
    let data = data.as_ref();
    match reference_data(state, record_type, data, role, viewer).await {
        Ok(html) => datalists.push_str(&html),
        Err(error) => return internal_error(error),
    }
    let mut publication = None;
    let mut revisions: Vec<RecordRevision> = Vec::new();
    let mut current_revision: Option<i64> = None;
    if let Some(id) = record_id {
        match state.service.publication(&[id.to_string()]).await {
            Ok(mut states) => publication = states.remove(id),
            Err(error) => return internal_error(error),
        }
        match state.service.preview(id).await {
            Ok(Some(mut record)) => {
                current_revision = Some(record.revision);
                record = policy.filter_read_record(record);
                let view = state
                    .service
                    .resolve_with_publication(record, publication.as_ref());
                datalists.push_str(&api_preview_dialog(&view));
            }
            Ok(None) => {}
            Err(error) => return internal_error(error),
        }
        if let Ok(list) = state.service.list_revisions(id).await {
            revisions = list
                .into_iter()
                .map(|mut revision| {
                    revision.data = policy.filter_read_data(&revision.data);
                    revision
                })
                .collect();
        }
    }
    let mut used_in = Vec::new();
    if let Some(id) = record_id {
        if shows_usage(&state.registry, record_type) {
            let referencing = state
                .service
                .referencing_records(record_type, id)
                .await
                .unwrap_or_default();
            // Only the referencing records this role may read are listed, with their visible fields.
            for (record, field_path) in referencing {
                if state
                    .service
                    .can_access_record(&record, role, viewer, application::Action::Read)
                    .await
                {
                    let policy = state
                        .service
                        .resolve_policy(&record.record_type, role)
                        .await;
                    used_in.push((policy.filter_read_record(record), field_path));
                }
            }
        }
    }
    let mut former_slugs = Vec::new();
    if let Some(id) = record_id {
        former_slugs = match state.service.record_former_slugs(id).await {
            Ok(former) => former,
            Err(error) => return internal_error(error),
        };
        former_slugs.retain(|former| policy.field_access(&former.field).is_readable());
    }
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let has_consumer_preview = state
        .registry
        .get_type(record_type)
        .is_some_and(|def| state.preview.has_consumer_url(def.preview_url.as_deref()));
    let review = match record_id {
        Some(id) => super::review::review_view(state, record_type, id, policy, viewer).await,
        None => None,
    };
    let (ai_settings, _) = state.service.ai_settings().await;
    let ai_enabled = ai_settings.is_enabled();
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Html(render_editor_with_policy(
            &state.registry,
            role,
            &super::ui::readable_types(&state.service, &state.registry, role).await,
            record_type,
            data,
            record_id.map(|id| EditorRecord {
                id,
                current_revision,
                revisions: &revisions,
                publication: publication.as_ref(),
                schedule_feedback,
                locale: locale_ctx.as_ref(),
                has_consumer_preview,
                used_in: &used_in,
                former_slugs: &former_slugs,
                review: review.as_ref(),
            }),
            csrf_token,
            errors,
            &datalists,
            policy,
            ai_enabled,
            state
                .service
                .media_store()
                .and_then(|store| store.public_base()),
        )),
    )
        .into_response()
}

/// The saved draft as GraphQL `getDocument` returns it once published.
pub(super) fn api_preview_dialog(view: &application::ResolvedRecord) -> String {
    let record = &view.record;
    // Mirrors `graphql::Document`, whose fields async-graphql names in camelCase.
    let response = serde_json::json!({"data": {"getDocument": {
        "id": record.id,
        "type": record.record_type,
        "data": record.data,
        "derivedFields": view.derived_fields,
        "seoOverriddenFields": view.seo_overridden_fields,
        "createdAt": record.created_at,
        "updatedAt": record.updated_at,
        "locale": record.locale,
        "baseId": record.base_id,
    }}});
    let query = format!(
        "query {{\n  getDocument(id: {}) {{\n    id type data derivedFields seoOverriddenFields createdAt updatedAt locale baseId\n  }}\n}}",
        Value::from(record.id.as_str())
    );
    let body = format!(
        "<div class='json-dialog__header'><div><h2 id='api-preview-heading'>Draft preview</h2><p class='field-note'>GraphQL response for the last saved draft.</p></div>{}</div><div class='json-dialog__tools'><span class='ui-cluster u-gap-small'>{} API response</span><div class='json-dialog__actions'>{}{}{}</div></div><details class='json-query'><summary>GraphQL query</summary><pre>{}</pre></details>{}<div class='json-dialog__footer'><a class='ui-link' href='/admin/records/{}/preview' target='_blank' rel='noopener'>Open draft page (new tab)</a></div><script type='application/json' data-json-source>{}</script>",
        icon_action(Icon::Close, "Close preview", "", " data-close-dialog autofocus"),
        icon(Icon::Code),
        action(ButtonVariant::Secondary, "Collapse all", None, false, " button-small", " data-json-fold='close'"),
        action(ButtonVariant::Secondary, "Expand all", None, false, " button-small", " data-json-fold='open'"),
        action(ButtonVariant::Secondary, "Copy JSON", None, false, " button-small", " data-json-copy"),
        escape_html(&query),
        ui::json_tree(&response, 6),
        escape_html(&record.id),
        response.to_string().replace('<', "\\u003c")
    );
    ui::dialog(
        "api-preview",
        " json-dialog",
        "api-preview-heading",
        "",
        &body,
    )
}

#[derive(Clone, Copy)]
pub(super) struct ReferenceSource<'a> {
    pub(super) target: &'a str,
    pub(super) filter: Option<&'a Map<String, Value>>,
}

impl<'a> ReferenceSource<'a> {
    pub(super) fn plain(target: &'a str) -> Self {
        Self {
            target,
            filter: None,
        }
    }

    pub(super) fn from_relation(target: &'a str, filter: &'a Map<String, Value>) -> Self {
        Self {
            target,
            filter: (!filter.is_empty()).then_some(filter),
        }
    }

    pub(super) fn filter_json(self) -> Option<String> {
        self.filter
            .map(|filter| Value::Object(filter.clone()).to_string())
    }

    pub(super) fn datalist_id(self) -> String {
        match self.filter_json() {
            Some(filter) => relation_datalist_id(&format!("{}\n{filter}", self.target)),
            None => relation_datalist_id(self.target),
        }
    }
}

/// What the page's scripts need to show references by name: the label of every referenced
/// record, and for rich text and menus the details of the records, the names of their types
/// and the languages, the default one first.
async fn reference_data(
    state: &AppState,
    record_type: &str,
    data: Option<&Value>,
    role: &Role,
    viewer: Option<&str>,
) -> Result<String, ApplicationError> {
    // Escape `<` so record text cannot close the script element.
    let script = |attribute: &str, value: &Value| {
        let json = value.to_string().replace('<', "\\u003c");
        format!("<script type='application/json' {attribute}>{json}</script>")
    };
    let mut html = String::new();
    let mut references = HashMap::new();
    if let Some(data) = data {
        references = state
            .service
            .readable_references(record_type, data, role, viewer)
            .await?;
    }
    if !references.is_empty() {
        let labels: Map<String, Value> = references
            .iter()
            .map(|(id, option)| (id.clone(), option.label.clone().into()))
            .collect();
        html.push_str(&script("data-reference-labels", &labels.into()));
    }
    let mut types = BTreeSet::new();
    if let Some(definition) = editable_type(&state.registry, record_type) {
        collect_card_types(&definition.fields, &mut types);
    }
    if !types.is_empty() {
        let names: Map<String, Value> = types
            .into_iter()
            .filter_map(|key| Some((key, state.registry.get_type(key)?)))
            .map(|(key, definition)| (key.to_string(), definition.singular_name.clone().into()))
            .collect();
        let ids: Vec<String> = references.keys().cloned().collect();
        let publication = state.service.publication(&ids).await?;
        let records: Map<String, Value> = references
            .iter()
            .map(|(id, option)| {
                let details = super::lookups::option_json(option, publication.get(id));
                (id.clone(), details)
            })
            .collect();
        let locales: Vec<Value> = state
            .registry
            .locales
            .iter()
            .flat_map(|locales| {
                let others = locales
                    .supported
                    .iter()
                    .filter(|code| **code != locales.default);
                std::iter::once(&locales.default).chain(others).map(|code| {
                    serde_json::json!({"code": code, "fallbacks": locales.fallback_chain(code)})
                })
            })
            .collect();
        html.push_str(&script(
            "data-record-cards",
            &serde_json::json!({"types": names, "records": records, "locales": locales}),
        ));
    }
    Ok(html)
}

/// Record types that rich text and menus anywhere in `fields` accept.
fn collect_card_types<'a>(fields: &'a FieldMap, types: &mut BTreeSet<&'a str>) {
    for field in fields.values() {
        match field {
            Field::Richtext { records, .. }
            | Field::Menu(schema::menu::MenuField { records, .. }) => {
                types.extend(records.iter().map(String::as_str));
            }
            Field::Collection { fields, .. } => collect_card_types(fields, types),
            Field::Block { blocks, .. } => {
                for variant in blocks.values() {
                    if let BlockVariant::Inline { fields } = variant {
                        collect_card_types(fields, types);
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn collect_relation_targets<'a>(
    fields: &'a FieldMap,
    targets: &mut BTreeMap<String, ReferenceSource<'a>>,
) {
    for field in fields.values() {
        match field {
            Field::Relation { to, filter, .. } => {
                let source = ReferenceSource::from_relation(to, filter);
                targets.insert(source.datalist_id(), source);
            }
            Field::Collection { fields, .. } => collect_relation_targets(fields, targets),
            Field::Block { blocks, .. } => {
                for variant in blocks.values() {
                    match variant {
                        BlockVariant::Inline { fields } => {
                            collect_relation_targets(fields, targets);
                        }
                        BlockVariant::Reference { component } => {
                            let source = ReferenceSource::plain(component);
                            targets.insert(source.datalist_id(), source);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn relation_datalist_id(target: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut id = String::from("relation-options-");
    id.extend(target.bytes().flat_map(|byte| {
        [
            char::from(HEX[usize::from(byte >> 4)]),
            char::from(HEX[usize::from(byte & 15)]),
        ]
    }));
    id
}

/// Options for relation fields. Only records the caller may read are listed, so a datalist never
/// reveals a record the editor could not open.
pub(super) async fn relation_datalists(
    state: &AppState,
    role: &Role,
    actor_id: Option<&str>,
    record_type: &str,
) -> Result<String, ApplicationError> {
    let mut targets = BTreeMap::new();
    if let Some(definition) = editable_type(&state.registry, record_type) {
        collect_relation_targets(&definition.fields, &mut targets);
    }
    let mut html = String::new();
    for (id, source) in targets {
        let target = super::picker_record_type(source.target);
        let _ = write!(html, "<datalist id='{id}'>");
        let empty = Map::new();
        for option in state
            .service
            .readable_record_options(
                target,
                role,
                actor_id,
                "",
                100,
                source.filter.unwrap_or(&empty),
            )
            .await?
        {
            let _ = write!(
                html,
                "<option value='{}'>{}</option>",
                escape_html(&option.id),
                escape_html(&option.label)
            );
        }
        html.push_str("</datalist>");
    }
    Ok(html)
}

pub(super) struct EditorRecord<'a> {
    pub(super) id: &'a str,
    pub(super) current_revision: Option<i64>,
    pub(super) revisions: &'a [RecordRevision],
    pub(super) publication: Option<&'a Publication>,
    pub(super) schedule_feedback: Option<&'a schedule::Feedback<'a>>,
    pub(super) locale: Option<&'a EditorLocaleContext>,
    pub(super) has_consumer_preview: bool,
    pub(super) used_in: &'a [(storage::Record, String)],
    pub(super) former_slugs: &'a [storage::FormerSlug],
    pub(super) review: Option<&'a super::review::ReviewView>,
}

/// Whether a record's page lists the drafts that use it. Items of a source are included, so
/// that a notice about a withdrawn one leads to the places to correct.
fn shows_usage(registry: &Registry, record_type: &str) -> bool {
    record_type == MEDIA_TYPE
        || registry.components.contains_key(record_type)
        || source_of(registry, record_type).is_some()
}

fn source_of<'a>(registry: &'a Registry, record_type: &str) -> Option<&'a str> {
    registry
        .sources
        .iter()
        .find(|(_, source)| source.record_type == record_type)
        .map(|(name, _)| name.as_str())
}

#[cfg(test)]
pub(super) fn render_editor(
    registry: &Registry,
    record_type: &str,
    data: Option<&Value>,
    record: Option<EditorRecord<'_>>,
    csrf_token: &str,
    errors: &[String],
    relation_datalists: &str,
) -> String {
    // The administrator reads every collection and every field.
    let readable = registry.collections.keys().cloned().collect();
    render_editor_with_policy(
        registry,
        &Role::Admin,
        &readable,
        record_type,
        data,
        record,
        csrf_token,
        errors,
        relation_datalists,
        &TypePolicy::full_access(),
        false,
        None,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "editor page inputs are distinct request-scoped values"
)]
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) fn render_editor_with_policy(
    registry: &Registry,
    role: &Role,
    readable: &std::collections::HashSet<String>,
    record_type: &str,
    data: Option<&Value>,
    record: Option<EditorRecord<'_>>,
    csrf_token: &str,
    errors: &[String],
    relation_datalists: &str,
    policy: &TypePolicy,
    ai_enabled: bool,
    public_base: Option<&str>,
) -> String {
    let record_id = record.as_ref().map(|record| record.id);
    let current_revision = record.as_ref().and_then(|record| record.current_revision);
    let revisions = record.as_ref().map_or(&[][..], |record| record.revisions);
    let used_in = record.as_ref().map_or(&[][..], |record| record.used_in);
    let former_slugs = record
        .as_ref()
        .map_or(&[][..], |record| record.former_slugs);
    let publication = record.as_ref().and_then(|record| record.publication);
    let locale_ctx = record.as_ref().and_then(|record| record.locale);
    let has_consumer_preview = record
        .as_ref()
        .is_some_and(|record| record.has_consumer_preview);
    let review = record.as_ref().and_then(|record| record.review);
    let schedule_feedback = record.and_then(|record| record.schedule_feedback);
    let Some(definition) = editable_type(registry, record_type) else {
        return document(
            "Unknown collection",
            "<main class='login-page'><section class='login-card'><h1>Unknown collection</h1><p>This content type is not present in the registry.</p></section></main>",
        );
    };
    let collection_name = escape_html(&definition.name);
    let record_type_html = escape_html(record_type);
    let title = if record_id.is_some() {
        data.and_then(|data| schema::label::record_label(definition, data))
            .unwrap_or_else(|| format!("Edit {}", definition.singular_name))
    } else {
        format!("New {}", definition.singular_name)
    };
    let back_path = if registry.singletons.contains_key(record_type) {
        "/admin/settings/schema".to_string()
    } else {
        format!("/admin/{record_type_html}")
    };
    let mut content = format!(
        "<a class='back-link' href='{back_path}'>{} {collection_name}</a><div class='page-header'><div class='page-heading'><h1>{}</h1></div><div class='page-actions'>",
        icon(Icon::ArrowLeft),
        escape_html(&title),
    );
    if let Some(id) = record_id {
        content.insert_str(
            0,
            &format!(
                "<span hidden data-nav-current-record data-record-type='{record_type_html}' data-record-id='{}'></span>",
                escape_html(id),
            ),
        );
        let _ = write!(content, "{}<noscript><a class='button button-secondary' href='/admin/records/{}/preview'>Open draft page</a></noscript>",
            action(ButtonVariant::Secondary, "Preview", Some(Icon::Eye), false, "", " data-editor-preview data-open-dialog='api-preview' aria-haspopup='dialog' hidden"),
            escape_html(id),
        );
        if has_consumer_preview {
            let locale_qs = locale_ctx
                .filter(|ctx| !ctx.is_default)
                .map_or_default(|ctx| format!("?locale={}", escape_html(&ctx.active_locale)));
            let _ = write!(content, "<a class='button button-secondary' href='/admin/records/{}/consumer-preview{locale_qs}' target='_blank' rel='noopener'>{}<span>Live preview ↗</span></a>",
                escape_html(id),
                icon(Icon::Eye),
            );
        }
        let can_duplicate = record_type != MEDIA_TYPE
            && !registry.singletons.contains_key(record_type)
            && policy.scope_for(application::Action::Create) != application::AccessScope::None;
        if can_duplicate {
            let _ = write!(content, "<form method='post' action='/admin/records/{}/duplicate'><input type='hidden' name='csrf_token' value='{}'><button type='submit' class='button button-secondary'>Duplicate</button></form>",
                escape_html(id),
                escape_html(csrf_token),
            );
        }
    }
    if ai_enabled {
        content.push_str(&action(
            ButtonVariant::Secondary,
            "Draft with AI",
            Some(Icon::Edit),
            false,
            "",
            " data-open-dialog='ai-draft' aria-haspopup='dialog'",
        ));
    }
    content.push_str("<button type='button' class='button button-secondary editor-rail-toggle' data-rail-toggle aria-expanded='true' aria-controls='editor-rail'><span data-rail-toggle-label>Hide publishing</span></button><a class='button button-secondary publish-jump' href='#publishing'>Publishing</a></div></div><div data-editor-notice role='status'></div>");
    if let Some(source) = source_of(registry, record_type) {
        content.push_str(&ui::notice(&format!(
            "The source {source} fills this record. The fields it provides are read-only here; the others are yours."
        )));
    }
    if ai_enabled {
        let _ = write!(content, "<dialog class='ui-dialog' data-dialog='ai-draft' aria-labelledby='ai-draft-title'>\
              <div class='ui-dialog__header'>\
                <h2 id='ai-draft-title'>Draft with AI</h2>\
                <button type='button' class='button button-secondary' data-close-dialog aria-label='Close'>Close</button>\
              </div>\
              <form class='ui-stack' data-ai-draft-form data-ai-endpoint='/admin/records/{}/ai-draft'>\
                <input type='hidden' name='csrf_token' value='{}'>\
                <div class='field'>\
                  <label class='field-label' for='ai-draft-prompt'>What should this draft cover?</label>\
                  <textarea id='ai-draft-prompt' name='prompt' rows='4' required placeholder='Describe the topic, audience, key points, and tone…'></textarea>\
                  <p class='field-note'>Generated fields populate the editor as an unsaved draft. Nothing is saved or published until you review and confirm.</p>\
                </div>\
                <div data-ai-draft-status role='status'></div>\
                <div class='ui-cluster'>\
                  <button type='submit' class='button button-primary' data-ai-draft-submit>Generate draft</button>\
                </div>\
              </form>\
            </dialog>",
            escape_html(record_type),
            escape_html(csrf_token),
        );
    }
    if let (Some(id), Some(ctx)) = (record_id, locale_ctx) {
        if !ctx.completeness.is_empty() {
            content.push_str("<nav class='locale-switcher' aria-label='Locales'>");
            for item in &ctx.completeness {
                let is_active = item.locale == ctx.active_locale;
                let href = if item.is_default {
                    format!("/admin/records/{}/edit", escape_html(id))
                } else {
                    format!(
                        "/admin/records/{}/edit?locale={}",
                        escape_html(id),
                        escape_html(&item.locale)
                    )
                };
                let (tone, status_label) = if item.has_translation {
                    match item.publication_status {
                        PublicationStatus::Published => (ui::BadgeTone::Success, "Published"),
                        PublicationStatus::Changed => (ui::BadgeTone::Accent, "Changed"),
                        PublicationStatus::Draft => (ui::BadgeTone::Neutral, "Draft"),
                    }
                } else {
                    (ui::BadgeTone::Neutral, "Missing")
                };
                let variant = if is_active {
                    "button button-primary"
                } else {
                    "button button-secondary"
                };
                let progress = format!(
                    "{}/{}",
                    item.translated_fields, item.total_localisable_fields
                );
                let _ = write!(
                    content,
                    "<a class='{variant}' href='{href}'{}>{} {} <small>{progress}</small></a>",
                    if is_active {
                        " aria-current='page'"
                    } else {
                        ""
                    },
                    escape_html(&item.locale),
                    ui::badge(status_label, tone),
                );
            }
            content.push_str("</nav>");
            if !ctx.is_default
                && definition.localisation_policy().mode
                    == schema::localisation::LocalisationMode::Fields
            {
                let _ = write!(content, "<div class='ui-box locale-field-banner'><p class='field-note'>Editing <strong>{}</strong> translation overlay. Localised fields without a saved translation inherit from fallback; shared fields are edited in <strong>{}</strong>.</p></div>",
                    escape_html(&ctx.active_locale),
                    escape_html(&ctx.default_locale),
                );
            }
        }
    }
    if let (MEDIA_TYPE, Some(id), Some(data)) = (record_type, record_id, data) {
        let may_replace =
            policy.scope_for(application::Action::Update) != application::AccessScope::None;
        content.push_str(&media::preview(
            id,
            data,
            public_base,
            may_replace.then_some((csrf_token, current_revision)),
        ));
    }
    if !errors.is_empty() {
        let messages: Vec<_> = errors.iter().map(String::as_str).collect();
        content.push_str(&validation_alert(&messages));
    }
    let form_action = record_id.map_or_else(
        || format!("/admin/{record_type}"),
        |id| match locale_ctx {
            Some(ctx) if !ctx.is_default => {
                format!("/admin/records/{id}/edit?locale={}", ctx.active_locale)
            }
            _ => format!("/admin/records/{id}/edit"),
        },
    );
    let revision_input = current_revision.map_or_else(String::new, |rev| {
        format!("<input type='hidden' name='__expected_revision' value='{rev}'>")
    });
    let _ = write!(content, "<form method='post' action='{}' class='editor-grid' id='editor-form' data-editor-form{}><input type='hidden' name='csrf_token' value='{}'>{revision_input}",
        escape_html(&form_action),
        if errors.iter().any(|message| !message.starts_with("Schedule: ")) { " data-editor-invalid" } else { "" },
        escape_html(csrf_token),
    );

    let first = publication.and_then(|state| state.first_published_at.as_deref());
    let derived = schema::fallback::values(definition, data.unwrap_or(&Value::Null), first);
    let is_media = record_type == MEDIA_TYPE;
    let (main_fields, sidebar): (Vec<_>, Vec<_>) = definition
        .fields
        .iter()
        .filter(|(name, _)| !(is_media && MEDIA_FILE_FIELDS.contains(&name.as_str())))
        .filter(|(_, field)| !field.admin().is_some_and(|admin| admin.hidden))
        .filter(|(name, _)| policy.field_access(name).is_readable())
        .partition(|(_, field)| {
            field.admin().and_then(|admin| admin.placement) != Some(FieldPlacement::Sidebar)
        });
    let mut tabs: Vec<(&str, Vec<(&String, &Field)>)> = Vec::new();
    for (name, field) in main_fields {
        let tab = field
            .admin()
            .and_then(|admin| admin.tab.as_deref())
            .unwrap_or("Content");
        if let Some((_, fields)) = tabs.iter_mut().find(|(label, _)| *label == tab) {
            fields.push((name, field));
        } else {
            tabs.push((tab, vec![(name, field)]));
        }
    }
    if tabs.is_empty() {
        tabs.push(("Content", Vec::new()));
    }
    let has_seo = definition.seo_preset().is_some();
    if has_seo && !tabs.iter().any(|(label, _)| *label == "SEO") {
        tabs.push(("SEO", Vec::new()));
    }
    let layout = definition
        .admin
        .as_ref()
        .and_then(|admin| admin.layout)
        .unwrap_or(schema::EditorLayout::Tabs);
    let tabbed = layout == schema::EditorLayout::Tabs && (tabs.len() > 1 || tabs[0].0 != "Content");
    if tabbed {
        let active = tabs
            .iter()
            .position(|(label, fields)| {
                errors.iter().any(|message| {
                    let Some((path, _)) = editor_field_error(message) else {
                        return false;
                    };
                    if has_seo && *label == "SEO" && (path == "seo" || path.starts_with("seo.")) {
                        return true;
                    }
                    fields.iter().any(|(name, _)| {
                        path.strip_prefix(name.as_str()).is_some_and(|suffix| {
                            suffix.is_empty() || suffix.starts_with(['.', '['])
                        })
                    })
                })
            })
            .unwrap_or(0);
        content.push_str("<div class='form-card' data-tabs data-editor-tabs><div role='tablist' aria-label='Editor fields' class='ui-tabs' hidden>");
        for (index, (label, _)) in tabs.iter().enumerate() {
            let _ = write!(content, "<button type='button' id='editor-tab-{index}' role='tab' aria-controls='editor-panel-{index}' aria-selected='{}' tabindex='{}'>{}</button>",
                index == active,
                if index == active { 0 } else { -1 },
                escape_html(label),
            );
        }
        content.push_str("</div>");
    } else {
        content.push_str("<div class='form-card'>");
    }
    // Only a published slug is remembered, and only the first slug field is an address.
    let edited_status = match locale_ctx.filter(|ctx| !ctx.is_default) {
        Some(ctx) => ctx
            .completeness
            .iter()
            .find(|item| item.locale == ctx.active_locale && item.has_translation)
            .map(|item| item.publication_status),
        None => publication.map(|state| state.status),
    };
    let remembered_slug = application::localisation::primary_slug_field(definition).filter(|_| {
        !registry.singletons.contains_key(record_type)
            && edited_status.is_some_and(|status| status != PublicationStatus::Draft)
    });
    let slug_note = |out: &mut String, name: &str| {
        if remembered_slug == Some(name) && policy.field_access(name).is_writable() {
            out.push_str("<p class='field-note'>If you change the slug, the current one keeps leading to this record after you publish.</p>");
        }
    };
    let render_single_field = |out: &mut String, name: &String, field: &Field| {
        let mut close_wrapper = false;
        if let Some(ctx) = locale_ctx {
            if !ctx.is_default
                && definition.localisation_policy().mode
                    == schema::localisation::LocalisationMode::Fields
            {
                if field.is_localized() {
                    let provenance = match ctx.field_locales.get(name) {
                        Some(src) if src == &ctx.active_locale => {
                            ui::badge("Translated", ui::BadgeTone::Success)
                        }
                        Some(src) => {
                            ui::badge(&format!("Inherited from {src}"), ui::BadgeTone::Accent)
                        }
                        None => ui::badge("Untranslated", ui::BadgeTone::Neutral),
                    };
                    let _ = write!(out, "<div class='field-locale-wrapper'><div class='field-locale-badge'>{provenance}</div>"
                    );
                } else {
                    let shared_badge = ui::badge(
                        &format!("Shared ({})", ctx.default_locale),
                        ui::BadgeTone::Neutral,
                    );
                    let _ = write!(out, "<div class='field-locale-wrapper field--shared-locked'><div class='field-locale-badge'>{shared_badge}</div>"
                    );
                }
                close_wrapper = true;
            }
        }
        let force_readonly = !policy.field_access(name).is_writable();
        render_editor_field_with_readonly(
            out,
            name,
            field,
            data.and_then(|data| data.get(name)),
            derived.get(name),
            errors,
            force_readonly,
        );
        slug_note(out, name);
        if close_wrapper {
            out.push_str("</div>");
        }
    };

    for (index, (label, fields)) in tabs.into_iter().enumerate() {
        let _ = write!(content, "<section class='form-section' id='editor-panel-{index}'><h2 class='form-section-title' id='editor-heading-{index}'>{}</h2>",
            escape_html(label),
        );
        if has_seo && label == "SEO" {
            let path = record_id.map(|id| schema::seo::public_path(record_type, id));
            let mut effective_data = data.cloned().unwrap_or_else(|| Value::Object(Map::new()));
            if let Some(object) = effective_data.as_object_mut() {
                object.extend(
                    derived
                        .iter()
                        .map(|(name, value)| (name.clone(), value.clone())),
                );
            }
            if let Some(resolved) =
                schema::seo::resolve(definition, &effective_data, path.as_deref())
            {
                seo::render(
                    &mut content,
                    record_type,
                    record_id,
                    data,
                    &resolved,
                    errors,
                );
            }
        }
        #[expect(
            clippy::items_after_statements,
            reason = "declared next to its only use"
        )]
        enum TabEntry<'a> {
            Field(&'a String, &'a Field),
            Section {
                name: &'a str,
                collapsible: bool,
                collapsed: bool,
                fields: Vec<(&'a String, &'a Field)>,
            },
        }
        let mut entries: Vec<TabEntry<'_>> = Vec::new();
        for (name, field) in fields {
            if let Some(section_name) = field.admin().and_then(|a| a.section.as_deref()) {
                let is_collapsible = field.admin().is_some_and(|a| a.collapsible || a.collapsed);
                let is_collapsed = field.admin().is_some_and(|a| a.collapsed);
                if let Some(TabEntry::Section {
                    collapsible,
                    collapsed,
                    fields: group_fields,
                    ..
                }) = entries.iter_mut().find(|entry| {
                    matches!(entry, TabEntry::Section { name: existing, .. } if *existing == section_name)
                }) {
                    *collapsible = *collapsible || is_collapsible;
                    *collapsed = *collapsed || is_collapsed;
                    group_fields.push((name, field));
                } else {
                    entries.push(TabEntry::Section {
                        name: section_name,
                        collapsible: is_collapsible,
                        collapsed: is_collapsed,
                        fields: vec![(name, field)],
                    });
                }
            } else {
                entries.push(TabEntry::Field(name, field));
            }
        }
        for entry in entries {
            match entry {
                TabEntry::Field(name, field) => render_single_field(&mut content, name, field),
                TabEntry::Section {
                    name: section_name,
                    collapsible,
                    collapsed,
                    fields: section_fields,
                } => {
                    let has_error = errors.iter().any(|message| {
                        let Some((path, _)) = editor_field_error(message) else {
                            return false;
                        };
                        section_fields.iter().any(|(fname, _)| {
                            path.strip_prefix(fname.as_str()).is_some_and(|suffix| {
                                suffix.is_empty() || suffix.starts_with(['.', '['])
                            })
                        })
                    });
                    let title = escape_html(section_name);
                    if collapsible {
                        let open = if !collapsed || has_error { " open" } else { "" };
                        let _ = write!(content, "<details class='ui-details editor-section' data-editor-section{open}><summary>{title}</summary><div class='ui-stack editor-section__body'>"
                        );
                        for (fname, field) in section_fields {
                            render_single_field(&mut content, fname, field);
                        }
                        content.push_str("</div></details>");
                    } else {
                        let _ = write!(content, "<fieldset class='editor-section-group'><legend class='editor-section-group__title'>{title}</legend><div class='ui-stack'>"
                        );
                        for (fname, field) in section_fields {
                            render_single_field(&mut content, fname, field);
                        }
                        content.push_str("</div></fieldset>");
                    }
                }
            }
        }
        content.push_str("</section>");
    }
    content.push_str(relation_datalists);
    content.push_str("</div><div id='editor-rail' class='editor-rail ui-stack' data-editor-rail>");
    let (panel, dialogs) = render_publish_panel(
        record_id,
        publication,
        csrf_token,
        schedule_feedback,
        review,
    );
    content.push_str(&panel);
    if !sidebar.is_empty() {
        content.push_str("<section class='ui-box editor-sidebar' aria-labelledby='editor-sidebar-heading'><h2 id='editor-sidebar-heading'>Details</h2>");
        for (name, field) in sidebar {
            let force_readonly = !policy.field_access(name).is_writable();
            render_editor_field_with_readonly(
                &mut content,
                name,
                field,
                data.and_then(|data| data.get(name)),
                derived.get(name),
                errors,
                force_readonly,
            );
            slug_note(&mut content, name);
        }
        content.push_str("</section>");
    }
    content.push_str("</div></form>");
    if let Some(id) = record_id {
        if !revisions.is_empty() {
            let active_data = revisions
                .iter()
                .find(|r| current_revision == Some(r.revision))
                .map(|r| &r.data)
                .or(data);
            let mut rows = String::new();
            for rev in revisions.iter().take(20) {
                let is_current = current_revision == Some(rev.revision);
                let mut badges = String::new();
                if is_current {
                    badges.push_str(&ui::badge("Current", ui::BadgeTone::Accent));
                }
                let diff_note = if is_current {
                    String::new()
                } else {
                    let changed = diff_field_names(active_data, &rev.data);
                    if changed.is_empty() {
                        String::from("<p class='revision-diff'>Identical to current draft</p>")
                    } else {
                        let mut diff_items = String::new();
                        for field_key in &changed {
                            let old_val = format_diff_value(rev.data.get(field_key));
                            let new_val =
                                format_diff_value(active_data.and_then(|cur| cur.get(field_key)));
                            let _ = write!(diff_items, "<div class='ui-diff__item'><span class='ui-diff__field'>{}</span><p class='ui-diff__old'>- {}</p><p class='ui-diff__new'>+ {}</p></div>",
                                escape_html(field_key),
                                escape_html(&old_val),
                                escape_html(&new_val),
                            );
                        }
                        format!(
                            "<details class='ui-details revision-diff-details'><summary>Differs in: {}</summary><div class='ui-diff'>{diff_items}</div></details>",
                            escape_html(&changed.join(", ")),
                        )
                    }
                };
                let action_cell = if is_current {
                    String::from("<span class='field-note'>Active draft</span>")
                } else {
                    format!(
                        "<form method='post' action='/admin/records/{}/revisions/{}/restore' data-confirm='Restore revision #{} as a new draft revision? History is preserved.'><input type='hidden' name='csrf_token' value='{}'><button type='submit' class='button button-secondary button-small'>Restore</button></form>",
                        escape_html(id),
                        rev.revision,
                        rev.revision,
                        escape_html(csrf_token),
                    )
                };
                let saved_at = super::fields::display_timestamp(&rev.created_at);
                let _ = write!(rows, "<tr><td><div class='ui-cluster u-gap-small'><strong>#{}</strong>{badges}</div>{diff_note}</td><td class='ui-table__cell--mono'>{}</td><td class='ui-table__cell--actions'>{action_cell}</td></tr>",
                    rev.revision,
                    escape_html(&saved_at),
                );
            }
            let _ = write!(content, "<details class='ui-details revision-history'><summary><span>Revision history</span>{}</summary><div class='revision-history__body'>{}</div></details>",
                ui::badge(&revisions.len().to_string(), ui::BadgeTone::Neutral),
                ui::data_table("ui-table", &["Revision", "Saved", "Action"], &rows),
            );
        }
        if !former_slugs.is_empty() {
            content.push_str(&render_former_slugs(
                registry,
                id,
                former_slugs,
                policy.scope_for(application::Action::Publish) != application::AccessScope::None,
                csrf_token,
            ));
        }
        if shows_usage(registry, record_type) {
            let body = if used_in.is_empty() {
                String::from("<p class='field-note'>Not referenced by any saved draft.</p>")
            } else {
                let mut ref_rows = String::new();
                for (ref_record, field_path) in used_in {
                    let label = registry
                        .get_type(&ref_record.record_type)
                        .and_then(|def| schema::label::record_label(def, &ref_record.data))
                        .unwrap_or_else(|| ref_record.id.clone());
                    let type_badge = ui::badge(&ref_record.record_type, ui::BadgeTone::Neutral);
                    let _ = write!(ref_rows, "<tr><td><a class='ui-link' href='/admin/records/{}/edit'><strong>{}</strong></a></td><td>{type_badge}</td><td class='ui-table__cell--mono'><code>{}</code></td></tr>",
                        escape_html(&ref_record.id),
                        escape_html(&label),
                        escape_html(field_path),
                    );
                }
                ui::data_table("ui-table", &["Record", "Type", "Field"], &ref_rows)
            };
            let _ = write!(content, "<details class='ui-details revision-history' open><summary><span>Used in</span>{}</summary><div class='revision-history__body'>{body}</div></details>",
                ui::badge(&used_in.len().to_string(), ui::BadgeTone::Neutral),
            );
        }
    }
    content.push_str(&dialogs);
    content.push_str(&inline_media_drawer());
    content.push_str(&inline_record_drawer());

    if content.contains(" data-rich-editor ") {
        content.push_str(RICH_TEXT_ASSET);
    }
    admin_page(
        registry,
        role,
        readable,
        Some(record_type),
        &title,
        &content,
        csrf_token,
    )
}

/// Slugs the record had while published (ADR 0105), each with a way to give it up.
fn render_former_slugs(
    registry: &Registry,
    id: &str,
    former_slugs: &[storage::FormerSlug],
    may_remove: bool,
    csrf_token: &str,
) -> String {
    let mut rows = String::new();
    for former in former_slugs {
        let action = if may_remove {
            format!(
                "<form method='post' action='/admin/records/{}/former-slugs/remove' data-confirm='Remove this former slug? Links that use it will stop leading to this record.'><input type='hidden' name='csrf_token' value='{}'><input type='hidden' name='scope' value='{}'><input type='hidden' name='locale' value='{}'><input type='hidden' name='field' value='{}'><input type='hidden' name='value' value='{}'><button type='submit' class='button button-secondary button-small' aria-label='Remove former slug {}'>Remove</button></form>",
                escape_html(id),
                escape_html(csrf_token),
                former.scope.as_str(),
                escape_html(&former.locale),
                escape_html(&former.field),
                escape_html(&former.value),
                escape_html(&former.value),
            )
        } else {
            String::new()
        };
        let language = registry.locales.as_ref().map_or_default(|locales| {
            let locale = if former.locale.is_empty() {
                &locales.default
            } else {
                &former.locale
            };
            format!("<td>{}</td>", ui::badge(locale, ui::BadgeTone::Neutral))
        });
        let _ = write!(rows, "<tr><td class='ui-table__cell--mono'>{}</td>{language}<td class='ui-table__cell--actions'>{action}</td></tr>",
            escape_html(&former.value),
        );
    }
    let columns: &[&str] = if registry.locales.is_some() {
        &["Slug", "Language", "Action"]
    } else {
        &["Slug", "Action"]
    };
    format!(
        "<details class='ui-details revision-history'><summary><span>Former slugs</span>{}</summary><div class='revision-history__body'><p class='field-note'>These lead to this record while it is published, until another record uses them.</p>{}</div></details>",
        ui::badge(&former_slugs.len().to_string(), ui::BadgeTone::Neutral),
        ui::data_table("ui-table", columns, &rows),
    )
}

fn inline_media_drawer() -> String {
    let body = format!(
        "<div class='ui-stack'><section class='ui-box ui-box--raised ui-stack u-gap-small media-drawer__upload'><h3>Upload new file</h3><p class='field-note'>New uploads start as drafts and are selected immediately without discarding unsaved edits.</p><div class='alert' role='alert' data-media-drawer-error hidden>{}<p data-media-drawer-error-text></p></div><label class='button button-primary'>{}<span>Choose file to upload</span><input class='sr-only' type='file' data-media-drawer-file></label><p class='field-note' data-media-drawer-status aria-live='polite'></p></section><section class='ui-stack u-gap-small'><h3>Media library</h3><input class='ui-input' type='search' placeholder='Search media' aria-label='Search media' data-media-drawer-search><div class='media-drawer__grid' data-media-drawer-results></div></section></div>",
        icon(Icon::Alert),
        icon(Icon::Plus),
    );
    ui::drawer(
        "media-drawer",
        "media-drawer-title",
        "Choose or upload media",
        Some("Upload a new file or pick from the library."),
        " data-media-drawer",
        &body,
    )
}

fn inline_record_drawer() -> String {
    ui::drawer(
        "record-drawer",
        "record-drawer-title",
        "Related record",
        Some("Changes save independently without discarding edits in this form."),
        " data-record-drawer",
        "<div data-record-drawer-content></div>",
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "editor page inputs are distinct request-scoped values"
)]
pub(super) async fn drawer_form_response(
    state: &AppState,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    role: &Role,
    actor_id: Option<&str>,
    csrf_token: &str,
    errors: &[String],
    status: StatusCode,
) -> Response {
    let Some(definition) = editable_type(&state.registry, record_type) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let policy = state.service.resolve_policy(record_type, role).await;
    let datalists = match relation_datalists(state, role, actor_id, record_type).await {
        Ok(datalists) => datalists,
        Err(error) => return internal_error(error),
    };
    let form_action = match record_id {
        Some(id) => format!("/admin/records/{}/drawer", escape_html(id)),
        None => format!("/admin/{}/drawer", escape_html(record_type)),
    };
    let mut html = format!(
        "<form class='ui-stack' method='post' action='{form_action}' novalidate data-drawer-form><input type='hidden' name='csrf_token' value='{}'>",
        escape_html(csrf_token)
    );
    if !errors.is_empty() {
        let messages: Vec<&str> = errors.iter().map(String::as_str).collect();
        html.push_str(&validation_alert(&messages));
    }
    let is_media = record_type == MEDIA_TYPE;
    for (name, field) in &definition.fields {
        if field.admin().is_some_and(|admin| admin.hidden)
            || (is_media && MEDIA_FILE_FIELDS.contains(&name.as_str()))
            || !policy.field_access(name).is_readable()
        {
            continue;
        }
        let value = data.and_then(|value| value.get(name));
        let readonly = !policy.field_access(name).is_writable();
        render_editor_field_with_readonly(&mut html, name, field, value, None, errors, readonly);
    }
    let _ = write!(
        html,
        "<div class='ui-cluster'>{}{}{}</div>",
        action(
            ButtonVariant::Secondary,
            "Save draft",
            Some(Icon::Save),
            true,
            "",
            " name='__intent' value='draft'",
        ),
        action(
            ButtonVariant::Primary,
            "Publish now",
            Some(Icon::Check),
            true,
            "",
            " name='__intent' value='publish'",
        ),
        action(
            ButtonVariant::Secondary,
            "Cancel",
            None,
            false,
            "",
            " data-close-dialog",
        ),
    );
    html.push_str(&datalists);
    html.push_str("</form>");
    (status, [(header::CACHE_CONTROL, "no-store")], Html(html)).into_response()
}

fn format_diff_value(value: Option<&Value>) -> String {
    const MAX_LEN: usize = 220;
    let raw = match value {
        None | Some(Value::Null) => "(empty)".to_string(),
        Some(Value::String(text)) if text.trim().is_empty() => "(empty)".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => serde_json::to_string(other).unwrap_or_else(|_| "(value)".to_string()),
    };
    let mut chars = raw.chars();
    let truncated: String = chars.by_ref().take(MAX_LEN).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

fn diff_field_names(active: Option<&Value>, historical: &Value) -> Vec<String> {
    let mut keys = BTreeSet::new();
    if let Some(obj) = active.and_then(Value::as_object) {
        keys.extend(obj.keys().cloned());
    }
    if let Some(obj) = historical.as_object() {
        keys.extend(obj.keys().cloned());
    }
    keys.into_iter()
        .filter(|key| {
            let a = active.and_then(|v| v.get(key));
            let b = historical.get(key);
            a != b
        })
        .collect()
}
