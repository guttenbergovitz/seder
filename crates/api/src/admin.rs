mod ai_settings;
mod assets;
mod catalogue;
mod editor;
mod fields;
mod forms;
mod forms_inbox;
mod mcp_settings;
mod media;
mod oidc;
mod roles;
mod schedule;
mod seo;
pub(crate) mod settings;
mod trash;
mod ui;
mod users;

use crate::{auth, AppSchema};
use application::{Action, ApplicationError, PublicationStatus, RenderMode, Role};
use assets::{admin_asset, favicon};
use axum::{
    body::Body,
    extract::{Form, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Json, Redirect, Response},
    routing::{get, post},
    Extension, Router,
};
#[cfg(test)]
use editor::render_editor;
use editor::{
    drawer_form_response, editor_response, editor_response_with_schedule, relation_datalist_id,
    ReferenceSource,
};
use fields::{
    display_timestamp, editor_field_error, field_errors, format_field_error, render_block_editor,
    render_collection_editor, render_editor_field, render_publish_panel, EditorField,
    RICH_TEXT_ASSET,
};
use forms::record_data;
use schema::{BlockVariant, Field, FieldMap, RecordType, Registry, MEDIA_TYPE};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use ui::{
    admin_page, alert, badge, data_table, document, escape_html, icon, labelled_field, panel_start,
    theme_toggle, validation_alert, BadgeTone, ButtonVariant, Icon,
};

mod audit;
mod command;
mod home;
mod lookups;
pub(crate) mod password_reset;
mod public;
mod record_actions;
mod records;
mod review;
mod second_factor;
mod session;
mod sources;
mod webhook_history;

use audit::audit_log_page;
use command::command_search;
use home::{dashboard, health, ready, welcome_page};
use lookups::{
    editable_taxonomies, editable_taxonomy, editable_type, embed_lookup, location_geocode,
    navigation_records, preview_seo, record_options, video_lookup,
};
use public::{consumer_preview_record, public_record, render_template};
use record_actions::{
    bulk_records, discard_record, duplicate_record, publish_record, remove_former_slug,
    restore_record_revision, unpublish_record,
};
use records::{
    create_record, drawer_create_record, drawer_edit_record, drawer_new_record,
    drawer_update_record, edit_record, editor_error_messages, new_record, preview_record,
    record_list, singleton_editor, update_record, EditLocaleQuery,
};
use session::{
    login, login_page, logout, random_token, render_login, require_authentication, LoginRateLimiter,
};
use webhook_history::delivery_history_page;

#[derive(Clone)]
pub struct AdminCredentials {
    pub username: String,
    pub password_hash: String,
}

#[derive(Clone)]
pub struct AppState {
    pub service: Arc<application::ContentService>,
    pub registry: Arc<Registry>,
    pub content_registry: Arc<Registry>,
    pub graphql_schema: AppSchema,
    pub graphql_admin_token: Option<String>,
    pub admin_credentials: Option<AdminCredentials>,
    pub template_path: PathBuf,
    pub secure_cookie: bool,
    pub public_html_enabled: bool,
    pub preview: crate::preview_token::PreviewConfig,
    pub git_mirror: Option<crate::content_sync::GitMirror>,
    pub oidc: Option<Arc<crate::oidc::OidcService>>,
    /// Origin for reset links, from `PUBLIC_BASE_URL` (ADR 0087).
    pub public_base_url: Option<String>,
    /// Key for TOTP secrets, from `TOTP_ENCRYPTION_KEY` (ADR 0087).
    pub totp_key: Option<[u8; 32]>,
}

impl AppState {
    pub fn new(
        service: Arc<application::ContentService>,
        registry: Arc<Registry>,
        graphql_schema: AppSchema,
        graphql_admin_token: Option<String>,
        admin_credentials: Option<AdminCredentials>,
        template_path: PathBuf,
        secure_cookie: bool,
    ) -> Self {
        Self {
            service,
            registry: Arc::new(editor_registry(&registry)),
            content_registry: registry,
            graphql_schema,
            graphql_admin_token,
            admin_credentials,
            template_path,
            secure_cookie,
            public_html_enabled: true,
            preview: crate::preview_token::PreviewConfig::from_env(),
            git_mirror: None,
            oidc: None,
            public_base_url: None,
            totp_key: None,
        }
    }

    pub fn with_totp_key(mut self, key: [u8; 32]) -> Self {
        self.totp_key = Some(key);
        self
    }

    pub fn with_public_base_url(mut self, origin: String) -> Self {
        self.public_base_url = Some(origin);
        self
    }

    pub fn with_oidc(mut self, service: crate::oidc::OidcService) -> Self {
        self.oidc = Some(Arc::new(service));
        self
    }

    pub fn with_public_html(mut self, enabled: bool) -> Self {
        self.public_html_enabled = enabled;
        self
    }

    pub fn with_git_mirror(mut self, mirror: crate::content_sync::GitMirror) -> Self {
        self.git_mirror = Some(mirror);
        self
    }

    #[cfg(test)]
    pub fn with_preview(mut self, preview: crate::preview_token::PreviewConfig) -> Self {
        self.preview = preview;
        self
    }
    fn replace_schema(&mut self, registry: Arc<Registry>) {
        let service = Arc::new(self.service.with_registry(Arc::clone(&registry)));
        self.graphql_schema = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
        self.registry = Arc::new(editor_registry(&registry));
        if let Some(mirror) = &self.git_mirror {
            mirror.follow_schema(Arc::clone(&service), Arc::clone(&registry));
        }
        self.content_registry = registry;
        self.service = service;
    }
}

/// The registry as the editor renders it: `file` and `image` fields become
/// references to media, with `media:image` marking image-only pickers and
/// `media:accept:<extensions>` marking pickers limited by an `accept` list.
fn media_target(field: &Field, asset: &schema::AssetField) -> String {
    match &asset.accept {
        Some(accept) => format!("{MEDIA_TYPE}:accept:{}", accept.join(",")),
        None if matches!(field, Field::Image(_)) => format!("{MEDIA_TYPE}:image"),
        None => MEDIA_TYPE.to_string(),
    }
}

/// A folder restricts the picker to that folder; the upload drawer files new
/// media there.
fn media_folder_filter(asset: &schema::AssetField) -> Map<String, Value> {
    let mut filter = Map::new();
    if let Some(folder) = &asset.folder {
        filter.insert("folder".to_string(), Value::String(folder.clone()));
    }
    filter
}

/// The record type behind a picker target: strips `:image` and `:accept:…`.
fn picker_record_type(target: &str) -> &str {
    let base = target
        .split_once(":accept:")
        .map_or(target, |(base, _)| base);
    base.strip_suffix(":image").unwrap_or(base)
}

/// references to media, with `media:image` marking image-only pickers.
fn editor_registry(registry: &Registry) -> Registry {
    fn convert(fields: &FieldMap) -> FieldMap {
        fields
            .iter()
            .map(|(name, field)| (name.clone(), convert_field(field)))
            .collect()
    }
    fn convert_field(field: &Field) -> Field {
        match field {
            Field::File(asset) | Field::Image(asset) => Field::Relation {
                required: asset.required,
                localized: asset.localized,
                admin: asset.admin.clone(),
                to: media_target(field, asset),
                multiple: asset.multiple,
                filter: media_folder_filter(asset),
            },
            Field::Set {
                required,
                localized,
                admin,
                fields,
            } => Field::Set {
                required: *required,
                localized: *localized,
                admin: admin.clone(),
                fields: convert(fields),
            },
            Field::Collection {
                required,
                localized,
                admin,
                fields,
                limit,
            } => Field::Collection {
                required: *required,
                localized: *localized,
                admin: admin.clone(),
                fields: convert(fields),
                limit: *limit,
            },
            Field::Block {
                required,
                localized,
                admin,
                blocks,
                limit,
            } => Field::Block {
                required: *required,
                localized: *localized,
                admin: admin.clone(),
                blocks: blocks
                    .iter()
                    .map(|(key, variant)| {
                        let variant = match variant {
                            BlockVariant::Inline { fields } => BlockVariant::Inline {
                                fields: convert(fields),
                            },
                            BlockVariant::Reference { component } => BlockVariant::Reference {
                                component: component.clone(),
                            },
                        };
                        (key.clone(), variant)
                    })
                    .collect(),
                limit: *limit,
            },
            other => other.clone(),
        }
    }
    let mut converted = registry.clone();
    for types in [
        &mut converted.collections,
        &mut converted.singletons,
        &mut converted.taxonomies,
        &mut converted.components,
    ] {
        for definition in types.values_mut() {
            definition.fields = convert(&definition.fields);
        }
    }
    converted
}

#[derive(Clone)]
struct AuthenticatedSession {
    user_id: String,
    role: Role,
    csrf_token: String,
    token_hash: String,
}

#[derive(Deserialize)]
struct MutationForm {
    csrf_token: String,
    /// `publish` when the editor's publish button submitted the form.
    #[serde(rename = "__intent", default)]
    intent: String,
    #[serde(rename = "__expected_revision", default)]
    expected_revision: Option<String>,
    #[serde(flatten)]
    fields: HashMap<String, String>,
}

#[cfg(test)]
pub fn auth_router(state: AppState, catalogue_enabled: bool) -> Router {
    let runtime = Arc::new(settings::Runtime::new(state.clone(), None));
    router(state, runtime, catalogue_enabled)
}

#[expect(clippy::needless_pass_by_value, reason = "callers hand over ownership")]
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub fn router(state: AppState, runtime: Arc<settings::Runtime>, catalogue_enabled: bool) -> Router {
    let login = Router::new()
        .route("/login", get(login_page).post(login))
        .route(
            "/login/totp",
            get(second_factor::challenge_page).post(second_factor::challenge),
        )
        .route(
            "/password/forgot",
            get(password_reset::forgot_page).post(password_reset::forgot),
        )
        .route(
            "/password/reset",
            get(password_reset::reset_page).post(password_reset::reset),
        )
        .route("/oidc/login", get(oidc::start))
        .route("/oidc/callback", get(oidc::callback))
        .route("/assets/{*path}", get(admin_asset));
    let protected = Router::new()
        .route("/dashboard", get(dashboard))
        .route("/search", get(command_search))
        .route("/settings/content/{record_type}", get(singleton_editor))
        .route("/account", get(users::account_page))
        .route("/account/password", post(users::change_own_password))
        .route("/account/totp/setup", post(second_factor::setup))
        .route("/account/totp/confirm", post(second_factor::confirm))
        .route("/account/totp/disable", post(second_factor::disable))
        .route("/account/tokens", post(users::create_own_token))
        .route("/account/tokens/{id}/revoke", post(users::revoke_own_token))
        .route("/forms/{form_key}", get(forms_inbox::inbox_page))
        .route("/forms/{form_key}/export.csv", get(forms_inbox::export_csv))
        .route(
            "/forms/{form_key}/submissions/{id}/status",
            post(forms_inbox::update_status),
        )
        .route(
            "/forms/{form_key}/submissions/{id}/delete",
            post(forms_inbox::delete_submission),
        )
        .route("/settings/users", get(users::page))
        .route("/settings/users/create", post(users::create))
        .route("/settings/users/{id}/update", post(users::update))
        .route("/settings/users/{id}/password", post(users::reset_password))
        .route("/settings/users/tokens", post(users::create_token))
        .route(
            "/settings/users/tokens/{id}/revoke",
            post(users::revoke_token),
        )
        .route("/settings/roles", get(roles::index))
        .route("/settings/roles/create", post(roles::create))
        .route("/settings/roles/{slug}", get(roles::detail))
        .route("/settings/roles/{slug}/delete", post(roles::delete))
        .route(
            "/settings/roles/{slug}/permissions/{record_type}",
            post(roles::save_permissions),
        )
        .route("/logout", post(logout))
        .route("/{record_type}", get(record_list).post(create_record))
        .route("/{record_type}/bulk", post(bulk_records))
        .route("/{record_type}/new", get(new_record))
        .route("/{record_type}/drawer/new", get(drawer_new_record))
        .route("/{record_type}/drawer", post(drawer_create_record))
        .route(
            "/media/upload",
            post(media::upload).layer(axum::extract::DefaultBodyLimit::max(
                media::MAX_REQUEST_BYTES,
            )),
        )
        .route("/media/{id}/{file}", get(media::admin_file))
        .route(
            "/media/{id}/replace",
            post(media::replace).layer(axum::extract::DefaultBodyLimit::max(
                media::MAX_REQUEST_BYTES,
            )),
        )
        .route("/{record_type}/options", get(record_options))
        .route("/{record_type}/navigation", get(navigation_records))
        .route("/video-lookup", get(video_lookup))
        .route("/embed-lookup", get(embed_lookup))
        .route("/location-geocode", get(location_geocode))
        .route("/{record_type}/seo-preview", post(preview_seo))
        .route("/records/{id}/edit", get(edit_record).post(update_record))
        .route("/records/{id}/drawer/edit", get(drawer_edit_record))
        .route("/records/{id}/drawer", post(drawer_update_record))
        .route(
            "/records/{record_type}/ai-draft",
            post(ai_settings::generate_draft),
        )
        .route("/records/{id}/preview", get(preview_record))
        .route(
            "/records/{id}/consumer-preview",
            get(consumer_preview_record),
        )
        .route("/records/{id}/publish", post(publish_record))
        .route(
            "/records/{id}/review/request",
            post(review::request_review_record),
        )
        .route(
            "/records/{id}/review/approve",
            post(review::approve_record_review),
        )
        .route(
            "/records/{id}/review/reject",
            post(review::reject_record_review),
        )
        .route("/records/{id}/duplicate", post(duplicate_record))
        .route("/records/{id}/schedule", post(schedule::change))
        .route("/records/{id}/unpublish", post(unpublish_record))
        .route("/records/{id}/discard", post(discard_record))
        .route(
            "/records/{id}/former-slugs/remove",
            post(remove_former_slug),
        )
        .route(
            "/records/{id}/revisions/{revision}/restore",
            post(restore_record_revision),
        )
        .route("/settings/audit", get(audit_log_page))
        .route("/settings/webhooks", get(delivery_history_page))
        .route("/settings/sources", get(sources::page))
        .route("/settings/sources/{name}/sync", post(sources::sync))
        .route(
            "/settings/sources/{name}/dismiss/{id}",
            post(sources::dismiss),
        )
        .route("/settings/trash", get(trash::page))
        .route("/settings/trash/{id}/restore", post(trash::restore))
        .route("/settings/trash/{id}/purge", post(trash::purge))
        .route(
            "/settings/mcp",
            get(mcp_settings::page).post(mcp_settings::update),
        )
        .route(
            "/settings/ai",
            get(ai_settings::page).post(ai_settings::update),
        )
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&state.service),
            require_authentication,
        ));

    let router = Router::new()
        .route(
            "/",
            get(move |state: Extension<AppState>| welcome_page(state, catalogue_enabled)),
        )
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/favicon.ico", get(favicon))
        .route("/admin", get(|| async { Redirect::to("/admin/dashboard") }))
        .route("/{record_type}/{id}", get(public_record))
        .route("/media/{id}/{file}", get(media::public_file))
        .route(
            "/graphql",
            get(crate::graphql_playground).post(crate::graphql_handler),
        )
        .nest("/api/v1", crate::rest::router())
        .merge(crate::mcp::router())
        .merge(crate::llms::router())
        .nest("/admin", login.merge(protected));
    let router = if catalogue_enabled {
        router.route(
            "/design-system",
            get(catalogue::page).route_layer(middleware::from_fn_with_state(
                Arc::clone(&state.service),
                require_authentication,
            )),
        )
    } else {
        router
    };
    let settings = Router::new()
        .route(
            "/admin/settings/schema",
            get(settings::page).post(settings::apply),
        )
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&state.service),
            require_authentication,
        ))
        .with_state(Arc::clone(&runtime));
    router
        .layer(middleware::from_fn_with_state(runtime, settings::snapshot))
        .merge(settings)
        .layer(middleware::from_fn(crate::cors::layer))
        .layer(middleware::from_fn(crate::rest::problem_json_errors))
        .layer(middleware::from_fn_with_state(
            crate::limits::Limits::from_env(),
            crate::limits::enforce,
        ))
        .layer(middleware::from_fn_with_state(
            crate::metrics::global_metrics(),
            crate::telemetry::http_observability_layer,
        ))
}

async fn actor_name(state: &AppState, session: &AuthenticatedSession) -> String {
    state
        .service
        .identity()
        .get_user_by_id(&session.user_id)
        .await
        .ok()
        .flatten()
        .map_or_else(|| session.user_id.clone(), |user| user.username)
}

fn internal_error(error: impl std::fmt::Display) -> Response {
    tracing::error!(error = %error, "Admin request failed");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

fn csrf_valid(provided: &str, expected: &str) -> bool {
    if provided.len() != expected.len() {
        return false;
    }
    provided
        .as_bytes()
        .iter()
        .zip(expected.as_bytes())
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

pub(super) fn session_cookie(token: &str, active: bool, secure: bool) -> String {
    let secure_attribute = if secure { "; Secure" } else { "" };
    if active {
        format!(
            "seder_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=604800{secure_attribute}"
        )
    } else {
        format!("seder_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure_attribute}")
    }
}

#[cfg(test)]
mod tests;
