mod ai_settings;
mod assets;
mod catalogue;
mod editor;
mod fields;
mod forms;
mod forms_inbox;
mod mcp_settings;
mod media;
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
        }
    }

    pub fn with_public_html(mut self, enabled: bool) -> Self {
        self.public_html_enabled = enabled;
        self
    }

    pub fn with_git_mirror(mut self, mirror: crate::content_sync::GitMirror) -> Self {
        self.git_mirror = Some(mirror);
        self
    }

    #[allow(dead_code)]
    #[cfg(test)]
    pub fn with_preview(mut self, preview: crate::preview_token::PreviewConfig) -> Self {
        self.preview = preview;
        self
    }
    fn replace_schema(&mut self, registry: Arc<Registry>) {
        let service = Arc::new(self.service.with_registry(registry.clone()));
        self.graphql_schema = crate::build_schema(registry.clone(), service.clone());
        self.registry = Arc::new(editor_registry(&registry));
        self.content_registry = registry;
        self.service = service;
    }
}

/// The registry as the editor renders it: `file` and `image` fields become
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
                to: if matches!(field, Field::Image(_)) {
                    format!("{MEDIA_TYPE}:image")
                } else {
                    MEDIA_TYPE.to_string()
                },
                multiple: asset.multiple,
                filter: Map::new(),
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
struct LoginForm {
    username: String,
    password: String,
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

pub fn router(state: AppState, runtime: Arc<settings::Runtime>, catalogue_enabled: bool) -> Router {
    let login = Router::new()
        .route("/login", get(login_page).post(login))
        .route("/assets/{*path}", get(admin_asset));
    let protected = Router::new()
        .route("/dashboard", get(dashboard))
        .route("/search", get(command_search))
        .route("/settings/content/{record_type}", get(singleton_editor))
        .route("/account", get(users::account_page))
        .route("/account/password", post(users::change_own_password))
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
        .route("/records/{id}/duplicate", post(duplicate_record))
        .route("/records/{id}/schedule", post(schedule::change))
        .route("/records/{id}/unpublish", post(unpublish_record))
        .route("/records/{id}/discard", post(discard_record))
        .route(
            "/records/{id}/revisions/{revision}/restore",
            post(restore_record_revision),
        )
        .route("/settings/audit", get(audit_log_page))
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
            state.service.repository().clone(),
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
        router.route("/design-system", get(catalogue::page))
    } else {
        router
    };
    let settings = Router::new()
        .route(
            "/admin/settings/schema",
            get(settings::page).post(settings::apply),
        )
        .route_layer(middleware::from_fn_with_state(
            state.service.repository().clone(),
            require_authentication,
        ))
        .with_state(runtime.clone());
    router
        .layer(middleware::from_fn_with_state(runtime, settings::snapshot))
        .merge(settings)
        .layer(middleware::from_fn(crate::cors::layer))
}

async fn consumer_preview_record(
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
    let policy = state
        .service
        .resolve_policy(&record.record_type, &session.role)
        .await;
    if !policy.allows_record(
        Action::Read,
        Some(&session.user_id),
        record.created_by.as_deref(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let type_override = state
        .content_registry
        .get_type(&record.record_type)
        .and_then(|def| def.preview_url.as_deref());
    let locale = query
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let (token, _) = state
        .preview
        .sign_now(&record.id, &record.record_type, locale);
    let slug = record.data.get("slug").and_then(Value::as_str);
    let Some(consumer_url) = state.preview.render_consumer_url(
        type_override,
        &token,
        &record.record_type,
        &record.id,
        slug,
        locale,
    ) else {
        return (
            StatusCode::NOT_FOUND,
            "No consumer preview URL is configured for this content type.",
        )
            .into_response();
    };
    Redirect::to(&consumer_url).into_response()
}

async fn health() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

async fn ready(Extension(state): Extension<AppState>) -> Response {
    let version = env!("CARGO_PKG_VERSION");
    match state.service.repository().count_users().await {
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

async fn welcome_page(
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

    let stats = ui::stat_grid(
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
            <a class='brand' href='/'><span class='brand-mark'>S</span><span class='brand-text'><strong>Seder</strong><small>A little order.</small></span></a>\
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
            {stats}\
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

async fn require_authentication(
    State(repository): State<Arc<dyn storage::Repository>>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = cookie_value(request.headers(), "seder_session") else {
        return Redirect::to("/admin/login").into_response();
    };
    let token_hash = auth::hash_token(&token);
    let found = match repository.get_session(&token_hash, auth::now_unix()).await {
        Ok(found) => found,
        Err(error) => return internal_error(error),
    };
    let Some((session, user)) = found else {
        return Redirect::to("/admin/login").into_response();
    };
    request.extensions_mut().insert(AuthenticatedSession {
        user_id: user.id,
        role: user.role,
        csrf_token: session.csrf_token,
        token_hash,
    });
    next.run(request).await
}

async fn login_page() -> Html<String> {
    Html(render_login(None))
}

fn render_login(error: Option<&str>) -> String {
    let error = error.map_or_else(String::new, |message| alert(" login-error", message));
    let body = format!(
        "<main class='login-page'><div class='login-theme'>{}</div><section class='login-card'><a class='brand login-brand' href='/admin/login'><span class='brand-mark'>S</span><span><strong>Seder</strong><small>A little order.</small></span></a><p class='eyebrow'>Your editorial workspace</p><h1>Welcome back.</h1><p class='login-intro'>Sign in to shape something worth reading.</p>{}<form method='post'>{}<input id='username' type='text' name='username' autocomplete='username' required autofocus></div>{}<input id='password' type='password' name='password' autocomplete='current-password' required></div>{}</form><p class='login-footer'>CONTENT, THOUGHTFULLY KEPT.</p></section></main>",
        theme_toggle(),
        error,
        labelled_field("username", "Username", "", ""),
        labelled_field("password", "Password", "", ""),
        ui::button(ButtonVariant::Primary, "Sign in", Some(Icon::ChevronRight), true, false)
    );
    document("Sign in", &body)
}

const LOGIN_RATE_LIMIT_MAX_ATTEMPTS: usize = 10;
const LOGIN_RATE_LIMIT_WINDOW_SECS: u64 = 900;

struct LoginRateLimiter {
    buckets: std::sync::Mutex<std::collections::HashMap<String, Vec<std::time::Instant>>>,
    max_attempts: usize,
    window: std::time::Duration,
}

impl LoginRateLimiter {
    fn new(max_attempts: usize, window_secs: u64) -> Self {
        Self {
            buckets: std::sync::Mutex::new(std::collections::HashMap::new()),
            max_attempts,
            window: std::time::Duration::from_secs(window_secs),
        }
    }

    fn global() -> &'static Self {
        static LIMITER: std::sync::OnceLock<LoginRateLimiter> = std::sync::OnceLock::new();
        LIMITER
            .get_or_init(|| Self::new(LOGIN_RATE_LIMIT_MAX_ATTEMPTS, LOGIN_RATE_LIMIT_WINDOW_SECS))
    }

    /// Returns `Some(retry_after_secs)` if either the client IP or username bucket is locked.
    fn check_blocked(&self, ip_key: &str, user_key: &str) -> Option<u64> {
        let now = std::time::Instant::now();
        let Ok(mut guard) = self.buckets.lock() else {
            return None;
        };
        let mut retry_after: Option<u64> = None;
        for key in [ip_key, user_key] {
            if let Some(entries) = guard.get_mut(key) {
                entries.retain(|ts| now.duration_since(*ts) < self.window);
                if entries.len() >= self.max_attempts {
                    if let Some(oldest) = entries.first() {
                        let remaining = self
                            .window
                            .saturating_sub(now.duration_since(*oldest))
                            .as_secs()
                            .max(1);
                        retry_after = Some(retry_after.map_or(remaining, |cur| cur.max(remaining)));
                    }
                }
            }
        }
        retry_after
    }

    fn record_failure(&self, ip_key: &str, user_key: &str) {
        let now = std::time::Instant::now();
        let Ok(mut guard) = self.buckets.lock() else {
            return;
        };
        for key in [ip_key, user_key] {
            let entries = guard.entry(key.to_string()).or_default();
            entries.retain(|ts| now.duration_since(*ts) < self.window);
            entries.push(now);
        }
    }

    fn clear_user(&self, user_key: &str) {
        if let Ok(mut guard) = self.buckets.lock() {
            guard.remove(user_key);
        }
    }
}

fn login_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|ip| !ip.is_empty())
        })
        .unwrap_or("unknown")
        .to_string()
}

async fn login(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let trimmed_username = form.username.trim();
    let ip_key = format!("ip:{}", login_client_ip(&headers));
    let user_key = format!("user:{}", trimmed_username.to_ascii_lowercase());
    let limiter = LoginRateLimiter::global();

    if let Some(retry_after) = limiter.check_blocked(&ip_key, &user_key) {
        state
            .service
            .record_audit(
                None,
                trimmed_username,
                "login_rate_limited",
                "auth",
                trimmed_username,
                serde_json::json!({ "retry_after_secs": retry_after }),
            )
            .await;
        let mut response = (
            StatusCode::TOO_MANY_REQUESTS,
            Html(render_login(Some(
                "Too many failed sign-in attempts. Please wait a few minutes and try again.",
            ))),
        )
            .into_response();
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }

    let repository = state.service.repository();
    let user_count = match repository.count_users().await {
        Ok(count) => count,
        Err(error) => return internal_error(error),
    };
    if user_count == 0 {
        if let Some(credentials) = state.admin_credentials.as_ref() {
            if let Err(error) = auth::bootstrap_initial_admin(
                repository.as_ref(),
                &credentials.username,
                &credentials.password_hash,
            )
            .await
            {
                return internal_error(error);
            }
        } else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Html(render_login(Some(
                    "Set ADMIN_USERNAME and ADMIN_PASSWORD to provision the initial administrator.",
                ))),
            )
                .into_response();
        }
    }
    let user = match repository.get_user_by_username(trimmed_username).await {
        Ok(user) => user,
        Err(error) => return internal_error(error),
    };
    let password_valid = match user.as_ref().filter(|user| user.active) {
        Some(user) => auth::verify_password(user.password_hash.clone(), form.password)
            .await
            .unwrap_or(false),
        None => false,
    };
    let Some(user) = user.filter(|user| user.active && password_valid) else {
        limiter.record_failure(&ip_key, &user_key);
        state
            .service
            .record_audit(
                None,
                trimmed_username,
                "login_failed",
                "auth",
                trimmed_username,
                serde_json::json!({ "username": trimmed_username }),
            )
            .await;
        return (
            StatusCode::UNAUTHORIZED,
            Html(render_login(Some(
                "Invalid username or password. Please try again.",
            ))),
        )
            .into_response();
    };
    limiter.clear_user(&user_key);
    let (token, _) = match auth::create_browser_session(repository.as_ref(), &user.id).await {
        Ok(tokens) => tokens,
        Err(error) => return internal_error(error),
    };
    let mut response = Redirect::to("/admin/dashboard").into_response();
    let cookie = session_cookie(&token, true, state.secure_cookie);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    } else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    response
}

async fn dashboard(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Html<String> {
    struct CollectionSummary<'a> {
        key: &'a str,
        name: &'a str,
        singular_name: &'a str,
        total: usize,
        published: usize,
    }

    let mut summaries: Vec<CollectionSummary<'_>> = Vec::new();
    let mut total_entries = 0usize;
    let mut published_entries = 0usize;
    let mut pending_entries = 0usize;
    let mut scheduled_entries = 0usize;
    let mut pending_items: Vec<(storage::Record, String, PublicationStatus)> = Vec::new();
    let mut recent_items: Vec<(storage::Record, String, PublicationStatus)> = Vec::new();

    for (key, definition) in &state.registry.collections {
        if key == MEDIA_TYPE {
            continue;
        }
        // ponytail: scans up to 200 drafts per collection for dashboard metrics; an aggregate repository query is the upgrade.
        let records = state
            .service
            .draft_records(key, 200, 0)
            .await
            .unwrap_or_default();
        let ids: Vec<String> = records.iter().map(|r| r.id.clone()).collect();
        let pub_map = state.service.publication(&ids).await.unwrap_or_default();
        let mut col_published = 0usize;
        for rec in records {
            let publication = pub_map.get(&rec.id);
            let status = publication
                .map(|p| p.status)
                .unwrap_or(PublicationStatus::Draft);
            if publication.is_some_and(|p| {
                p.schedule.publish_at.is_some() || p.schedule.unpublish_at.is_some()
            }) {
                scheduled_entries += 1;
            }
            if status == PublicationStatus::Published {
                col_published += 1;
                published_entries += 1;
            } else {
                pending_entries += 1;
                pending_items.push((rec.clone(), definition.name.clone(), status));
            }
            total_entries += 1;
            recent_items.push((rec, definition.name.clone(), status));
        }
        summaries.push(CollectionSummary {
            key: key.as_str(),
            name: definition.name.as_str(),
            singular_name: definition.singular_name.as_str(),
            total: ids.len(),
            published: col_published,
        });
    }

    pending_items.sort_by(|a, b| b.0.updated_at.cmp(&a.0.updated_at));
    recent_items.sort_by(|a, b| b.0.updated_at.cmp(&a.0.updated_at));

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
            content.push_str(&format!(
                "<a class='button button-primary' href='/admin/{}/new'>{}<span>New {}</span></a>",
                escape_html(primary.key),
                icon(Icon::Plus),
                escape_html(primary.singular_name),
            ));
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
        draft_rows.push_str(&format!(
            "<li class='dashboard-entry-row'><a class='dashboard-entry-link' href='/admin/records/{id}/edit'><strong>{label}</strong><small>{}</small></a><div class='dashboard-entry-meta'>{status_badge}<span class='dashboard-time'>{}</span></div></li>",
            escape_html(&type_name),
            escape_html(&fields::display_timestamp(&rec.updated_at)),
        ));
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
        recent_rows.push_str(&format!(
            "<li class='dashboard-entry-row'><a class='dashboard-entry-link' href='/admin/records/{id}/edit'><strong>{label}</strong><small>{}</small></a><div class='dashboard-entry-meta'>{status_badge}<span class='dashboard-time'>{}</span></div></li>",
            escape_html(&type_name),
            escape_html(&fields::display_timestamp(&rec.updated_at)),
        ));
    }

    content.push_str("<div class='dashboard-workbench'><div class='dashboard-main ui-stack'>");
    content.push_str("<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>Needs attention</h2><span class='field-note'>Drafts &amp; unpublished edits</span></div>");
    if draft_rows.is_empty() {
        content.push_str(
            "<p class='field-note'>All collection entries are published and up to date.</p>",
        );
    } else {
        content.push_str(&format!(
            "<ul class='dashboard-entry-list'>{draft_rows}</ul>"
        ));
    }
    content.push_str("</section>");

    content.push_str("<section class='ui-box dashboard-panel'><div class='dashboard-panel__header'><h2>Recently updated</h2></div>");
    if recent_rows.is_empty() {
        content.push_str("<p class='field-note'>No entries created yet.</p>");
    } else {
        content.push_str(&format!(
            "<ul class='dashboard-entry-list'>{recent_rows}</ul>"
        ));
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
            content.push_str(&format!(
                "<li class='dashboard-type-row'><a class='dashboard-type-row__link' href='/admin/{}'><strong>{}</strong><span class='dashboard-type-row__counts'>{} / {} published</span></a>{create_link}</li>",
                escape_html(item.key),
                escape_html(item.name),
                item.published,
                item.total,
            ));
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
            content.push_str(&format!(
                "<li class='dashboard-type-row'><a class='dashboard-type-row__link' href='/admin/{}'><strong>{}</strong><span class='dashboard-type-row__counts'>{}</span></a>{create_link}</li>",
                escape_html(key),
                escape_html(&definition.name),
                escape_html(&definition.singular_name),
            ));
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
                    audit_rows.push_str(&format!(
                        "<li class='dashboard-activity-row'><div class='dashboard-activity-row__top'><strong>{}</strong>{}</div><code class='dashboard-activity-row__resource'>{}/{}</code></li>",
                        escape_html(&event.actor_username),
                        badge(&event.action, BadgeTone::Neutral),
                        escape_html(&event.resource_type),
                        escape_html(&event.resource_id[..event.resource_id.len().min(8)]),
                    ));
                }
                content.push_str(&format!(
                    "<ul class='dashboard-activity-list'>{audit_rows}</ul>"
                ));
            }
        }
        content.push_str("</section>");
    }
    content.push_str("</div></div>");

    Html(admin_page(
        &state.registry,
        Some("dashboard"),
        "Overview",
        &content,
        &session.csrf_token,
    ))
}

#[derive(Deserialize)]
struct OptionsQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
    filter: Option<String>,
}

const MAX_OPTION_QUERY_CHARS: usize = 200;

#[derive(Deserialize)]
struct VideoQuery {
    url: String,
}

/// Recognises a pasted video link and fetches its oEmbed metadata for the
/// editor (ADR 0056). A provider failure still returns the parsed video.
async fn video_lookup(Query(query): Query<VideoQuery>) -> Response {
    lookup_response(query.url, |link| {
        let parsed = schema::video::parse_url(link).map(|video| video.to_value());
        (application::embed::lookup_video(link), parsed)
    })
    .await
}

/// The same for rich text embeds of videos, posts and maps.
#[derive(Default, Deserialize)]
struct GeocodeQuery {
    q: Option<String>,
    lat: Option<f64>,
    lng: Option<f64>,
}

async fn location_geocode(
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<GeocodeQuery>,
) -> Response {
    if !session.role.can(Action::Read) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let photon_url = std::env::var("PHOTON_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| application::geocode::DEFAULT_PHOTON_URL.to_owned());

    let result = if let Some(q) = query.q.as_deref() {
        application::geocode::forward_geocode(&photon_url, q).await
    } else if let (Some(lat), Some(lng)) = (query.lat, query.lng) {
        application::geocode::reverse_geocode(&photon_url, lat, lng).await
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Provide ?q=<query> or ?lat=<lat>&lng=<lng>." })),
        )
            .into_response();
    };

    match result {
        Ok(items) => {
            let results: Vec<Value> = items
                .iter()
                .map(application::geocode::GeocodeResult::to_json)
                .collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "results": results })),
            )
                .into_response()
        }
        Err(message) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": message })),
        )
            .into_response(),
    }
}

async fn embed_lookup(Query(query): Query<VideoQuery>) -> Response {
    lookup_response(query.url, |link| {
        let parsed = schema::embed::parse_url(link).map(|embed| embed.to_value(link));
        (application::embed::lookup(link), parsed)
    })
    .await
}

type Lookup = (
    Result<Value, application::embed::LookupError>,
    Option<Value>,
);

async fn lookup_response(link: String, lookup: fn(&str) -> Lookup) -> Response {
    let result = tokio::task::spawn_blocking(move || lookup(&link)).await;
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    match result {
        Ok((Ok(value), _)) => (no_store, Json(value)).into_response(),
        Ok((Err(error @ application::embed::LookupError::Unsupported(_)), _)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            no_store,
            Json(serde_json::json!({"error": error.to_string()})),
        )
            .into_response(),
        Ok((Err(error), parsed)) => (
            StatusCode::BAD_GATEWAY,
            no_store,
            Json(serde_json::json!({"error": error.to_string(), "value": parsed})),
        )
            .into_response(),
        Err(error) => internal_error(error),
    }
}

#[derive(Deserialize)]
struct NavigationQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
}

async fn navigation_records(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Query(query): Query<NavigationQuery>,
) -> Response {
    if !state.registry.collections.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if !policy.scope_for(Action::Read).allows_any() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let limit = query.limit.unwrap_or(30).clamp(1, 50);
    let search = query.q.trim().to_lowercase();
    // ponytail: scans up to 1000 drafts in memory for filtering; a repository search query is the upgrade.
    let records = match state.service.draft_records(&record_type, 1000, 0).await {
        Ok(records) => records,
        Err(error) => return internal_error(error),
    };
    let mut matching: Vec<_> = records
        .into_iter()
        .filter(|record| {
            policy.allows_record(
                Action::Read,
                Some(&session.user_id),
                record.created_by.as_deref(),
            )
        })
        .map(|record| {
            let label = state.service.record_label(&record);
            (record, label)
        })
        .filter(|(record, label)| {
            search.is_empty()
                || label.to_lowercase().contains(&search)
                || record.id.to_lowercase().contains(&search)
        })
        .collect();
    let total = matching.len();
    matching.truncate(limit);
    let shown = matching.len();
    let ids: Vec<String> = matching
        .iter()
        .map(|(record, _)| record.id.clone())
        .collect();
    let publications = match state.service.publication(&ids).await {
        Ok(map) => map,
        Err(error) => return internal_error(error),
    };
    let mut html =
        format!("<div class='nav-record-list' data-total='{total}' data-shown='{shown}'>");
    if matching.is_empty() {
        let message = if search.is_empty() {
            "No records yet."
        } else {
            "No matching records."
        };
        html.push_str(&format!("<p class='nav-record-empty'>{message}</p>"));
    } else {
        for (record, label) in matching {
            let href = format!("/admin/records/{}/edit", record.id);
            let (status_key, status_label) = match publications.get(&record.id).map(|p| p.status) {
                Some(PublicationStatus::Published) => ("published", "Published"),
                Some(PublicationStatus::Changed) => ("changed", "Changed"),
                Some(PublicationStatus::Draft) | None => ("draft", "Draft"),
            };
            html.push_str(&format!(
                "<a class='nav-record' href='{}'><span class='nav-record__title'>{}</span><span class='nav-record__meta'><span class='nav-record__status nav-record__status--{status_key}'>{status_label}</span><small>{}</small></span></a>",
                escape_html(&href),
                escape_html(&label),
                escape_html(&record.id[..record.id.len().min(8)]),
            ));
        }
        if total > shown {
            html.push_str(&format!(
                "<p class='nav-record-more'>Showing {shown} of {total} — refine filter or open full table.</p>"
            ));
        }
    }
    html.push_str("</div>");
    Html(html).into_response()
}

async fn record_options(
    Extension(state): Extension<AppState>,
    Path(record_type): Path<String>,
    Query(query): Query<OptionsQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let search: String = query.q.chars().take(MAX_OPTION_QUERY_CHARS).collect();
    // `media:image` is the editor's target for image fields (ADR 0050).
    let (target, images_only) = match record_type.strip_suffix(":image") {
        Some(target) => (target, true),
        None => (record_type.as_str(), false),
    };
    // ponytail: filtering after the limit can return fewer images than asked;
    // a kind filter in the service query is the upgrade.
    let scan = if images_only { 50 } else { limit };
    let filter = match query
        .filter
        .as_deref()
        .map(serde_json::from_str::<Map<String, Value>>)
        .transpose()
    {
        Ok(filter) => filter.unwrap_or_default(),
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    match state
        .service
        .filtered_record_options(target, &search, scan, &filter)
        .await
    {
        Ok(options) => {
            let options: Vec<Value> = options
                .into_iter()
                .filter(|option| {
                    !images_only
                        || option
                            .mime
                            .as_deref()
                            .is_some_and(|mime| mime.starts_with("image/"))
                })
                .take(limit)
                .map(|option| {
                    let thumbnail = option
                        .mime
                        .as_deref()
                        .filter(|mime| mime.starts_with("image/"))
                        .map(|_| format!("/admin/media/{}/original", option.id));
                    {
                        let mut value = serde_json::json!({"id": option.id, "label": option.label});
                        if let Some(thumbnail) = thumbnail {
                            value["thumbnail"] = thumbnail.into();
                        }
                        value
                    }
                })
                .collect();
            ([(header::CACHE_CONTROL, "no-store")], Json(options)).into_response()
        }
        Err(ApplicationError::NotFound(_)) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

async fn preview_seo(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if editable_type(&state.registry, &record_type)
        .and_then(RecordType::seo_preset)
        .is_none()
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let id = form
        .fields
        .get("__seo_record_id")
        .map(String::as_str)
        .filter(|id| !id.is_empty());
    let (data, _) = record_data(&state.registry, &record_type, &form.fields);
    match state.service.preview_seo(&record_type, id, data).await {
        Ok(Some(preview)) => ([(header::CACHE_CONTROL, "no-store")], Json(preview)).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

fn editable_taxonomy<'a>(registry: &'a Registry, key: &str) -> Option<&'a RecordType> {
    // Older schemas can reuse keys across record kinds. The editor must share
    // the registry's lookup precedence and keep the existing admin routes.
    if registry.collections.contains_key(key)
        || registry.singletons.contains_key(key)
        || matches!(key, "assets" | "dashboard" | "login" | "logout")
    {
        return None;
    }
    registry.taxonomies.get(key)
}

fn editable_taxonomies(registry: &Registry) -> impl Iterator<Item = (&String, &RecordType)> {
    registry
        .taxonomies
        .iter()
        .filter(|(key, _)| editable_taxonomy(registry, key).is_some())
}

fn editable_type<'a>(registry: &'a Registry, key: &str) -> Option<&'a RecordType> {
    registry
        .collections
        .get(key)
        .or_else(|| registry.components.get(key))
        .or_else(|| registry.singletons.get(key))
        .or_else(|| editable_taxonomy(registry, key))
}

async fn singleton_editor(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
) -> Response {
    if !state.registry.singletons.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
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
                editor_response(&state, &record_type, None, None, &session.csrf_token, &[]).await
            }
        },
        Err(error) => internal_error(error),
    }
}

async fn record_list(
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
        match state.service.draft_records(&record_type, 2_000, 0).await {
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
    let search_q = query.get("q").map(|s| s.trim()).unwrap_or_default();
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
                    .map(|s| s.status)
                    .unwrap_or(PublicationStatus::Draft);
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
    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><p class='eyebrow'>{kind}</p><h1>{name}</h1><p>{intro}</p></div><div class='page-actions'>{}</div></div>",
        if record_type == MEDIA_TYPE {
            media::upload_form(&session.csrf_token)
        } else {
            format!(
                "<a class='button button-primary' href='/admin/{record_type_html}/new'>{} New {singular_name}</a>",
                icon(Icon::Plus)
            )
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
        content.push_str(&format!(
            "<form method='get' action='/admin/{record_type_html}' class='ui-filter-bar' role='search' aria-label='Filter {name}'>\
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
        ));
    }

    if total_unfiltered == 0 {
        if is_media {
            content.push_str(&format!(
                "<div class='empty-state'><span class='record-icon'>{}</span><h3>No media uploaded yet.</h3><p class='field-note'>Use the upload zone above to add images or documents.</p></div>",
                icon(Icon::File),
            ));
        } else {
            content.push_str(&format!(
                "<div class='empty-state'><span class='record-icon'>{}</span><h3>Nothing here yet.</h3><a class='button button-primary' href='/admin/{record_type_html}/new'>{} New {singular_name}</a></div>",
                icon(Icon::File),
                icon(Icon::Plus)
            ));
        }
    } else if page_items.is_empty() {
        content.push_str(&format!(
            "<div class='empty-state'><span class='record-icon'>{}</span><h3>No matching entries.</h3><a class='button button-secondary' href='/admin/{record_type_html}'>Clear filters</a></div>",
            icon(Icon::File),
        ));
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
                .map(|state| schedule::badge(&state.schedule))
                .unwrap_or_default();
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
            rows.push_str(&format!(
                "<tr><td><div class='record-title-cell'><input type='checkbox' name='ids' value='{id}' aria-label='Select {label_html}'><a class='record-title' href='/admin/records/{id}/edit'><span class='record-icon'>{record_icon}</span><span><strong>{label_html}</strong><small>{id}</small></span></a></div></td><td>{status_badge}{schedule_badge}</td><td><span class='record-date'>{}</span></td><td><div class='record-actions'><a class='icon-button' href='/admin/records/{id}/edit' aria-label='Edit {label_html}' title='Edit record'>{}</a></div></td></tr>",
                escape_html(&display_timestamp(&record.updated_at)),
                icon(Icon::Edit)
            ));
        }
        content.push_str(&format!(
            "<form method='post' action='/admin/{record_type_html}/bulk' data-bulk-form>\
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
        ));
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
        content.push_str(&format!(
            "<nav class='list-pagination' aria-label='Pagination'>{prev}<span class='field-note'>Page {current_page} of {total_pages}</span>{next}</nav>"
        ));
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
        Some(&record_type),
        &definition.name,
        &content,
        &session.csrf_token,
    ))
    .into_response()
}

#[derive(Deserialize)]
struct DrawerFilterQuery {
    #[serde(default)]
    filter: Option<String>,
}

async fn drawer_new_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Query(query): Query<DrawerFilterQuery>,
) -> Response {
    if editable_type(&state.registry, &record_type).is_none() {
        return StatusCode::NOT_FOUND.into_response();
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
        &session.csrf_token,
        &[],
        StatusCode::OK,
    )
    .await
}

async fn drawer_create_record(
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
            &session.csrf_token,
            &errors,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let record = match state
        .service
        .create_draft_by(&record_type, data.clone(), Some(session.user_id.clone()))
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
        if let Err(error) = state.service.publish(&record.id).await {
            if let Some(messages) = editor_error_messages(&error) {
                return drawer_form_response(
                    &state,
                    &record_type,
                    Some(&record.data),
                    Some(&record.id),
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

async fn drawer_edit_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    drawer_form_response(
        &state,
        &record.record_type,
        Some(&record.data),
        Some(&record.id),
        &session.csrf_token,
        &[],
        StatusCode::OK,
    )
    .await
}

async fn drawer_update_record(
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
            &session.csrf_token,
            &errors,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let record = match state.service.update_draft(&id, data.clone()).await {
        Ok(record) => record,
        Err(error) => {
            if let Some(messages) = editor_error_messages(&error) {
                return drawer_form_response(
                    &state,
                    &existing.record_type,
                    Some(&data),
                    Some(&existing.id),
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
        if let Err(error) = state.service.publish(&record.id).await {
            if let Some(messages) = editor_error_messages(&error) {
                return drawer_form_response(
                    &state,
                    &existing.record_type,
                    Some(&record.data),
                    Some(&record.id),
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

async fn new_record(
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
        &record_type,
        None,
        None,
        &session.csrf_token,
        &[],
        None,
        Some(&policy),
    )
    .await
}

async fn create_record(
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
            &record_type,
            Some(&data),
            None,
            &session.csrf_token,
            &input_errors,
            None,
            Some(&policy),
        )
        .await;
    }
    match state
        .service
        .create_draft_by(&record_type, data, Some(session.user_id.clone()))
        .await
    {
        Ok(record) => finish_write(&state, &session, &record, &form.intent).await,
        Err(error) => {
            render_write_error(
                &state,
                &record_type,
                None,
                &form.fields,
                &session.csrf_token,
                error,
            )
            .await
        }
    }
}

#[derive(Default, Deserialize)]
struct EditLocaleQuery {
    locale: Option<String>,
}

async fn edit_record(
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
            .map(schema::RecordType::localisation_policy)
            .unwrap_or_default();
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
                Some(&access_policy),
            )
            .await;
        }
    }
    editor::editor_response_with_policy(
        &state,
        &record.record_type,
        Some(&record.data),
        Some(&record.id),
        &session.csrf_token,
        &[],
        None,
        Some(&access_policy),
    )
    .await
}

async fn update_record(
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
            &session.csrf_token,
            &input_errors,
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
                            .repository()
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
                                if !field_def.is_localized() {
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
                        .save_translation(&id, requested_locale, payload)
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
                                        &session.csrf_token,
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
                                &session.csrf_token,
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
    match state
        .service
        .update_draft_checked(&id, data, expected_revision)
        .await
    {
        Ok(record) => {
            let actor = actor_name(&state, &session).await;
            state
                .service
                .record_audit(
                    Some(&session.user_id),
                    &actor,
                    "update",
                    &record.record_type,
                    &record.id,
                    serde_json::json!({ "revision": record.revision }),
                )
                .await;
            finish_write(&state, &session, &record, &form.intent).await
        }
        Err(error) => {
            render_write_error(
                &state,
                &current.record_type,
                Some(&id),
                &form.fields,
                &session.csrf_token,
                error,
            )
            .await
        }
    }
}

/// Saving from the editor keeps hidden and read-only values (ADR 0054).
fn keep_stored_values(registry: &Registry, record_type: &str, data: &mut Value, stored: &Value) {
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

async fn render_write_error(
    state: &AppState,
    record_type: &str,
    id: Option<&str>,
    fields: &HashMap<String, String>,
    csrf_token: &str,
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
        csrf_token,
        &messages,
    )
    .await
}

fn editor_error_messages(error: &ApplicationError) -> Option<Vec<String>> {
    match error {
        ApplicationError::Validation(errors) => {
            Some(errors.iter().map(format_field_error).collect())
        }
        ApplicationError::InvalidRelation(message) => Some(vec![message.clone()]),
        ApplicationError::PublicationConflict => Some(vec![error.to_string()]),
        ApplicationError::RevisionConflict { .. } => Some(vec![error.to_string()]),
        _ => None,
    }
}

async fn preview_record(Extension(state): Extension<AppState>, Path(id): Path<String>) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let mut response = render_template(&state, &record, RenderMode::Draft).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Publishes a just-saved draft when the form asked for it, then returns to
/// the editor with a notice for the completed action.
async fn finish_write(
    state: &AppState,
    session: &AuthenticatedSession,
    record: &storage::Record,
    intent: &str,
) -> Response {
    let id = &record.id;
    if intent != "publish" {
        return Redirect::to(&format!("/admin/records/{id}/edit?notice=saved")).into_response();
    }
    match state.service.publish_snapshot(record).await {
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
                        &session.csrf_token,
                        &messages,
                    )
                    .await
                }
                Ok(None) => StatusCode::NOT_FOUND.into_response(),
                Err(error) => internal_error(error),
            }
        }
    }
}

async fn unpublish_record(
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
    match state.service.unpublish(&id).await {
        Ok(true) => {
            Redirect::to(&format!("/admin/records/{id}/edit?notice=unpublished")).into_response()
        }
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

async fn discard_record(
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
        Err(error) => record_action_error(&state, &id, &session.csrf_token, error).await,
    }
}

async fn duplicate_record(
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
    let mut cloned_data = record.data.clone();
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
    match state
        .service
        .create_draft_by(
            &record.record_type,
            cloned_data,
            Some(session.user_id.clone()),
        )
        .await
    {
        Ok(created) => {
            let actor = actor_name(&state, &session).await;
            state
                .service
                .record_audit(
                    Some(&session.user_id),
                    &actor,
                    "record_duplicated",
                    &record.record_type,
                    &created.id,
                    serde_json::json!({ "source_id": id }),
                )
                .await;
            Redirect::to(&format!("/admin/records/{}/edit", created.id)).into_response()
        }
        Err(error) => internal_error(error),
    }
}

async fn bulk_records(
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
        let ok = match bulk_action.as_str() {
            "publish" => state.service.publish(&id).await.unwrap_or(false),
            "unpublish" => state.service.unpublish(&id).await.unwrap_or(false),
            "delete" => state
                .service
                .delete_draft_by(&id, Some(&session.user_id))
                .await
                .unwrap_or(false),
            _ => false,
        };
        if ok {
            succeeded += 1;
            state
                .service
                .record_audit(
                    Some(&session.user_id),
                    &actor,
                    &format!("bulk_{bulk_action}"),
                    &record_type,
                    &id,
                    serde_json::json!({}),
                )
                .await;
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

async fn publish_record(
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
    match state.service.publish(&id).await {
        Ok(true) => {
            let actor = actor_name(&state, &session).await;
            state
                .service
                .record_audit(
                    Some(&session.user_id),
                    &actor,
                    "publish",
                    &record_type,
                    &id,
                    serde_json::json!({}),
                )
                .await;
            if let Some(mirror) = &state.git_mirror {
                mirror.notify(format!("content({record_type}): publish {id}"));
            }
            Redirect::to(&format!("/admin/records/{id}/edit")).into_response()
        }
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => record_action_error(&state, &id, &session.csrf_token, error).await,
    }
}

async fn restore_record_revision(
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
    match state.service.restore_revision(&id, revision).await {
        Ok(restored) => {
            let actor = actor_name(&state, &session).await;
            state
                .service
                .record_audit(
                    Some(&session.user_id),
                    &actor,
                    "restore",
                    &record_type,
                    &id,
                    serde_json::json!({ "restored_from": revision, "revision": restored.revision }),
                )
                .await;
            Redirect::to(&format!("/admin/records/{id}/edit?notice=saved")).into_response()
        }
        Err(error) => record_action_error(&state, &id, &session.csrf_token, error).await,
    }
}

async fn actor_name(state: &AppState, session: &AuthenticatedSession) -> String {
    state
        .service
        .repository()
        .get_user_by_id(&session.user_id)
        .await
        .ok()
        .flatten()
        .map(|user| user.username)
        .unwrap_or_else(|| session.user_id.clone())
}

async fn command_search(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let q = query
        .get("q")
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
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
        push_workspace("Trash", "/admin/settings/trash", "Settings");
        push_workspace("Agent access (MCP)", "/admin/settings/mcp", "Settings");
        push_workspace("AI assistant", "/admin/settings/ai", "Settings");
    }
    push_workspace("Content schema", "/admin/settings/schema", "Settings");

    let mut type_items = Vec::new();
    for (key, def) in &state.registry.collections {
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
    for (key, def) in &state.registry.forms {
        if matches_q(&def.name) || matches_q(key) || matches_q("Form") {
            type_items.push(serde_json::json!({
                "title": def.name,
                "href": format!("/admin/forms/{key}"),
                "meta": "Form inbox",
            }));
        }
    }

    let mut record_items = Vec::new();
    if !q.is_empty() {
        if let Ok(hits) = state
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
                    .map(|def| def.name.as_str())
                    .unwrap_or(&hit.record_type);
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
    } else {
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

async fn audit_log_page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !session.role.can_manage_users() {
        return StatusCode::FORBIDDEN.into_response();
    }
    // ponytail: loads up to 500 audit events in memory for filtering; a repository filter query is the upgrade.
    let all_events = match state.service.list_audit_events(500, 0).await {
        Ok(events) => events,
        Err(error) => return internal_error(error),
    };
    let search_q = query.get("q").map(|s| s.trim()).unwrap_or_default();
    let actor_filter = query.get("actor").map(|s| s.trim()).unwrap_or_default();
    let action_filter = query.get("action").map(|s| s.trim()).unwrap_or_default();
    let type_filter = query.get("type").map(|s| s.trim()).unwrap_or_default();
    let page: usize = query
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1);

    let mut actors: Vec<String> = all_events
        .iter()
        .map(|e| e.actor_username.clone())
        .collect();
    actors.sort();
    actors.dedup();
    let mut actions: Vec<String> = all_events.iter().map(|e| e.action.clone()).collect();
    actions.sort();
    actions.dedup();
    let mut resource_types: Vec<String> =
        all_events.iter().map(|e| e.resource_type.clone()).collect();
    resource_types.sort();
    resource_types.dedup();

    let search_lower = search_q.to_lowercase();
    let filtered: Vec<_> = all_events
        .iter()
        .filter(|event| {
            if !actor_filter.is_empty() && event.actor_username != actor_filter {
                return false;
            }
            if !action_filter.is_empty() && event.action != action_filter {
                return false;
            }
            if !type_filter.is_empty() && event.resource_type != type_filter {
                return false;
            }
            if !search_lower.is_empty()
                && !event.actor_username.to_lowercase().contains(&search_lower)
                && !event.action.to_lowercase().contains(&search_lower)
                && !event.resource_type.to_lowercase().contains(&search_lower)
                && !event.resource_id.to_lowercase().contains(&search_lower)
            {
                return false;
            }
            true
        })
        .collect();

    const PAGE_SIZE: usize = 25;
    let total_matching = filtered.len();
    let total_pages = total_matching.div_ceil(PAGE_SIZE).max(1);
    let current_page = page.min(total_pages);
    let start = (current_page - 1) * PAGE_SIZE;
    let page_events: Vec<_> = filtered
        .iter()
        .skip(start)
        .take(PAGE_SIZE)
        .copied()
        .collect();

    let latest_time = filtered
        .first()
        .map(|event| fields::display_timestamp(&event.timestamp))
        .unwrap_or_else(|| String::from("—"));

    let mut content = String::from(
        "<div class='page-header'><div class='page-heading'><h1>Audit log</h1><p class='dashboard-subtitle'>Immutable trail of editorial publications, updates, restores, and administrative changes.</p></div></div><div class='ui-stack u-gap-large'>",
    );
    content.push_str(&ui::stat_grid(
        "Audit summary",
        &[
            ("Matching events", total_matching.to_string(), None),
            ("Unique actors", actors.len().to_string(), None),
            ("Latest event", latest_time, None),
        ],
    ));

    let has_active_filter = !search_q.is_empty()
        || !actor_filter.is_empty()
        || !action_filter.is_empty()
        || !type_filter.is_empty();
    let build_options = |values: &[String], current: &str, all_label: &str| {
        let mut out = format!("<option value=''>{all_label}</option>");
        for val in values {
            let sel = if val == current { " selected" } else { "" };
            let esc = escape_html(val);
            out.push_str(&format!("<option value='{esc}'{sel}>{esc}</option>"));
        }
        out
    };
    let reset_link = if has_active_filter {
        "<a class='button button-secondary' href='/admin/settings/audit'>Reset</a>"
    } else {
        ""
    };

    content.push_str("<section class='ui-box ui-box--flush'>");
    content.push_str(&format!(
        "<form method='get' action='/admin/settings/audit' class='ui-filter-bar' role='search' aria-label='Filter audit events'>\
        <input class='ui-input ui-filter-bar__search' type='search' name='q' value='{}' placeholder='Search actor, action, or resource…' aria-label='Search audit events'>\
        <select class='ui-select ui-filter-bar__select' name='actor' aria-label='Filter by actor'>{}</select>\
        <select class='ui-select ui-filter-bar__select' name='action' aria-label='Filter by action'>{}</select>\
        <select class='ui-select ui-filter-bar__select' name='type' aria-label='Filter by resource type'>{}</select>\
        <button type='submit' class='button button-secondary'>Filter</button>{reset_link}</form>",
        escape_html(search_q),
        build_options(&actors, actor_filter, "All actors"),
        build_options(&actions, action_filter, "All actions"),
        build_options(&resource_types, type_filter, "All types"),
    ));

    if page_events.is_empty() {
        let msg = if all_events.is_empty() {
            "No audit events recorded yet."
        } else {
            "No audit events match your current filters."
        };
        content.push_str(&format!(
            "<div class='ui-panel-body'><p class='field-note'>{msg}</p></div>"
        ));
    } else {
        let mut rows = String::new();
        for event in page_events {
            let time = fields::display_timestamp(&event.timestamp);
            rows.push_str(&format!(
                "<tr><td class='ui-table__cell--mono'>{}</td><td><strong>{}</strong></td><td>{}</td><td class='ui-table__cell--mono'><code>{}/{}</code></td></tr>",
                escape_html(&time),
                escape_html(&event.actor_username),
                ui::badge(&event.action, ui::BadgeTone::Neutral),
                escape_html(&event.resource_type),
                escape_html(&event.resource_id),
            ));
        }
        content.push_str(&ui::data_table(
            "ui-table",
            &["Time", "Actor", "Action", "Resource"],
            &rows,
        ));
        if total_pages > 1 {
            let page_url = |target: usize| {
                format!(
                    "/admin/settings/audit?q={}&actor={}&action={}&type={}&page={target}",
                    escape_html(search_q),
                    escape_html(actor_filter),
                    escape_html(action_filter),
                    escape_html(type_filter),
                )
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
                String::from(
                    "<span class='button button-secondary' aria-disabled='true'>Next</span>",
                )
            };
            content.push_str(&format!(
                "<nav class='list-pagination' aria-label='Pagination'>{prev}<span class='field-note'>Page {current_page} of {total_pages}</span>{next}</nav>"
            ));
        }
    }
    content.push_str("</section></div>");

    Html(admin_page(
        &state.registry,
        Some("/settings/audit"),
        "Audit log",
        &content,
        &session.csrf_token,
    ))
    .into_response()
}

async fn record_action_error(
    state: &AppState,
    id: &str,
    csrf_token: &str,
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
                csrf_token,
                &messages,
            )
            .await
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

async fn logout(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Err(error) = state
        .service
        .repository()
        .delete_session(&session.token_hash)
        .await
    {
        return internal_error(error);
    }
    let mut response = Redirect::to("/admin/login").into_response();
    let cookie = session_cookie("", false, state.secure_cookie);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

async fn public_record(
    Extension(state): Extension<AppState>,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    if !state.public_html_enabled || state.registry.components.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let record = match state.service.public_record(&id).await {
        Ok(Some(record)) if record.record_type == record_type => record,
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let mut response = render_template(&state, &record, RenderMode::Published).await;
    // Signal deprecation of built-in public HTML routes (ADR 0071).
    response
        .headers_mut()
        .insert("deprecation", HeaderValue::from_static("true"));
    response.headers_mut().insert(
        header::LINK,
        HeaderValue::from_static("</api/v1>; rel=\"successor-version\""),
    );
    response
}

async fn render_template(state: &AppState, record: &storage::Record, mode: RenderMode) -> Response {
    let source = match tokio::fs::read_to_string(&state.template_path).await {
        Ok(source) => source,
        Err(error) => {
            eprintln!(
                "failed to read template {}: {error}",
                state.template_path.display()
            );
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    match state
        .service
        .render_composition(&source, record, mode)
        .await
    {
        Ok(html) => Html(html).into_response(),
        Err(error) => {
            eprintln!("failed to render template: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn internal_error(error: impl std::fmt::Display) -> Response {
    eprintln!("request failed: {error}");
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

fn random_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)?;
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then(|| value.to_string()))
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
mod tests {
    use super::*;
    use crate::graphql::{MutationRoot, QueryRoot};
    use async_graphql::{EmptySubscription, Schema};
    use axum::{body::to_bytes, http::Request as HttpRequest};
    use std::sync::atomic::{AtomicU64, Ordering};
    use storage::{sqlite::SqliteRepository, Repository};
    use tower::ServiceExt;

    #[tokio::test]
    async fn media_uploads_are_checked_and_originals_follow_publication() {
        let root = std::env::temp_dir().join(format!("seder-admin-media-{}", std::process::id()));
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      image: {type: relation, to: media}\n      cover: {type: image}\n",
            )
            .unwrap(),
        );
        let repository: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(
            application::ContentService::new(registry.clone(), repository).with_media_store(
                application::media::MediaStore::new(&root, 1024)
                    .with_derivatives(application::media::DEFAULT_PRESETS)
                    .unwrap(),
            ),
        );
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(registry.clone())
            .data(service.clone())
            .finish();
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
        let state = AppState::new(
            service.clone(),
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
        async fn send(
            router: &Router,
            request: HttpRequest<Body>,
        ) -> (StatusCode, HeaderMap, Vec<u8>) {
            let response = router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let headers = response.headers().clone();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, headers, body.to_vec())
        }
        let (_, headers, _) = send(
            &router,
            HttpRequest::builder()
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
            HttpRequest::builder()
                .uri(uri)
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap()
        };
        let (status, _, page) = send(&router, get("/admin/media")).await;
        assert_eq!(status, StatusCode::OK);
        let page = String::from_utf8(page).unwrap();
        assert!(page.contains("action='/admin/media/upload' enctype='multipart/form-data'"));
        assert!(page.contains("data-nav-group='library'"));
        let csrf = page
            .split_once("name='csrf_token' value='")
            .and_then(|(_, rest)| rest.split_once('\''))
            .unwrap()
            .0
            .to_string();
        let upload = |csrf: &str, name: &str, bytes: &[u8]| {
            let mut body = format!(
                "--b\r\ncontent-disposition: form-data; name=\"csrf_token\"\r\n\r\n{csrf}\r\n--b\r\ncontent-disposition: form-data; name=\"file\"; filename=\"{name}\"\r\ncontent-type: text/plain\r\n\r\n"
            )
            .into_bytes();
            body.extend_from_slice(bytes);
            body.extend_from_slice(b"\r\n--b--\r\n");
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/media/upload")
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
                .body(Body::from(body))
                .unwrap()
        };
        let png = {
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                3,
                2,
                image::Rgba([9, 99, 199, 255]),
            ))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
            bytes
        };
        let png = png.as_slice();

        let (status, _, _) = send(&router, upload("wrong", "a.png", png)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, headers, _) = send(&router, upload(&csrf, "a.exe", b"MZ")).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(headers[header::LOCATION]
            .to_str()
            .unwrap()
            .starts_with("/admin/media?upload_error=Upload%20a%20JPEG"));
        let (_, _, page) = send(&router, get(headers[header::LOCATION].to_str().unwrap())).await;
        assert!(String::from_utf8(page)
            .unwrap()
            .contains("Upload a JPEG, PNG"));
        let (_, headers, _) = send(&router, upload(&csrf, "big.png", &[0x89; 2048])).await;
        assert!(headers[header::LOCATION]
            .to_str()
            .unwrap()
            .contains("larger"));

        // The client's declared type is ignored; the content decides.
        let (status, headers, _) = send(&router, upload(&csrf, "Łódź map.png", png)).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let id = headers[header::LOCATION]
            .to_str()
            .unwrap()
            .strip_prefix("/admin/records/")
            .and_then(|path| path.strip_suffix("/edit?notice=uploaded"))
            .unwrap()
            .to_string();
        let (_, _, edit) = send(&router, get(&format!("/admin/records/{id}/edit"))).await;
        let edit = String::from_utf8(edit).unwrap();
        assert!(edit.contains("data-focal-picker"));
        assert!(edit.contains(&format!("/media/{id}/original.png")));
        assert!(!edit.contains("name='mime'"));

        let public = |uri: String| HttpRequest::builder().uri(uri).body(Body::empty()).unwrap();
        let (status, headers, body) =
            send(&router, public(format!("/media/{id}/original.png"))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, png);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains("filename*=UTF-8''%C5%81%C3%B3d%C5%BA%20map.png"));
        for missing in [
            format!("/media/{id}/original.jpg"),
            "/media/zz/original.png".to_string(),
        ] {
            assert_eq!(
                send(&router, public(missing)).await.0,
                StatusCode::NOT_FOUND
            );
        }
        assert_eq!(
            send(&router, public(format!("/admin/media/{id}/original")))
                .await
                .0,
            StatusCode::SEE_OTHER
        );

        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
        let (_, headers, _) = send(&router, upload(&csrf, "x.svg", svg)).await;
        let svg_id = headers[header::LOCATION]
            .to_str()
            .unwrap()
            .split('/')
            .nth(3)
            .unwrap()
            .to_string();
        let (_, headers, _) = send(&router, public(format!("/media/{svg_id}/original.svg"))).await;
        assert!(headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .starts_with("sandbox"));

        // Derivatives (ADR 0052): format from the extension, validators pass through.
        let (status, headers, body) = send(&router, public(format!("/media/{id}/card.webp"))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/webp");
        assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=3600");
        assert_eq!(image::load_from_memory(&body).unwrap().width(), 800);
        let etag = headers[header::ETAG].clone();
        let conditional = HttpRequest::builder()
            .uri(format!("/media/{id}/card.webp"))
            .header(header::IF_NONE_MATCH, etag)
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&router, conditional).await.0, StatusCode::NOT_MODIFIED);
        for missing in [
            format!("/media/{id}/card.gif"),
            format!("/media/{id}/poster.webp"),
            format!("/media/{svg_id}/card.webp"),
        ] {
            assert_eq!(
                send(&router, public(missing.clone())).await.0,
                StatusCode::NOT_FOUND,
                "{missing}"
            );
        }
        let (_, _, list) = send(&router, get("/admin/media")).await;
        assert!(String::from_utf8(list)
            .unwrap()
            .contains(&format!("/admin/media/{id}/thumb.webp")));

        let (_, headers, _) = send(&router, upload(&csrf, "c.pdf", b"%PDF-1.7\n")).await;
        let pdf_id = headers[header::LOCATION]
            .to_str()
            .unwrap()
            .split('/')
            .nth(3)
            .unwrap()
            .to_string();
        let options = |kind: &str| {
            let router = router.clone();
            let request = get(&format!("/admin/{kind}/options"));
            async move {
                let (status, _, body) = send(&router, request).await;
                assert_eq!(status, StatusCode::OK);
                serde_json::from_slice::<Vec<Value>>(&body).unwrap()
            }
        };
        let images = options("media:image").await;
        assert!(images.iter().all(|option| option["id"] != pdf_id.as_str()));
        assert!(images.iter().any(|option| option["id"] == id.as_str()
            && option["thumbnail"] == format!("/admin/media/{id}/original").as_str()));
        let files = options("media").await;
        assert!(files
            .iter()
            .any(|option| option["id"] == pdf_id.as_str() && option.get("thumbnail").is_none()));
        let (_, _, new_page) = send(&router, get("/admin/pages/new")).await;
        let new_page = String::from_utf8(new_page).unwrap();
        assert!(new_page.contains("data-reference-type='media:image'"));
        assert!(new_page.contains("data-reference-type='media'"));

        service.unpublish(&id).await.unwrap();
        assert_eq!(
            send(&router, public(format!("/media/{id}/original.png")))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            send(&router, public(format!("/media/{id}/card.webp")))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let (status, headers, _) =
            send(&router, get(&format!("/admin/media/{id}/thumb.webp"))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
        let (status, headers, _) = send(&router, get(&format!("/admin/media/{id}/original"))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(
            send(&router, get("/admin/media/new")).await.0,
            StatusCode::SEE_OTHER
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn vocabularies_keep_existing_type_and_route_precedence() {
        let registry = Registry::from_yaml(
            r#"
collections:
  articles: {name: Articles, singular_name: Article, fields: {}}
singletons:
  settings: {name: Settings, singular_name: Settings, fields: {}}
taxonomies:
  articles: {name: Article terms, singular_name: Article term, fields: {}}
  settings: {name: Settings terms, singular_name: Settings term, fields: {}}
  dashboard: {name: Dashboard terms, singular_name: Dashboard term, fields: {}}
  assets: {name: Assets, singular_name: Asset, fields: {}}
  topics: {name: Topics, singular_name: Topic, fields: {}}
"#,
        )
        .unwrap();

        let keys: Vec<_> = editable_taxonomies(&registry)
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(keys, ["topics"]);
        assert_eq!(
            editable_type(&registry, "articles").map(|definition| definition.name.as_str()),
            Some("Articles")
        );
        assert_eq!(
            editable_type(&registry, "settings").map(|definition| definition.name.as_str()),
            Some("Settings")
        );
    }

    #[test]
    fn rich_text_editor_is_not_wrapped_in_a_label() {
        // A wrapping label forwards clicks in the editor to the first toolbar button.
        let mut page = String::new();
        let value = serde_json::json!({"type": "doc", "content": [{"type": "paragraph"}]});
        render_editor_field(
            &mut page,
            "body",
            &Field::Richtext {
                required: false,
                localized: false,
                searchable: false,
                admin: None,
            },
            Some(&value),
            None,
            &[],
        );
        // Only the image panel's own inputs may have labels; nothing wraps the surface.
        let before_panel = page.split("data-rich-image ").next().unwrap_or_default();
        assert!(!before_panel.contains("<label"));
        assert!(!page
            .split("data-rich-surface")
            .next()
            .unwrap_or_default()
            .contains("<label class='field"));
        assert!(page.contains("aria-labelledby='body-label'"));
        assert!(page.contains("&quot;paragraph&quot;"));
    }

    #[test]
    fn json_tree_escapes_values_and_folds_deep_containers() {
        let tree = ui::json_tree(
            &serde_json::json!({"a<b": "</script>", "list": [1, true, null], "deep": {"x": {}}}),
            1,
        );
        assert!(tree.contains("&quot;a&lt;b&quot;"));
        assert!(tree.contains("&quot;&lt;/script&gt;&quot;"));
        assert!(tree.contains("3 items"));
        assert_eq!(tree.matches("<details class='json-node' open>").count(), 1);
        assert!(tree.contains("{}"));
    }

    #[test]
    fn escape_html_encodes_markup_and_quotes() {
        assert_eq!(
            escape_html("<img src='x'>&"),
            "&lt;img src=&#x27;x&#x27;&gt;&amp;"
        );
    }

    #[test]
    fn timestamps_use_a_readable_utc_date() {
        assert_eq!(display_timestamp("0"), "01 Jan 1970 · 00:00 UTC");
        assert_eq!(display_timestamp("1784793293"), "23 Jul 2026 · 07:54 UTC");
        assert_eq!(display_timestamp("not-a-date"), "not-a-date");
    }

    #[test]
    fn csrf_comparison_rejects_mismatch_and_accepts_equal_values() {
        assert!(csrf_valid("token", "token"));
        assert!(!csrf_valid("token", "other"));
    }

    #[test]
    fn textarea_and_select_forms_round_trip_values_and_escape_option_labels() {
        let registry = Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      summary:\n        type: textarea\n        max_length: 80\n      status:\n        type: select\n        options:\n          draft: Draft\n          live: 'Live & public'\n        default: draft\n",
        )
        .unwrap();
        let form = HashMap::from([
            ("summary".to_string(), "First line\nSecond line".to_string()),
            ("status".to_string(), "live".to_string()),
        ]);
        let (data, errors) = record_data(&registry, "articles", &form);
        assert!(errors.is_empty());
        assert_eq!(data["summary"], "First line\nSecond line");
        assert_eq!(data["status"], "live");

        let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
        assert!(page.contains("<textarea id='summary' name='summary' maxlength='80'>"));
        assert!(page.contains("value='live' selected>Live &amp; public"));
    }

    #[test]
    fn publishing_scalar_forms_parse_render_and_preserve_invalid_values() {
        let registry = Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n      slug:\n        type: slug\n        uses: title\n        max_length: 80\n      publication_date:\n        type: date\n      published_at:\n        type: datetime\n      rating:\n        type: number\n        min: 0\n        max: 5\n      sections:\n        type: collection\n        fields:\n          slug:\n            type: slug\n          publication_date:\n            type: date\n          rating:\n            type: number\n",
        )
        .unwrap();
        let form = HashMap::from([
            ("title".to_string(), "Zażółć gęślą jaźń".to_string()),
            ("slug".to_string(), String::new()),
            ("publication_date".to_string(), "2026-12-13".to_string()),
            ("published_at".to_string(), "2026-12-13T10:15".to_string()),
            ("rating".to_string(), "4.5".to_string()),
            ("sections.0.__present".to_string(), "true".to_string()),
            ("sections.0.slug".to_string(), "Déjà vu".to_string()),
            (
                "sections.0.publication_date".to_string(),
                "2026-12-13".to_string(),
            ),
            ("sections.0.rating".to_string(), "2.5".to_string()),
        ]);
        let (data, errors) = record_data(&registry, "articles", &form);
        assert!(errors.is_empty());
        assert_eq!(data["slug"], "");
        assert_eq!(data["published_at"], "2026-12-13T10:15:00Z");
        assert_eq!(data["rating"], 4.5);
        assert_eq!(data["sections"][0]["rating"], 2.5);

        let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
        assert!(page.contains("data-slug-source='title'"));
        assert!(page.contains("data-slug-generate hidden><span>Generate from title</span>"));
        assert!(page.contains("maxlength='80'"));
        assert!(page.contains("type='date' id='publication_date' name='publication_date'"));
        assert!(page.contains("type='datetime-local' id='published_at' name='published_at'"));
        assert!(page.contains("value='2026-12-13T10:15:00'"));
        assert!(page.contains(
            "type='number' id='rating' name='rating' value='4.5' step='any' min='0' max='5'"
        ));
        assert!(page.contains("(UTC)"));
        assert!(page.contains(
            "type='date' id='sections.0.publication_date' name='sections.0.publication_date'"
        ));

        let invalid = HashMap::from([
            ("published_at".to_string(), "not-a-date".to_string()),
            ("rating".to_string(), "not-a-number".to_string()),
            ("sections.4.__present".to_string(), "true".to_string()),
            ("sections.4.rating".to_string(), "not-a-score".to_string()),
        ]);
        let (data, errors) = record_data(&registry, "articles", &invalid);
        assert_eq!(errors.len(), 3);
        assert_eq!(data["published_at"], "not-a-date");
        assert_eq!(data["rating"], "not-a-number");
        assert_eq!(data["sections"][0]["rating"], "not-a-score");
        let page = render_editor(
            &registry,
            "articles",
            Some(&data),
            None,
            "csrf",
            &errors,
            "",
        );
        assert!(
            page.contains("type='text' id='published_at' name='published_at' value='not-a-date'")
        );
        assert!(page.contains("type='text' id='rating' name='rating' value='not-a-number'"));
        assert!(page.contains("name='sections.0.rating' value='not-a-score' aria-invalid='true' aria-describedby='sections.0.rating-error'"));
    }

    #[test]
    fn relation_forms_preserve_order_duplicates_and_optional_shapes() {
        let registry = Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      related: {type: relation, to: articles, multiple: true}
      missing: {type: relation, to: articles, multiple: true}
      unknown: {type: relation, to: articles, multiple: true}
      empty: {type: relation, to: articles, multiple: true}
      body:
        type: block
        blocks:
          text:
            fields:
              related: {type: relation, to: articles, multiple: true}
"#,
        )
        .unwrap();
        let form: HashMap<_, _> = [
            ("related.__relations", "array"),
            ("related.8.__present", "true"),
            ("related.8.__record", "beta"),
            ("related.2.__present", "true"),
            ("related.2.__record", "alpha"),
            ("related.9.__present", "true"),
            ("related.9.__record", "alpha"),
            ("related.10.__present", "true"),
            ("related.10.__record", ""),
            ("missing.__relations", "absent"),
            ("unknown.__relations", "null"),
            ("empty.__relations", "array"),
            ("body.1.__present", "true"),
            ("body.1.__type", "text"),
            ("body.1.data.related.__relations", "array"),
            ("body.1.data.related.0.__present", "true"),
            ("body.1.data.related.0.__record", "<invalid ID>"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
        let (data, errors) = record_data(&registry, "articles", &form);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            data["related"],
            serde_json::json!(["alpha", "beta", "alpha"])
        );
        assert!(data.get("missing").is_none());
        assert_eq!(data.get("unknown"), Some(&Value::Null));
        assert_eq!(data["empty"], serde_json::json!([]));
        assert_eq!(
            data["body"][0]["data"]["related"],
            serde_json::json!(["<invalid ID>"])
        );
        let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
        assert!(page.contains("name='body.0.data.related.0.__record' value='&lt;invalid ID&gt;'"));

        let legacy = HashMap::from([("related".to_string(), r#"["beta","alpha"]"#.to_string())]);
        let (data, errors) = record_data(&registry, "articles", &legacy);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(data["related"], serde_json::json!(["beta", "alpha"]));
    }

    #[test]
    fn multiple_select_forms_preserve_order_and_distinguish_empty_from_omitted() {
        let registry = Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      topics:
        type: select
        multiple: true
        options: {news: News, guide: 'Guide & help'}
        default: [news]
      sections:
        type: collection
        fields:
          topics:
            type: select
            multiple: true
            options: {news: News, guide: Guide}
"#,
        )
        .unwrap();
        let form = HashMap::from([
            ("topics.__choices".to_string(), "true".to_string()),
            ("topics.__choice.10".to_string(), "news".to_string()),
            ("topics.__choice.2".to_string(), "guide".to_string()),
            ("sections.0.__present".to_string(), "true".to_string()),
            (
                "sections.0.topics.__choices".to_string(),
                "true".to_string(),
            ),
        ]);
        let (data, errors) = record_data(&registry, "articles", &form);
        assert!(errors.is_empty());
        assert_eq!(data["topics"], serde_json::json!(["guide", "news"]));
        assert_eq!(data["sections"][0]["topics"], serde_json::json!([]));
        let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
        assert!(page.contains("name='topics.__choice.0' value='guide' checked"));
        assert!(page.contains("Guide &amp; help"));
        assert!(page.contains("name='sections.0.topics.__choice.0' value='news'>"));

        let empty = HashMap::from([("topics.__choices".to_string(), "true".to_string())]);
        let (data, _) = record_data(&registry, "articles", &empty);
        assert_eq!(data["topics"], serde_json::json!([]));
        let (data, _) = record_data(&registry, "articles", &HashMap::new());
        assert!(data.get("topics").is_none());
    }

    #[test]
    fn collection_editor_preserves_order_and_exposes_item_controls() {
        let registry = Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      sections:\n        type: collection\n        limit: 3\n        fields:\n          heading:\n            type: text\n            required: true\n          featured:\n            type: boolean\n",
        )
        .unwrap();
        let form = HashMap::from([
            ("sections.1.__present".to_string(), "true".to_string()),
            ("sections.1.heading".to_string(), "Second".to_string()),
            ("sections.0.heading".to_string(), "First".to_string()),
            ("sections.0.__present".to_string(), "true".to_string()),
            (
                "sections.0.featured_present".to_string(),
                "true".to_string(),
            ),
            ("sections.0.featured".to_string(), "on".to_string()),
        ]);
        let (data, errors) = record_data(&registry, "pages", &form);
        assert!(errors.is_empty());
        assert_eq!(data["sections"][0]["heading"], "First");
        assert_eq!(data["sections"][0]["featured"], true);
        assert_eq!(data["sections"][1]["heading"], "Second");

        let page = render_editor(&registry, "pages", Some(&data), None, "csrf", &[], "");
        assert!(page.contains("data-limit='3'"));
        assert!(page.contains("data-collection-action='add'"));
        assert!(page.contains("data-collection-action='remove'"));
        assert!(page.contains("data-collection-action='up'"));
        assert!(page.contains("data-collection-action='down'"));
        assert!(page.contains("sections.0.heading"));
    }

    #[tokio::test]
    async fn administrator_can_create_preview_publish_and_keep_content_after_restart() {
        static NEXT_DB: AtomicU64 = AtomicU64::new(1);
        let database_path = std::env::temp_dir().join(format!(
            "seder-admin-{}-{}.db",
            std::process::id(),
            NEXT_DB.fetch_add(1, Ordering::Relaxed)
        ));
        let database_url = database_path.to_string_lossy().into_owned();
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      featured:
        type: boolean
        default: true
      views:
        type: integer
        min: 0
      email:
        type: email
      author: {type: relation, to: authors}
      contributors: {type: relation, to: authors, multiple: true}
      sections:
        type: collection
        limit: 3
        fields:
          heading:
            type: text
            required: true
          website:
            type: url
            default: "https://example.com"
          author: {type: relation, to: authors}
          contributors: {type: relation, to: authors, multiple: true}
      body_blocks:
        type: block
        blocks:
          text:
            fields:
              content: {type: textarea, required: true}
          quote:
            fields:
              content: {type: textarea, required: true}
              attribution: {type: text}
              source: {type: relation, to: authors}
              contributors: {type: relation, to: authors, multiple: true}
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text}
"#,
            )
            .unwrap(),
        );
        let repository = SqliteRepository::connect(&database_url).await.unwrap();
        let repository: Arc<dyn Repository> = Arc::new(repository);
        let service = Arc::new(application::ContentService::new(
            registry.clone(),
            repository.clone(),
        ));
        let author = service
            .create_draft("authors", serde_json::json!({"name": "Ada & <friends>"}))
            .await
            .unwrap();
        let unrelated = service
            .create_draft("articles", serde_json::json!({"title": "Unrelated draft"}))
            .await
            .unwrap();
        assert!(service.public_record(&author.id).await.unwrap().is_none());
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(registry.clone())
            .data(service.clone())
            .finish();
        let password_hash = {
            use argon2::{
                password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
                Argon2,
            };
            Argon2::default()
                .hash_password(b"test-admin-password", &SaltString::generate(&mut OsRng))
                .unwrap()
                .to_string()
        };
        let state = AppState::new(
            service,
            registry.clone(),
            graphql_schema,
            Some("write-token".to_string()),
            Some(AdminCredentials {
                username: "admin".to_string(),
                password_hash,
            }),
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../themes/default/templates/record.html"),
            false,
        );
        for (enabled, status) in [(false, StatusCode::NOT_FOUND), (true, StatusCode::OK)] {
            let catalogue = auth_router(state.clone(), enabled)
                .oneshot(
                    HttpRequest::builder()
                        .uri("/design-system")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(catalogue.status(), status);
            if enabled {
                let page = to_bytes(catalogue.into_body(), usize::MAX).await.unwrap();
                let page = std::str::from_utf8(&page).unwrap();
                assert!(page.contains("Component catalogue"));
                assert!(page.contains("data-story-link"));
                assert!(page.contains("Copy HTML"));
                assert!(page.contains("Layout primitives"));
                assert!(page.contains("data-collection-action='up'"));
                assert!(!page.contains("<form"));
            }
        }
        let router = auth_router(state, false);

        let unauthenticated = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/articles/new")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthenticated.status(), StatusCode::SEE_OTHER);

        let styles = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/assets/admin.css")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(styles.status(), StatusCode::OK);
        let styles = to_bytes(styles.into_body(), usize::MAX).await.unwrap();
        let styles = String::from_utf8(styles.to_vec()).unwrap();
        assert!(styles.contains("data-theme='dark'"));

        let login = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/login")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from("username=admin&password=test-admin-password"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::SEE_OTHER);
        let cookie = login
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        let dashboard = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/dashboard")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dashboard.status(), StatusCode::OK);
        let dashboard = to_bytes(dashboard.into_body(), usize::MAX).await.unwrap();
        let dashboard = String::from_utf8(dashboard.to_vec()).unwrap();
        assert!(dashboard.contains("/admin/assets/admin.css"));
        assert!(dashboard.contains("class='admin-shell'"));

        let new_record = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/articles/new")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(new_record.status(), StatusCode::OK);
        assert_eq!(new_record.headers()[header::CACHE_CONTROL], "no-store");
        let page = to_bytes(new_record.into_body(), usize::MAX).await.unwrap();
        let page = String::from_utf8(page.to_vec()).unwrap();
        assert!(page.contains("data-collection-action='add'"));
        assert!(page.contains("name='email' value='' inputmode='email'"));
        assert!(page.contains("value='https://example.com' inputmode='url'"));
        assert!(page.contains("data-block-template='quote'"));
        let author_list = relation_datalist_id("authors");
        assert_eq!(
            page.matches(&format!("<datalist id='{author_list}'>"))
                .count(),
            1
        );
        assert!(page.contains(&format!("name='author' value='' list='{author_list}'")));
        assert!(page.contains(&format!(
            "name='sections.__INDEX__.author' value='' list='{author_list}'"
        )));
        assert!(page.contains(&format!(
            "name='body_blocks.__INDEX__.data.source' value='' list='{author_list}'"
        )));
        assert!(page.contains(&format!(
            "name='body_blocks.__INDEX__.data.contributors.__INDEX__.__record' value='' list='{author_list}'"
        )));
        assert!(page.contains(&format!(
            "<option value='{}'>Ada &amp; &lt;friends&gt;</option>",
            author.id
        )));
        assert!(!page.contains("Unrelated draft"));
        assert!(page.contains("<form method='post' action='/admin/articles' class='editor-grid' id='editor-form' data-editor-form>"));
        let marker = "name='csrf_token' value='";
        let csrf_token = page
            .split_once(marker)
            .and_then(|(_, tail)| tail.split_once('\''))
            .map(|(value, _)| value)
            .unwrap();

        let stale_draft = repository.create(&storage::CreateRecord {
            record_type: "articles".to_string(),
            data: serde_json::json!({"title": "Stale draft", "body_blocks": [
                {"type": "quote", "data": {"content": "Preserve draft", "source": "unavailable"}}
            ]}),
            locale: None,
            base_id: None,
            created_by: None,
        }).await.unwrap();
        let publish_error = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri(format!("/admin/records/{}/publish", stale_draft.id))
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("csrf_token={csrf_token}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(publish_error.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let publish_error = to_bytes(publish_error.into_body(), usize::MAX)
            .await
            .unwrap();
        let publish_error = std::str::from_utf8(&publish_error).unwrap();
        assert!(publish_error.contains("body_blocks[0].data.source"));
        assert!(publish_error.contains("Preserve draft"));
        assert!(repository
            .read_published(&stale_draft.id)
            .await
            .unwrap()
            .is_none());
        drop(repository);

        let invalid_blocks = "body_blocks.3.__present=true&body_blocks.3.__type=text&body_blocks.3.data.content=Opening&body_blocks.6.__present=true&body_blocks.6.__type=quote&body_blocks.6.data.attribution=Ada";
        let invalid_form = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf_token}&title=Invalid&featured_present=true&featured=true&views=-1&email=Editor%20%3Ceditor%40example.com%3E&sections.0.__present=true&sections.0.heading=Intro&sections.0.website=ftp%3A%2F%2Fexample.com&{invalid_blocks}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(invalid_form.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let invalid_page = to_bytes(invalid_form.into_body(), usize::MAX)
            .await
            .unwrap();
        let invalid_page = String::from_utf8(invalid_page.to_vec()).unwrap();
        assert!(invalid_page.contains("name='featured' value='true' checked"));
        assert!(invalid_page.contains("email: expected a valid email address"));
        assert!(
            invalid_page.contains("sections[0].website: expected an absolute HTTP or HTTPS URL")
        );
        assert!(invalid_page.contains("name='email' value='Editor &lt;editor@example.com&gt;'"));
        assert!(invalid_page.contains("name='sections.0.website' value='ftp://example.com'"));
        assert!(invalid_page.contains("body_blocks[1].data.content: required field missing"));
        assert!(invalid_page.contains("name='body_blocks.0.data.content'>Opening"));
        assert!(invalid_page.contains("name='body_blocks.1.data.attribution' value='Ada'"));

        let invalid_relation = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf_token}&title=Invalid+relation&author={}",
                        unrelated.id
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(invalid_relation.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let invalid_relation = to_bytes(invalid_relation.into_body(), usize::MAX)
            .await
            .unwrap();
        let invalid_relation = std::str::from_utf8(&invalid_relation).unwrap();
        assert!(invalid_relation.contains("field &#x27;author&#x27; references"));
        assert!(invalid_relation.contains(&format!("name='author' value='{}'", unrelated.id)));
        assert!(invalid_relation.contains("Ada &amp; &lt;friends&gt;"));

        let missing_csrf = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from("csrf_token=&title=forged"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_csrf.status(), StatusCode::FORBIDDEN);

        let author_id = &author.id;
        let valid_blocks = format!("{invalid_blocks}&body_blocks.6.data.content=Keep%20going&body_blocks.6.data.source={author_id}&body_blocks.6.data.contributors.__relations=array&body_blocks.6.data.contributors.4.__present=true&body_blocks.6.data.contributors.4.__record={author_id}&body_blocks.9.__present=true&body_blocks.9.__type=text&body_blocks.9.data.content=Closing");
        let references = format!("contributors.__relations=array&contributors.0.__present=true&contributors.0.__record={author_id}&sections.0.contributors.__relations=array&sections.0.contributors.2.__present=true&sections.0.contributors.2.__record={author_id}");
        let create = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf_token}&title=%3Cscript%3Ehello%3C%2Fscript%3E&email=Editor%2BNews%40B%C3%BCcher.example&author={author_id}&sections.0.__present=true&sections.0.heading=Intro&sections.0.author={author_id}&sections.0.website=HTTPS%3A%2F%2FB%C3%BCcher.example%2F%C3%9Cber&sections.1.__present=true&sections.1.heading=Details&sections.1.website=&{valid_blocks}&{references}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create.status(), StatusCode::SEE_OTHER);
        let location = create
            .headers()
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap();
        let record_id = location
            .strip_prefix("/admin/records/")
            .and_then(|path| path.strip_suffix("/edit?notice=saved"))
            .unwrap();

        let hidden_record_query = serde_json::json!({
            "query": format!("query {{ getDocument(id: \"{record_id}\") {{ id }} }}")
        });
        let hidden_record = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(hidden_record_query.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let hidden_record_body = to_bytes(hidden_record.into_body(), usize::MAX)
            .await
            .unwrap();
        let hidden_record_body = String::from_utf8(hidden_record_body.to_vec()).unwrap();
        assert!(hidden_record_body.contains("\"getDocument\":null"));

        let blocked_mutation = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "query": "mutation { createDocument(type: \"articles\", data: {title: \"unauthorised\"}) { id } }"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let blocked_body = to_bytes(blocked_mutation.into_body(), usize::MAX)
            .await
            .unwrap();
        let blocked_body = String::from_utf8(blocked_body.to_vec()).unwrap();
        assert!(blocked_body.contains("Bearer token with content write access required"));

        let preview = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(format!("/admin/records/{record_id}/preview"))
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(preview.status(), StatusCode::OK);
        let preview_html = to_bytes(preview.into_body(), usize::MAX).await.unwrap();
        let preview_html = String::from_utf8(preview_html.to_vec()).unwrap();
        assert!(preview_html.contains("&lt;script&gt;hello"));
        assert!(preview_html.contains("<p>Opening</p>"));
        assert!(preview_html.contains("<blockquote>Keep going</blockquote>"));
        assert!(preview_html.contains("<p>Closing</p>"));
        assert!(preview_html.find("<p>Opening") < preview_html.find("<blockquote>Keep going"));
        assert!(preview_html.find("<blockquote>Keep going") < preview_html.find("<p>Closing"));

        let public_before_publish = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(format!("/articles/{record_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(public_before_publish.status(), StatusCode::NOT_FOUND);

        let publish = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri(format!("/admin/records/{record_id}/publish"))
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("csrf_token={csrf_token}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(publish.status(), StatusCode::SEE_OTHER);

        let public = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(format!("/articles/{record_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(public.status(), StatusCode::OK);
        let html = to_bytes(public.into_body(), usize::MAX).await.unwrap();
        let html = String::from_utf8(html.to_vec()).unwrap();
        assert!(html.contains("&lt;script&gt;hello"));
        assert!(!html.contains("<script>hello"));

        let visible_record_query = serde_json::json!({
            "query": format!("query {{ getDocument(id: \"{record_id}\") {{ id data }} }}")
        });
        let visible_record = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(visible_record_query.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let visible_record_body = to_bytes(visible_record.into_body(), usize::MAX)
            .await
            .unwrap();
        let visible_record_body = String::from_utf8(visible_record_body.to_vec()).unwrap();
        assert!(visible_record_body.contains(record_id));
        assert!(visible_record_body.contains("\"heading\":\"Intro\""));
        assert!(visible_record_body.contains("\"heading\":\"Details\""));
        assert!(visible_record_body.find("Intro") < visible_record_body.find("Details"));

        let edit = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(format!("/admin/records/{record_id}/edit"))
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let edit_body = to_bytes(edit.into_body(), usize::MAX).await.unwrap();
        let edit_page = String::from_utf8(edit_body.to_vec()).unwrap();
        assert!(edit_page.contains("name='email' value='Editor+News@Bücher.example'"));
        assert!(edit_page.contains("name='sections.0.website' value='HTTPS://Bücher.example/Über'"));
        assert!(edit_page.contains("name='sections.1.website' value='https://example.com'"));
        assert!(edit_page.contains("name='body_blocks.1.__type' value='quote'"));
        assert!(edit_page.contains("name='body_blocks.1.data.attribution' value='Ada'"));
        assert!(edit_page.contains(&format!(
            "name='author' value='{author_id}' list='{author_list}'"
        )));
        assert!(edit_page.contains(&format!(
            "name='sections.0.author' value='{author_id}' list='{author_list}'"
        )));
        assert!(edit_page.contains(&format!(
            "name='body_blocks.1.data.source' value='{author_id}' list='{author_list}'"
        )));
        assert!(edit_page.contains(&format!(
            "name='body_blocks.1.data.contributors.0.__record' value='{author_id}' list='{author_list}'"
        )));
        assert!(edit_page.contains(&format!(
            "name='sections.0.contributors.0.__record' value='{author_id}' list='{author_list}'"
        )));
        assert!(edit_page.contains(&format!(
            "<script type='application/json' data-reference-labels>{{\"{author_id}\":\"Ada & \\u003cfriends>\"}}</script>"
        )));
        assert_eq!(
            edit_page.matches("data-open-dialog='api-preview'").count(),
            1
        );
        assert!(edit_page.contains("Open draft page (new tab)"));
        assert!(edit_page.contains("<span class='json-key'>&quot;getDocument&quot;</span>"));
        assert!(edit_page.contains(&format!("&quot;{author_id}&quot;")));
        for (uri, authenticated, status) in [
            ("/admin/authors/options?q=ADA%20%26", true, StatusCode::OK),
            ("/admin/authors/options?q=nobody", true, StatusCode::OK),
            ("/admin/unknown/options", true, StatusCode::NOT_FOUND),
            ("/admin/authors/options", false, StatusCode::SEE_OTHER),
        ] {
            let mut request = HttpRequest::builder().uri(uri);
            if authenticated {
                request = request.header(header::COOKIE, &cookie);
            }
            let response = router
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), status, "{uri}");
            if status == StatusCode::OK {
                let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
                let options: Value = serde_json::from_slice(&body).unwrap();
                let expected = if uri.contains("ADA") {
                    serde_json::json!([{"id": author_id, "label": "Ada & <friends>"}])
                } else {
                    serde_json::json!([])
                };
                assert_eq!(options, expected, "{uri}");
            }
        }
        let edit_csrf = edit_page
            .split_once(marker)
            .and_then(|(_, tail)| tail.split_once('\''))
            .map(|(value, _)| value)
            .unwrap();
        let update = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri(format!("/admin/records/{record_id}/edit"))
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={edit_csrf}&title=New%20draft"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(update.status(), StatusCode::SEE_OTHER);
        let public_after_edit = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(format!("/articles/{record_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let public_after_edit_body = to_bytes(public_after_edit.into_body(), usize::MAX)
            .await
            .unwrap();
        let public_after_edit_html = String::from_utf8(public_after_edit_body.to_vec()).unwrap();
        assert!(public_after_edit_html.contains("&lt;script&gt;hello"));
        assert!(public_after_edit_html.contains("<blockquote>Keep going</blockquote>"));
        assert!(!public_after_edit_html.contains("New draft"));

        // Publishing panel and actions (ADR 0043).
        async fn send(router: &Router, request: HttpRequest<Body>) -> (StatusCode, String, String) {
            let response = router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let location = response
                .headers()
                .get(header::LOCATION)
                .map(|value| value.to_str().unwrap().to_string())
                .unwrap_or_default();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, location, String::from_utf8(body.to_vec()).unwrap())
        }
        let get = |uri: String| {
            HttpRequest::builder()
                .uri(uri)
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap()
        };
        let post = |uri: String, body: String| {
            HttpRequest::builder()
                .method("POST")
                .uri(uri)
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap()
        };
        let graphql = |id: &str| {
            let query = serde_json::json!({"query": format!(
                "query {{ getDocument(id: \"{id}\") {{ data firstPublishedAt lastPublishedAt }} }}"
            )});
            HttpRequest::builder()
                .method("POST")
                .uri("/graphql")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(query.to_string()))
                .unwrap()
        };

        let (_, _, changed_page) =
            send(&router, get(format!("/admin/records/{record_id}/edit"))).await;
        assert!(changed_page.contains("data-status='changed'"));
        assert!(changed_page.contains("<span>Publish changes</span>"));
        assert!(changed_page.contains("data-open-dialog='confirm-discard'"));
        assert!(changed_page.contains("data-open-dialog='confirm-unpublish'"));
        assert!(changed_page.contains("<dt>First published</dt>"));
        let (_, _, published) = send(&router, graphql(record_id)).await;
        let published: Value = serde_json::from_str(&published).unwrap();
        let first = published["data"]["getDocument"]["firstPublishedAt"]
            .as_str()
            .unwrap();
        assert!(first.len() == 20 && first.ends_with('Z'), "{first}");

        let (status, location, _) = send(
            &router,
            post(
                format!("/admin/records/{record_id}/discard"),
                format!("csrf_token={edit_csrf}"),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(
            location,
            format!("/admin/records/{record_id}/edit?notice=discarded")
        );
        let (_, _, discarded_page) =
            send(&router, get(format!("/admin/records/{record_id}/edit"))).await;
        assert!(discarded_page.contains("data-status='published'"));
        let editor_form_html = discarded_page
            .split("revision-history")
            .next()
            .unwrap_or(&discarded_page);
        assert!(!editor_form_html.contains("New draft"));
        assert!(discarded_page.contains("ui-diff__old"));

        let (status, location, _) = send(
            &router,
            post(
                "/admin/authors".to_string(),
                format!("csrf_token={edit_csrf}&__intent=publish&name=Grace"),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let grace = location
            .strip_prefix("/admin/records/")
            .and_then(|path| path.strip_suffix("/edit?notice=published"))
            .unwrap()
            .to_string();
        let (_, _, visible) = send(&router, graphql(&grace)).await;
        assert!(visible.contains("\"name\":\"Grace\""), "{visible}");

        let (status, _, _) = send(
            &router,
            post(
                format!("/admin/records/{grace}/unpublish"),
                "csrf_token=wrong".to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, location, _) = send(
            &router,
            post(
                format!("/admin/records/{grace}/unpublish"),
                format!("csrf_token={edit_csrf}"),
            ),
        )
        .await;
        assert_eq!(
            location,
            format!("/admin/records/{grace}/edit?notice=unpublished"),
            "{status}"
        );
        let (_, _, hidden) = send(&router, graphql(&grace)).await;
        assert!(hidden.contains("\"getDocument\":null"), "{hidden}");
        let (_, _, grace_page) = send(&router, get(format!("/admin/records/{grace}/edit"))).await;
        assert!(grace_page.contains("data-status='draft'"));
        assert!(grace_page.contains("<span>Publish now</span>"));
        assert!(grace_page.contains("<dt>First published</dt>"));
        assert!(!grace_page.contains("confirm-unpublish"));

        drop(router);
        drop(registry);
        let reopened: Arc<dyn Repository> =
            Arc::from(storage::create_repository(&database_url).await.unwrap());
        let persisted = reopened.read_published(record_id).await.unwrap().unwrap();
        assert_eq!(persisted.data["title"], "<script>hello</script>");
        assert_eq!(persisted.data["email"], "Editor+News@Bücher.example");
        assert_eq!(
            persisted.data["body_blocks"],
            serde_json::json!([
                {"type": "text", "data": {"content": "Opening"}},
                {"type": "quote", "data": {"content": "Keep going", "attribution": "Ada", "source": author_id, "contributors": [author_id]}},
                {"type": "text", "data": {"content": "Closing"}}
            ])
        );
        assert_eq!(
            persisted.data["contributors"],
            serde_json::json!([author_id])
        );
        assert_eq!(
            persisted.data["sections"][0]["contributors"],
            serde_json::json!([author_id])
        );
        assert_eq!(
            persisted.data["sections"][0]["website"],
            "HTTPS://Bücher.example/Über"
        );
        drop(reopened);
        std::fs::remove_file(database_path).unwrap();
    }

    #[tokio::test]
    async fn inline_drawers_upload_media_and_save_related_records() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name:
        type: text
        required: true
      active:
        type: boolean
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      author:
        type: relation
        to: authors
      cover:
        type: image
"#,
            )
            .unwrap(),
        );
        let repository: Arc<dyn Repository> =
            Arc::from(storage::create_repository(":memory:").await.unwrap());
        let media_dir =
            std::env::temp_dir().join(format!("seder-drawer-test-{}", random_token().unwrap()));
        let service = Arc::new(
            application::ContentService::new(Arc::clone(&registry), repository).with_media_store(
                application::media::MediaStore::new(media_dir.clone(), 1024 * 1024),
            ),
        );
        let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(registry.clone())
            .data(service.clone())
            .finish();
        let password_hash = {
            use argon2::{
                password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
                Argon2,
            };
            Argon2::default()
                .hash_password(b"secret", &SaltString::generate(&mut OsRng))
                .unwrap()
                .to_string()
        };
        let state = AppState::new(
            service,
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

        // Sign in and obtain a session cookie + CSRF token.
        let login_res = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/login")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from("username=admin&password=secret"))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = login_res
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        // 1. Load related-record drawer with filter prefill.
        let new_drawer = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/authors/drawer/new?filter=%7B%22active%22%3Atrue%7D")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(new_drawer.status(), StatusCode::OK);
        let body = String::from_utf8(
            axum::body::to_bytes(new_drawer.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("data-drawer-form"));
        let csrf = body
            .split("name='csrf_token' value='")
            .nth(1)
            .unwrap()
            .split('\'')
            .next()
            .unwrap()
            .to_string();
        assert!(body.contains("name='active' value='true' checked"));

        // 2. Invalid drawer submission returns 422 HTML with inline feedback.
        let invalid = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/authors/drawer")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("csrf_token={csrf}&__intent=draft")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let invalid_body = String::from_utf8(
            axum::body::to_bytes(invalid.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(invalid_body.contains("aria-invalid='true'"));

        // 3. Valid drawer submission creates and publishes the related record as JSON.
        let created = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/authors/drawer")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf}&name=Ada+Lovelace&active_present=true&active=true&__intent=publish"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);
        let created_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(created.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(created_json["label"], "Ada Lovelace");
        assert_eq!(created_json["status"], "published");
        let author_id = created_json["id"].as_str().unwrap();

        // 4. Quick-edit drawer updates the related record.
        let updated = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/admin/records/{author_id}/drawer"))
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf}&name=Augusta+Ada&active_present=true&active=true&__intent=publish"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(updated.status(), StatusCode::OK);
        let updated_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(updated.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(updated_json["label"], "Augusta Ada");

        // 5. Inline media upload JSON mode accepts PNG and rejects PDF when kind=image.
        let boundary = "seder-test-boundary";
        let png = {
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                3,
                2,
                image::Rgba([9, 99, 199, 255]),
            ))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
            bytes
        };
        let png = png.as_slice();
        let multipart_body = |kind: &str, filename: &str, content_type: &str, bytes: &[u8]| {
            let mut out = Vec::new();
            out.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"csrf_token\"\r\n\r\n{csrf}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\n{kind}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
                )
                .as_bytes(),
            );
            out.extend_from_slice(bytes);
            out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            out
        };

        let uploaded = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/media/upload")
                    .header(header::COOKIE, &cookie)
                    .header(header::ACCEPT, "application/json")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(multipart_body(
                        "image",
                        "cover.png",
                        "image/png",
                        png,
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(uploaded.status(), StatusCode::CREATED);
        let media_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(uploaded.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(media_json["mime_type"], "image/png");
        assert!(media_json["id"].as_str().is_some());

        let rejected = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/media/upload")
                    .header(header::COOKIE, &cookie)
                    .header(header::ACCEPT, "application/json")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(multipart_body(
                        "image",
                        "doc.pdf",
                        "application/pdf",
                        b"%PDF-1.4\n%%EOF",
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);

        let _ = std::fs::remove_dir_all(media_dir);
    }

    #[tokio::test]
    async fn persisted_identities_roles_sessions_and_recovery() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
"#,
            )
            .unwrap(),
        );
        let db_path =
            std::env::temp_dir().join(format!("seder-auth-test-{}.db", random_token().unwrap()));
        let db_url = db_path.to_str().unwrap().to_string();
        let make_router = |repo: Arc<dyn Repository>, creds: Option<AdminCredentials>| {
            let service = Arc::new(application::ContentService::new(
                Arc::clone(&registry),
                repo,
            ));
            let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
                .data(Arc::clone(&registry))
                .data(Arc::clone(&service))
                .finish();
            let state = AppState::new(
                service,
                Arc::clone(&registry),
                gql,
                None,
                creds,
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../themes/default/templates/record.html"),
                false,
            );
            auth_router(state, false)
        };

        let repo: Arc<dyn Repository> =
            Arc::from(storage::create_repository(&db_url).await.unwrap());
        let admin_hash = auth::hash_password("initial-secret".to_string())
            .await
            .unwrap();
        let router = make_router(
            Arc::clone(&repo),
            Some(AdminCredentials {
                username: "admin".to_string(),
                password_hash: admin_hash,
            }),
        );

        let login_as = |app: &Router, user: &str, pass: &str| {
            let app = app.clone();
            let body = format!("username={user}&password={pass}");
            async move {
                let res = app
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri("/admin/login")
                            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                            .body(Body::from(body))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let status = res.status();
                let cookie = res
                    .headers()
                    .get(header::SET_COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.split(';').next().unwrap_or("").to_string());
                (status, cookie)
            }
        };

        // 1. Bootstrap initial admin on first login.
        let (status, admin_cookie) = login_as(&router, "admin", "initial-secret").await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let admin_cookie = admin_cookie.unwrap();

        // 2. Session survives router/process restart against the same DB, and a
        // different env ADMIN_USERNAME/ADMIN_PASSWORD does not act as a parallel login.
        drop(router);
        drop(repo);
        let reopened: Arc<dyn Repository> =
            Arc::from(storage::create_repository(&db_url).await.unwrap());
        let parallel_hash = auth::hash_password("parallel-secret".to_string())
            .await
            .unwrap();
        let router = make_router(
            Arc::clone(&reopened),
            Some(AdminCredentials {
                username: "env-admin".to_string(),
                password_hash: parallel_hash,
            }),
        );
        let (parallel_status, _) = login_as(&router, "env-admin", "parallel-secret").await;
        assert_eq!(parallel_status, StatusCode::UNAUTHORIZED);

        let users_page = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/settings/users")
                    .header(header::COOKIE, &admin_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(users_page.status(), StatusCode::OK);
        let users_html = String::from_utf8(
            axum::body::to_bytes(users_page.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        let admin_csrf = users_html
            .split("name='csrf_token' value='")
            .nth(1)
            .unwrap()
            .split('\'')
            .next()
            .unwrap()
            .to_string();

        // 3. Last active admin cannot be disabled or demoted.
        let admin_user = reopened
            .get_user_by_username("admin")
            .await
            .unwrap()
            .unwrap();
        let demote = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/admin/settings/users/{}/update", admin_user.id))
                    .header(header::COOKIE, &admin_cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={admin_csrf}&role=editor&active=true"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(demote.status(), StatusCode::BAD_REQUEST);

        // 4. Admin creates an Editor and a Viewer (CSRF enforced).
        let bad_csrf = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/settings/users/create")
                    .header(header::COOKIE, &admin_cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(
                        "csrf_token=wrong&username=ed&password=editor-pass&role=editor",
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_csrf.status(), StatusCode::FORBIDDEN);

        for (uname, pass, role) in [
            ("ed", "editor-pass", "editor"),
            ("vw", "viewer-pass", "viewer"),
        ] {
            let res = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/admin/settings/users/create")
                        .header(header::COOKIE, &admin_cookie)
                        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                        .body(Body::from(format!(
                            "csrf_token={admin_csrf}&username={uname}&password={pass}&role={role}"
                        )))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::SEE_OTHER);
        }

        // 5. Viewer can read dashboard, cannot create records or access Users/Settings.
        let (vw_status, vw_cookie) = login_as(&router, "vw", "viewer-pass").await;
        assert_eq!(vw_status, StatusCode::SEE_OTHER);
        let vw_cookie = vw_cookie.unwrap();
        let vw_dash = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/dashboard")
                    .header(header::COOKIE, &vw_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(vw_dash.status(), StatusCode::OK);
        let vw_dash_html = String::from_utf8(
            axum::body::to_bytes(vw_dash.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        let vw_csrf = vw_dash_html
            .split("name='csrf_token' value='")
            .nth(1)
            .unwrap()
            .split('\'')
            .next()
            .unwrap()
            .to_string();
        let vw_create = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &vw_cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("csrf_token={vw_csrf}&title=Nope")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(vw_create.status(), StatusCode::FORBIDDEN);
        let vw_users = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/settings/users")
                    .header(header::COOKIE, &vw_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(vw_users.status(), StatusCode::FORBIDDEN);

        // 6. Editor can create articles, cannot access Users or Schema Settings.
        let (ed_status, ed_cookie) = login_as(&router, "ed", "editor-pass").await;
        assert_eq!(ed_status, StatusCode::SEE_OTHER);
        let ed_cookie = ed_cookie.unwrap();
        let ed_users = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/settings/users")
                    .header(header::COOKIE, &ed_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ed_users.status(), StatusCode::FORBIDDEN);
        let ed_schema = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/settings/schema")
                    .header(header::COOKIE, &ed_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ed_schema.status(), StatusCode::FORBIDDEN);

        // 7. Deactivating viewer immediately revokes their session.
        let vw_user = reopened.get_user_by_username("vw").await.unwrap().unwrap();
        let disable_vw = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/admin/settings/users/{}/update", vw_user.id))
                    .header(header::COOKIE, &admin_cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("csrf_token={admin_csrf}&role=viewer")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(disable_vw.status(), StatusCode::SEE_OTHER);
        let vw_revoked = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/dashboard")
                    .header(header::COOKIE, &vw_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(vw_revoked.status(), StatusCode::SEE_OTHER);

        // 8. GraphQL user API tokens enforce ADR 0017 roles.
        let ed_user = reopened.get_user_by_username("ed").await.unwrap().unwrap();
        let (_, ed_token) = auth::create_user_api_token(reopened.as_ref(), &ed_user.id, "ed-cli")
            .await
            .unwrap();
        let gql_create = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header(header::AUTHORIZATION, format!("Bearer {ed_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"query":"mutation { createDocument(type: \"articles\", data: {title: \"By editor\"}) { id } }"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let gql_create_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(gql_create.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let created_id = gql_create_json["data"]["createDocument"]["id"]
            .as_str()
            .unwrap();
        // Editor cannot delete documents via GraphQL.
        let gql_delete = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header(header::AUTHORIZATION, format!("Bearer {ed_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(format!(
                        r#"{{"query":"mutation {{ deleteDocument(id: \"{created_id}\") }}"}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        let gql_delete_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(gql_delete.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(gql_delete_json["errors"].is_array());

        // 9. Logout revokes admin session.
        let logout_res = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/logout")
                    .header(header::COOKIE, &admin_cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("csrf_token={admin_csrf}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(logout_res.status(), StatusCode::SEE_OTHER);
        let after_logout = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/dashboard")
                    .header(header::COOKIE, &admin_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(after_logout.status(), StatusCode::SEE_OTHER);

        // 10. Operator recovery restores login with a new password.
        auth::recover_admin(reopened.as_ref(), "admin", "recovered-pass".to_string())
            .await
            .unwrap();
        let (rec_status, _) = login_as(&router, "admin", "recovered-pass").await;
        assert_eq!(rec_status, StatusCode::SEE_OTHER);

        drop(router);
        drop(reopened);
        let _ = std::fs::remove_file(db_path);
    }

    #[tokio::test]
    async fn public_html_deprecation_headers_and_opt_out_preserve_apis() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#,
            )
            .unwrap(),
        );
        let repo: Arc<dyn Repository> = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            Arc::clone(&repo),
        ));
        let record = service
            .create_draft("articles", serde_json::json!({"title": "Headless"}))
            .await
            .unwrap();
        service.publish(&record.id).await.unwrap();
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let base_state = AppState::new(
            service,
            registry,
            gql,
            None,
            None,
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../themes/default/templates/record.html"),
            false,
        );

        // Enabled by default: returns 200 with Deprecation + Link headers.
        let enabled_app = auth_router(base_state.clone(), false);
        let res = enabled_app
            .oneshot(
                Request::builder()
                    .uri(format!("/articles/{}", record.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["deprecation"], "true");
        assert_eq!(
            res.headers()[header::LINK],
            "</api/v1>; rel=\"successor-version\""
        );

        // Disabled via ENABLE_PUBLIC_HTML=0: public HTML returns 404, REST stays 200.
        let disabled_app = auth_router(base_state.with_public_html(false), false);
        let html_res = disabled_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/articles/{}", record.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(html_res.status(), StatusCode::NOT_FOUND);

        let rest_res = disabled_app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/content/articles/{}", record.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rest_res.status(), StatusCode::OK);
    }

    #[test]
    fn login_rate_limiter_blocks_after_threshold_and_clears_user_on_success() {
        let limiter = LoginRateLimiter::new(3, 600);
        assert!(limiter.check_blocked("ip:1.2.3.4", "user:alice").is_none());
        limiter.record_failure("ip:1.2.3.4", "user:alice");
        limiter.record_failure("ip:1.2.3.4", "user:alice");
        assert!(limiter.check_blocked("ip:1.2.3.4", "user:alice").is_none());
        limiter.record_failure("ip:1.2.3.4", "user:alice");

        // Both IP and username buckets are now blocked.
        let retry_after = limiter.check_blocked("ip:1.2.3.4", "user:alice");
        assert!(retry_after.is_some_and(|secs| (1..=600).contains(&secs)));
        // Another IP targeting the same username is still blocked.
        assert!(limiter.check_blocked("ip:5.6.7.8", "user:alice").is_some());

        // Clearing username unblocks a fresh IP while keeping the abusive IP blocked.
        limiter.clear_user("user:alice");
        assert!(limiter.check_blocked("ip:5.6.7.8", "user:alice").is_none());
        assert!(limiter.check_blocked("ip:1.2.3.4", "user:bob").is_some());
    }

    #[tokio::test]
    async fn ready_probe_reports_database_ok() {
        let registry: Registry = serde_yaml::from_str(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: { type: text, required: true }\n",
        )
        .unwrap();
        let repo: Arc<dyn Repository> =
            Arc::from(storage::create_repository(":memory:").await.unwrap());
        let service = Arc::new(application::ContentService::new(
            Arc::new(registry.clone()),
            repo,
        ));
        let schema = async_graphql::Schema::build(
            crate::graphql::QueryRoot,
            crate::graphql::MutationRoot,
            async_graphql::EmptySubscription,
        )
        .data(service.clone())
        .finish();
        let state = AppState::new(
            service,
            Arc::new(registry),
            schema,
            None,
            None,
            PathBuf::from("themes/default/templates/record.html"),
            false,
        );
        let runtime = Arc::new(settings::Runtime::new(state.clone(), None));
        let app = router(state, runtime, false);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/ready")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let payload: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["status"], "ready");
        assert_eq!(payload["database"], "ok");
    }
}
