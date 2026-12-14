mod catalogue;
mod media;
mod schedule;
mod seo;
pub(crate) mod settings;
mod ui;

use crate::AppSchema;
use application::{ApplicationError, Publication, PublicationStatus, RenderMode};
use axum::{
    body::Body,
    extract::{Form, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Json, Redirect, Response},
    routing::{get, post},
    Extension, Router,
};
use schema::{
    validate::{MAX_COLLECTION_ITEMS, MAX_SELECT_ITEMS},
    value::{datetime_from_input, datetime_to_input, is_valid_date},
    BlockVariant, BlockVariants, Field, FieldMap, FieldPlacement, RecordType, Registry,
    MEDIA_FILE_FIELDS, MEDIA_TYPE,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use ui::{
    action, admin_page, document, escape_html, icon, icon_action, labelled_field, panel_start,
    theme_toggle, validation_alert, ButtonVariant, FieldFeedback, Icon,
};

#[derive(Clone)]
struct AdminSession {
    csrf_token: String,
    expires_at: Instant,
}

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
    sessions: Arc<Mutex<HashMap<String, AdminSession>>>,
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
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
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
                admin,
                fields,
            } => Field::Set {
                required: *required,
                admin: admin.clone(),
                fields: convert(fields),
            },
            Field::Collection {
                required,
                admin,
                fields,
                limit,
            } => Field::Collection {
                required: *required,
                admin: admin.clone(),
                fields: convert(fields),
                limit: *limit,
            },
            Field::Block {
                required,
                admin,
                blocks,
                limit,
            } => Field::Block {
                required: *required,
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
    csrf_token: String,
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
        .route("/settings/content/{record_type}", get(singleton_editor))
        .route("/logout", post(logout))
        .route("/{record_type}", get(record_list).post(create_record))
        .route("/{record_type}/new", get(new_record))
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
        .route("/{record_type}/seo-preview", post(preview_seo))
        .route("/records/{id}/edit", get(edit_record).post(update_record))
        .route("/records/{id}/preview", get(preview_record))
        .route("/records/{id}/publish", post(publish_record))
        .route("/records/{id}/schedule", post(schedule::change))
        .route("/records/{id}/unpublish", post(unpublish_record))
        .route("/records/{id}/discard", post(discard_record))
        .route_layer(middleware::from_fn_with_state(
            state.sessions.clone(),
            require_authentication,
        ));

    let router = Router::new()
        .route("/health", get(health))
        .route("/favicon.ico", get(favicon))
        .route("/admin", get(|| async { Redirect::to("/admin/dashboard") }))
        .route("/{record_type}/{id}", get(public_record))
        .route("/media/{id}/{file}", get(media::public_file))
        .route(
            "/graphql",
            get(crate::graphql_playground).post(crate::graphql_handler),
        )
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
            state.sessions,
            require_authentication,
        ))
        .with_state(runtime.clone());
    router
        .layer(middleware::from_fn_with_state(runtime, settings::snapshot))
        .merge(settings)
}

async fn health() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

async fn favicon() -> Response {
    static_asset(
        include_str!("admin/assets/favicon.svg").as_bytes(),
        "image/svg+xml",
    )
}

async fn admin_asset(Path(path): Path<String>) -> Response {
    match path.as_str() {
        "admin.css" => static_asset(
            include_str!("admin/assets/admin.css").as_bytes(),
            "text/css; charset=utf-8",
        ),
        "admin.js" => static_asset(
            include_str!("admin/assets/admin.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "catalogue.css" => static_asset(
            include_str!("admin/assets/catalogue.css").as_bytes(),
            "text/css; charset=utf-8",
        ),
        "components.css" => static_asset(
            include_str!("admin/assets/components.css").as_bytes(),
            "text/css; charset=utf-8",
        ),
        "richtext.js" => static_asset(
            include_str!("admin/assets/richtext.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "components.js" => static_asset(
            include_str!("admin/assets/components.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "catalogue.js" => static_asset(
            include_str!("admin/assets/catalogue.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "favicon.svg" => static_asset(
            include_str!("admin/assets/favicon.svg").as_bytes(),
            "image/svg+xml",
        ),
        "fonts/dm-sans-latin.woff2" => {
            font_asset(include_bytes!("admin/assets/fonts/dm-sans-latin.woff2"))
        }
        "fonts/dm-sans-latin-ext.woff2" => {
            font_asset(include_bytes!("admin/assets/fonts/dm-sans-latin-ext.woff2"))
        }
        "fonts/dm-serif-text-latin.woff2" => font_asset(include_bytes!(
            "admin/assets/fonts/dm-serif-text-latin.woff2"
        )),
        "fonts/dm-serif-text-latin-ext.woff2" => font_asset(include_bytes!(
            "admin/assets/fonts/dm-serif-text-latin-ext.woff2"
        )),
        "fonts/dm-mono-latin.woff2" => {
            font_asset(include_bytes!("admin/assets/fonts/dm-mono-latin.woff2"))
        }
        "fonts/dm-mono-latin-ext.woff2" => {
            font_asset(include_bytes!("admin/assets/fonts/dm-mono-latin-ext.woff2"))
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn font_asset(bytes: &'static [u8]) -> Response {
    static_asset(bytes, "font/woff2")
}

fn static_asset(bytes: &'static [u8], content_type: &'static str) -> Response {
    let mut response = Body::from(bytes).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    response
}

async fn require_authentication(
    State(sessions): State<Arc<Mutex<HashMap<String, AdminSession>>>>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = cookie_value(request.headers(), "seder_session") else {
        return Redirect::to("/admin/login").into_response();
    };
    let session = match sessions.lock() {
        Ok(sessions) => sessions.get(&token).cloned(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Some(session) = session.filter(|session| session.expires_at > Instant::now()) else {
        return Redirect::to("/admin/login").into_response();
    };
    request.extensions_mut().insert(AuthenticatedSession {
        csrf_token: session.csrf_token,
    });
    next.run(request).await
}

async fn login_page() -> Html<String> {
    Html(render_login(None))
}

fn render_login(error: Option<&str>) -> String {
    let error = error.map_or_else(String::new, |message| {
        format!(
            "<div class='alert login-error' role='alert'>{}<p>{}</p></div>",
            icon(Icon::Alert),
            escape_html(message)
        )
    });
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

async fn login(Extension(state): Extension<AppState>, Form(form): Form<LoginForm>) -> Response {
    let Some(credentials) = state.admin_credentials.clone() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Html(render_login(Some(
                "Set ADMIN_USERNAME and ADMIN_PASSWORD to enable administrator login.",
            ))),
        )
            .into_response();
    };
    let password = form.password;
    let expected_username = credentials.username;
    let password_hash = credentials.password_hash;
    let password_valid = tokio::task::spawn_blocking(move || {
        use argon2::{password_hash::PasswordHash, Argon2, PasswordVerifier};
        PasswordHash::new(&password_hash)
            .ok()
            .is_some_and(|parsed| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok()
            })
    })
    .await
    .unwrap_or(false);
    if form.username != expected_username || !password_valid {
        return (
            StatusCode::UNAUTHORIZED,
            Html(render_login(Some(
                "Invalid username or password. Please try again.",
            ))),
        )
            .into_response();
    }

    let token = match random_token() {
        Ok(token) => token,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let csrf_token = match random_token() {
        Ok(token) => token,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let session = AdminSession {
        csrf_token,
        expires_at: Instant::now() + Duration::from_secs(604_800),
    };
    match state.sessions.lock() {
        Ok(mut sessions) => {
            sessions.insert(token.clone(), session);
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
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
    let mut content = "<div class='dashboard-intro'><p class='eyebrow'>Your editorial workspace</p><h1>A little order in a world of content.</h1><p>Choose a content type to edit drafts and publish changes.</p></div>".to_owned();
    for (heading, definitions) in [
        (
            "Content collections",
            state.registry.collections.iter().collect(),
        ),
        (
            "Reusable components",
            state.registry.components.iter().collect(),
        ),
        (
            "Vocabularies",
            editable_taxonomies(&state.registry).collect::<Vec<_>>(),
        ),
    ] {
        if definitions.is_empty() {
            continue;
        }
        content.push_str(&format!(
            "<div class='section-heading'><h2>{heading}</h2></div><div class='collection-grid'>"
        ));
        for (key, definition) in definitions {
            content.push_str(&format!(
                "<a class='collection-card' href='/admin/{}'><span class='collection-card-icon'>{}</span><h3>{}</h3><p>{} · {} {}</p><span class='card-link'>View records {}</span></a>",
                escape_html(key),
                icon(Icon::Folder),
                escape_html(&definition.name),
                escape_html(&definition.singular_name),
                definition.fields.len(),
                if definition.fields.len() == 1 { "field" } else { "fields" },
                icon(Icon::ChevronRight)
            ));
        }
        content.push_str("</div>");
    }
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

async fn navigation_records(
    Extension(state): Extension<AppState>,
    Path(record_type): Path<String>,
) -> Response {
    if !state.registry.collections.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let records = match state.service.draft_records(&record_type, 100, 0).await {
        Ok(records) => records,
        Err(error) => return internal_error(error),
    };
    let items = records
        .into_iter()
        .map(|record| {
            let href = format!("/admin/records/{}/edit", record.id);
            format!(
                "<a class='nav-record' href='{}'><span>{}</span><small>{}</small></a>",
                escape_html(&href),
                escape_html(&state.service.record_label(&record)),
                escape_html(&record.id[..record.id.len().min(8)]),
            )
        })
        .collect::<String>();
    Html(items).into_response()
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
    let records = match state.service.draft_records(&record_type, 100, 0).await {
        Ok(records) => records,
        Err(error) => return internal_error(error),
    };
    let name = escape_html(&definition.name);
    let name_lower = escape_html(&definition.name.to_lowercase());
    let singular_name = escape_html(&definition.singular_name);
    let record_type_html = escape_html(&record_type);
    let record_count = records.len();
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
    content.push_str(&panel_start(
        "records-title",
        &format!("All {}", definition.name),
        Some(&format!(
            "{record_count} {}",
            if record_count == 1 {
                "entry"
            } else {
                "entries"
            }
        )),
    ));
    if records.is_empty() {
        content.push_str(&format!(
            "<div class='empty-state'><span class='record-icon'>{}</span><h3>Nothing here yet.</h3><a class='button button-primary' href='/admin/{record_type_html}/new'>{} New {singular_name}</a></div>",
            icon(Icon::File),
            icon(Icon::Plus)
        ));
    } else {
        let ids: Vec<String> = records.iter().map(|record| record.id.clone()).collect();
        let states = match state.service.publication(&ids).await {
            Ok(states) => states,
            Err(error) => return internal_error(error),
        };
        content.push_str("<table class='record-table'><thead><tr><th>Title</th><th>Status</th><th>Last modified</th><th><span class='sr-only'>Actions</span></th></tr></thead><tbody>");
        for record in records {
            let label = state.service.record_label(&record);
            let id = escape_html(&record.id);
            let label_html = escape_html(&label);
            let (tone, status) = match states.get(&record.id).map(|state| state.status) {
                Some(PublicationStatus::Published) => ("badge--success", "Published"),
                Some(PublicationStatus::Changed) => ("badge--accent", "Changed"),
                _ => ("", "Draft"),
            };
            let schedule_badge = states
                .get(&record.id)
                .map(|state| schedule::badge(&state.schedule))
                .unwrap_or("");
            let record_icon = if record.record_type == MEDIA_TYPE {
                media::thumbnail(
                    &record,
                    state.service.media_store().is_some_and(|store| {
                        store.preset_names().iter().any(|name| name == "thumb")
                    }),
                )
            } else {
                icon(Icon::File)
            };
            content.push_str(&format!(
                "<tr><td><a class='record-title' href='/admin/records/{id}/edit'><span class='record-icon'>{record_icon}</span><span><strong>{label_html}</strong><small>{id}</small></span></a></td><td><span class='badge {tone}'>{status}</span>{schedule_badge}</td><td><span class='record-date'>{}</span></td><td><div class='record-actions'><a class='icon-button' href='/admin/records/{id}/edit' aria-label='Edit {label_html}' title='Edit record'>{}</a></div></td></tr>",
                escape_html(&display_timestamp(&record.updated_at)),
                icon(Icon::Edit)
            ));
        }
        content.push_str("</tbody></table>");
    }
    content.push_str("</section>");
    Html(admin_page(
        &state.registry,
        Some(&record_type),
        &definition.name,
        &content,
        &session.csrf_token,
    ))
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
    editor_response(&state, &record_type, None, None, &session.csrf_token, &[]).await
}

async fn create_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (data, input_errors) = record_data(&state.registry, &record_type, &form.fields);
    if !input_errors.is_empty() {
        return editor_response(
            &state,
            &record_type,
            Some(&data),
            None,
            &session.csrf_token,
            &input_errors,
        )
        .await;
    }
    match state.service.create_draft(&record_type, data).await {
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

async fn edit_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    editor_response(
        &state,
        &record.record_type,
        Some(&record.data),
        Some(&record.id),
        &session.csrf_token,
        &[],
    )
    .await
}

async fn update_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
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
    let (mut data, input_errors) = record_data(&state.registry, &current.record_type, &form.fields);
    keep_stored_values(
        &state.registry,
        &current.record_type,
        &mut data,
        &current.data,
    );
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
    match state.service.update_draft(&id, data).await {
        Ok(record) => finish_write(&state, &session, &record, &form.intent).await,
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
        if field
            .admin()
            .is_some_and(schema::FieldAdmin::keeps_stored_value)
        {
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
    match state.service.discard_changes(&id).await {
        Ok(true) => {
            Redirect::to(&format!("/admin/records/{id}/edit?notice=discarded")).into_response()
        }
        // Not published: nothing to return to.
        Ok(false) => Redirect::to(&format!("/admin/records/{id}/edit")).into_response(),
        Err(error) => record_action_error(&state, &id, &session.csrf_token, error).await,
    }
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
    match state.service.publish(&id).await {
        Ok(true) => Redirect::to(&format!("/admin/records/{id}/edit")).into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => record_action_error(&state, &id, &session.csrf_token, error).await,
    }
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
    headers: HeaderMap,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(token) = cookie_value(&headers, "seder_session") {
        if let Ok(mut sessions) = state.sessions.lock() {
            sessions.remove(&token);
        }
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
    if state.registry.components.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let record = match state.service.public_record(&id).await {
        Ok(Some(record)) if record.record_type == record_type => record,
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    render_template(&state, &record, RenderMode::Published).await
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

async fn editor_response(
    state: &AppState,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    csrf_token: &str,
    errors: &[String],
) -> Response {
    editor_response_with_schedule(
        state,
        record_type,
        data,
        record_id,
        csrf_token,
        errors,
        None,
    )
    .await
}

async fn editor_response_with_schedule(
    state: &AppState,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    csrf_token: &str,
    errors: &[String],
    schedule_feedback: Option<&schedule::Feedback<'_>>,
) -> Response {
    let mut datalists = match relation_datalists(state, record_type).await {
        Ok(datalists) => datalists,
        Err(error) => return internal_error(error),
    };
    if let Some(data) = data {
        match state.service.reference_labels(record_type, data).await {
            Ok(labels) if !labels.is_empty() => {
                // Escape `<` so record text cannot close the script element.
                let json = serde_json::to_string(&labels)
                    .unwrap_or_default()
                    .replace('<', "\\u003c");
                datalists.push_str(&format!(
                    "<script type='application/json' data-reference-labels>{json}</script>"
                ));
            }
            Ok(_) => {}
            Err(error) => return internal_error(error),
        }
    }
    let mut publication = None;
    if let Some(id) = record_id {
        match state.service.publication(&[id.to_string()]).await {
            Ok(mut states) => publication = states.remove(id),
            Err(error) => return internal_error(error),
        }
        match state.service.preview(id).await {
            Ok(Some(record)) => {
                let view = state
                    .service
                    .resolve_with_publication(record, publication.as_ref());
                datalists.push_str(&api_preview_dialog(&view));
            }
            Ok(None) => {}
            Err(error) => return internal_error(error),
        }
    }
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Html(render_editor(
            &state.registry,
            record_type,
            data,
            record_id.map(|id| EditorRecord {
                id,
                publication: publication.as_ref(),
                schedule_feedback,
            }),
            csrf_token,
            errors,
            &datalists,
        )),
    )
        .into_response()
}

/// The saved draft as GraphQL `getDocument` returns it once published.
fn api_preview_dialog(view: &application::ResolvedRecord) -> String {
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
    format!(
        "<dialog class='ui-dialog json-dialog' id='api-preview' aria-labelledby='api-preview-heading'><div class='json-dialog__header'><div><h2 id='api-preview-heading'>Draft preview</h2><p class='field-note'>GraphQL response for the last saved draft.</p></div>{}</div><div class='json-dialog__tools'><span class='ui-cluster u-gap-small'>{} API response</span><div class='json-dialog__actions'>{}{}{}</div></div><details class='json-query'><summary>GraphQL query</summary><pre>{}</pre></details>{}<div class='json-dialog__footer'><a class='ui-link' href='/admin/records/{}/preview' target='_blank' rel='noopener'>Open draft page (new tab)</a></div><script type='application/json' data-json-source>{}</script></dialog>",
        icon_action(Icon::Close, "Close preview", "", " data-close-dialog autofocus"),
        icon(Icon::Code),
        action(ButtonVariant::Secondary, "Collapse all", None, false, " button-small", " data-json-fold='close'"),
        action(ButtonVariant::Secondary, "Expand all", None, false, " button-small", " data-json-fold='open'"),
        action(ButtonVariant::Secondary, "Copy JSON", None, false, " button-small", " data-json-copy"),
        escape_html(&query),
        ui::json_tree(&response, 6),
        escape_html(&record.id),
        response.to_string().replace('<', "\\u003c")
    )
}

#[derive(Clone, Copy)]
struct ReferenceSource<'a> {
    target: &'a str,
    filter: Option<&'a Map<String, Value>>,
}

impl<'a> ReferenceSource<'a> {
    fn plain(target: &'a str) -> Self {
        Self {
            target,
            filter: None,
        }
    }

    fn from_relation(target: &'a str, filter: &'a Map<String, Value>) -> Self {
        Self {
            target,
            filter: (!filter.is_empty()).then_some(filter),
        }
    }

    fn filter_json(self) -> Option<String> {
        self.filter
            .map(|filter| Value::Object(filter.clone()).to_string())
    }

    fn datalist_id(self) -> String {
        match self.filter_json() {
            Some(filter) => relation_datalist_id(&format!("{}\n{filter}", self.target)),
            None => relation_datalist_id(self.target),
        }
    }
}

fn collect_relation_targets<'a>(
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
                            collect_relation_targets(fields, targets)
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

fn relation_datalist_id(target: &str) -> String {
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

async fn relation_datalists(
    state: &AppState,
    record_type: &str,
) -> Result<String, ApplicationError> {
    let mut targets = BTreeMap::new();
    if let Some(definition) = editable_type(&state.registry, record_type) {
        collect_relation_targets(&definition.fields, &mut targets);
    }
    let mut html = String::new();
    for (id, source) in targets {
        let target = source
            .target
            .strip_suffix(":image")
            .unwrap_or(source.target);
        html.push_str(&format!("<datalist id='{id}'>"));
        let empty = Map::new();
        for option in state
            .service
            .filtered_record_options(target, "", 100, source.filter.unwrap_or(&empty))
            .await?
        {
            html.push_str(&format!(
                "<option value='{}'>{}</option>",
                escape_html(&option.id),
                escape_html(&option.label)
            ));
        }
        html.push_str("</datalist>");
    }
    Ok(html)
}

struct EditorRecord<'a> {
    id: &'a str,
    publication: Option<&'a Publication>,
    schedule_feedback: Option<&'a schedule::Feedback<'a>>,
}

fn render_editor(
    registry: &Registry,
    record_type: &str,
    data: Option<&Value>,
    record: Option<EditorRecord<'_>>,
    csrf_token: &str,
    errors: &[String],
    relation_datalists: &str,
) -> String {
    let record_id = record.as_ref().map(|record| record.id);
    let publication = record.as_ref().and_then(|record| record.publication);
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
        content.push_str(&format!(
            "{}<noscript><a class='button button-secondary' href='/admin/records/{}/preview'>Open draft page</a></noscript>",
            action(ButtonVariant::Secondary, "Preview", Some(Icon::Eye), false, "", " data-editor-preview data-open-dialog='api-preview' aria-haspopup='dialog' hidden"),
            escape_html(id),
        ));
    }
    content.push_str("<a class='button button-secondary publish-jump' href='#publishing'>Publishing</a></div></div><div data-editor-notice role='status'></div>");
    if let (MEDIA_TYPE, Some(id), Some(data)) = (record_type, record_id, data) {
        content.push_str(&media::preview(id, data));
    }
    if !errors.is_empty() {
        let messages: Vec<_> = errors.iter().map(String::as_str).collect();
        content.push_str(&validation_alert(&messages));
    }
    let form_action = record_id.map_or_else(
        || format!("/admin/{record_type}"),
        |id| format!("/admin/records/{id}/edit"),
    );
    content.push_str(&format!(
        "<form method='post' action='{}' class='editor-grid' id='editor-form' data-editor-form{}><input type='hidden' name='csrf_token' value='{}'>",
        escape_html(&form_action),
        if errors.iter().any(|message| !message.starts_with("Schedule: ")) { " data-editor-invalid" } else { "" },
        escape_html(csrf_token),
    ));

    let first = publication.and_then(|state| state.first_published_at.as_deref());
    let derived = schema::fallback::values(definition, data.unwrap_or(&Value::Null), first);
    let is_media = record_type == MEDIA_TYPE;
    let (main_fields, sidebar): (Vec<_>, Vec<_>) = definition
        .fields
        .iter()
        .filter(|(name, _)| !(is_media && MEDIA_FILE_FIELDS.contains(&name.as_str())))
        .filter(|(_, field)| !field.admin().is_some_and(|admin| admin.hidden))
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
    let tabbed = tabs.len() > 1 || tabs[0].0 != "Content";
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
            content.push_str(&format!(
                "<button type='button' id='editor-tab-{index}' role='tab' aria-controls='editor-panel-{index}' aria-selected='{}' tabindex='{}'>{}</button>",
                index == active,
                if index == active { 0 } else { -1 },
                escape_html(label),
            ));
        }
        content.push_str("</div>");
    } else {
        content.push_str("<div class='form-card'>");
    }
    for (index, (label, fields)) in tabs.into_iter().enumerate() {
        content.push_str(&format!(
            "<section class='form-section' id='editor-panel-{index}'><h2 class='form-section-title' id='editor-heading-{index}'>{}</h2>",
            escape_html(label),
        ));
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
        for (name, field) in fields {
            render_editor_field(
                &mut content,
                name,
                field,
                data.and_then(|data| data.get(name)),
                derived.get(name),
                errors,
            );
        }
        content.push_str("</section>");
    }
    content.push_str(relation_datalists);
    content.push_str("</div><div class='editor-rail ui-stack'>");
    let (panel, dialogs) =
        render_publish_panel(record_id, publication, csrf_token, schedule_feedback);
    content.push_str(&panel);
    if !sidebar.is_empty() {
        content.push_str("<section class='ui-box editor-sidebar' aria-labelledby='editor-sidebar-heading'><h2 id='editor-sidebar-heading'>Details</h2>");
        for (name, field) in sidebar {
            render_editor_field(
                &mut content,
                name,
                field,
                data.and_then(|data| data.get(name)),
                derived.get(name),
                errors,
            );
        }
        content.push_str("</section>");
    }
    content.push_str("</div></form>");
    content.push_str(&dialogs);

    if content.contains(" data-rich-editor ") {
        content.push_str(RICH_TEXT_ASSET);
    }
    admin_page(registry, Some(record_type), &title, &content, csrf_token)
}

fn render_editor_field(
    page: &mut String,
    name: &str,
    field: &Field,
    current: Option<&Value>,
    derived: Option<&Value>,
    errors: &[String],
) {
    let label = display_label(name, field);
    let control = EditorField::new(name, &label, field, errors);
    match field {
        _ if field.admin().is_some_and(|admin| admin.readonly) => {
            render_readonly_field(page, &control, field, current.or(derived));
        }
        Field::Collection {
            fields,
            limit,
            admin,
            ..
        } => render_collection_editor(
            page,
            &control,
            fields,
            limit.unwrap_or(MAX_COLLECTION_ITEMS),
            current,
            admin.as_ref().and_then(|admin| admin.display).is_some(),
        ),
        Field::Block { blocks, limit, .. } => render_block_editor(
            page,
            &control,
            blocks,
            limit.unwrap_or(MAX_COLLECTION_ITEMS),
            current,
        ),
        _ => render_field_with_fallback(page, &control, field, current, derived),
    }
}

/// The editor label, escaped for HTML (ADR 0054).
fn display_label(key: &str, field: &Field) -> String {
    field
        .admin()
        .and_then(|admin| admin.label.as_deref())
        .map_or_else(|| field_label(key), escape_html)
}

struct EditorField<'a> {
    name: &'a str,
    label: &'a str,
    errors: &'a [String],
    feedback: FieldFeedback,
}

impl<'a> EditorField<'a> {
    fn new(name: &'a str, label: &'a str, field: &Field, errors: &'a [String]) -> Self {
        let help = field.admin().and_then(|admin| admin.help.as_deref());
        let include_children = !matches!(
            field,
            Field::Collection { .. } | Field::Block { .. } | Field::Relation { multiple: true, .. }
        );
        Self::with_feedback(name, label, help, errors, include_children)
    }

    fn with_feedback(
        name: &'a str,
        label: &'a str,
        help: Option<&str>,
        errors: &'a [String],
        include_children: bool,
    ) -> Self {
        Self {
            name,
            label,
            errors,
            feedback: FieldFeedback::new(
                &escape_html(name),
                help,
                field_errors(errors, name, include_children),
            ),
        }
    }
}

fn field_errors<'a>(
    errors: &'a [String],
    name: &'a str,
    include_children: bool,
) -> impl Iterator<Item = &'a str> {
    errors.iter().filter_map(move |error| {
        let (path, message) = editor_field_error(error)?;
        // Schema errors use bracketed indexes while form names use dots.
        let path = path.replace('[', ".").replace(']', "");
        (path == name
            || (include_children
                && path
                    .strip_prefix(name)
                    .is_some_and(|suffix| suffix.starts_with('.'))))
        .then_some(message)
    })
}

fn editor_field_error(error: &str) -> Option<(&str, &str)> {
    // Storage reference errors retain the path in their display message.
    if let Some((path, _)) = error
        .strip_prefix("field '")
        .and_then(|error| error.split_once("' references "))
    {
        return Some((path, error));
    }
    error.split_once(": ")
}

/// A read-only field: its value as text, without a control (ADR 0054).
fn render_readonly_field(
    page: &mut String,
    control: &EditorField<'_>,
    field: &Field,
    value: Option<&Value>,
) {
    let (tag, text) = match (field, value) {
        (_, None | Some(Value::Null)) => {
            ("p", "<span class='field-note'>Not set</span>".to_string())
        }
        (Field::Select { options, .. }, Some(Value::String(key))) => {
            ("p", escape_html(options.get(key).unwrap_or(key)))
        }
        (_, Some(Value::Bool(true))) => ("p", "Yes".to_string()),
        (_, Some(Value::Bool(false))) => ("p", "No".to_string()),
        (_, Some(Value::String(text))) => ("p", escape_html(text)),
        (_, Some(Value::Number(number))) => ("p", number.to_string()),
        (_, Some(value)) => (
            "pre",
            escape_html(&serde_json::to_string_pretty(value).unwrap_or_default()),
        ),
    };
    page.push_str(&format!(
        "<div class='field field-readonly'><span class='field-label'>{}</span><{tag} class='readonly-value'{}>{text}</{tag}>{}</div>",
        control.label, control.feedback.attributes, control.feedback.markup,
    ));
}

/// The Publishing panel's status and state-dependent actions (ADR 0043).
fn render_publish_panel(
    record_id: Option<&str>,
    publication: Option<&Publication>,
    csrf_token: &str,
    schedule_feedback: Option<&schedule::Feedback<'_>>,
) -> (String, String) {
    let status = publication.map(|state| state.status);
    let (key, label, tone, publish) = match status {
        None if record_id.is_none() => ("new", "Not saved", "", "Publish now"),
        None | Some(PublicationStatus::Draft) => ("draft", "Draft", "", "Publish now"),
        Some(PublicationStatus::Published) => (
            "published",
            "Published",
            "badge--success",
            "Publish changes",
        ),
        Some(PublicationStatus::Changed) => (
            "changed",
            "Published · draft pending",
            "badge--accent",
            "Publish changes",
        ),
    };
    let has_scheduled_release =
        publication.is_some_and(|state| state.schedule.publish_at.is_some());
    let allow_clean_publish = if has_scheduled_release {
        " data-allow-clean-publish"
    } else {
        ""
    };
    let publish_hidden = if status == Some(PublicationStatus::Published) && !has_scheduled_release {
        " hidden"
    } else {
        ""
    };
    let mut html = format!(
        "<aside id='publishing' class='ui-box ui-stack publish-card' aria-labelledby='publishing-title' data-publish-panel data-status='{key}'><div class='ui-stack u-gap-small'><h2 id='publishing-title'>Publishing</h2><span class='badge {tone}'>{label}</span><div role='status' data-editor-dirty></div></div><div class='ui-stack u-gap-small publish-actions'>{}{}</div>",
        action(ButtonVariant::Secondary, "Save draft", Some(Icon::Save), true, "", " form='editor-form' name='__intent' value='save' data-save-draft"),
        action(ButtonVariant::Primary, publish, Some(Icon::Check), true, "", &format!(" form='editor-form' name='__intent' value='publish' data-publish{publish_hidden}{allow_clean_publish}")),
    );
    if let Some(state) = publication {
        let latest = state
            .last_published_at
            .as_ref()
            .filter(|time| Some(*time) != state.first_published_at.as_ref());
        if state.first_published_at.is_some() || latest.is_some() {
            let times = [
                ("First published", state.first_published_at.as_ref()),
                ("Last published", latest),
            ];
            html.push_str("<dl class='publish-meta'>");
            for (term, time) in times
                .into_iter()
                .filter_map(|(label, time)| time.map(|time| (label, time)))
            {
                html.push_str(&format!(
                    "<dt>{term}</dt><dd><time datetime='{}'>{}</time></dd>",
                    schema::value::rfc3339_from_unix(time).unwrap_or_default(),
                    display_timestamp(time)
                ));
            }
            html.push_str("</dl>");
        }
    }
    let Some(id) = record_id else {
        html.push_str("</aside>");
        return (html, String::new());
    };
    let mut dialogs = String::new();
    if let Some(state) = publication {
        dialogs.push_str(&schedule::render(
            &mut html,
            id,
            state,
            csrf_token,
            schedule_feedback,
        ));
    }
    if !matches!(
        status,
        Some(PublicationStatus::Published | PublicationStatus::Changed)
    ) {
        html.push_str("</aside>");
        return (html, dialogs);
    }
    let id = escape_html(id);
    html.push_str("<details class='ui-details publish-management'><summary>Manage publication</summary><div class='ui-stack u-gap-small'>");
    let csrf = escape_html(csrf_token);
    let mut confirm = |action: &str, label: &str, message: &str| {
        html.push_str(&ui::action(
            ButtonVariant::Secondary,
            label,
            None,
            false,
            "",
            &format!(" data-open-dialog='confirm-{action}' aria-haspopup='dialog'"),
        ));
        dialogs.push_str(&format!(
            "<dialog class='ui-dialog' id='confirm-{action}' aria-labelledby='confirm-{action}-heading'><form class='ui-dialog__body' method='post' data-publication-action action='/admin/records/{id}/{action}'><input type='hidden' name='csrf_token' value='{csrf}'><h3 id='confirm-{action}-heading'>{label}?</h3><p>{message}</p><p data-dirty-confirmation hidden>Unsaved edits on this screen will also be lost.</p><div class='dialog-actions'>{}{}</div></form></dialog>",
            ui::action(ButtonVariant::Secondary, "Cancel", None, false, "", " data-close-dialog"),
            ui::button(ButtonVariant::Danger, label, None, true, false),
        ));
    };
    if status == Some(PublicationStatus::Changed) {
        confirm(
            "discard",
            "Discard changes",
            "This restores the editor to the published version. Earlier revisions remain in history.",
        );
    }
    if matches!(
        status,
        Some(PublicationStatus::Published | PublicationStatus::Changed)
    ) {
        confirm(
            "unpublish",
            "Unpublish",
            "The page and API entry will become unavailable to the public. The saved draft will remain available to editors. Any active schedule will be cancelled.",
        );
    }
    html.push_str("</div></details></aside>");
    (html, dialogs)
}

fn format_field_error(error: &schema::validate::FieldError) -> String {
    if error.path.is_empty() {
        error.message.clone()
    } else {
        format!("{}: {}", error.path, error.message)
    }
}

fn render_scalar_input(
    page: &mut String,
    input_name: &str,
    field: &Field,
    current: Option<&Value>,
    hint: Option<&str>,
    feedback: &str,
) {
    let default = match field {
        Field::Slug { default, .. }
        | Field::Date { default, .. }
        | Field::Datetime { default, .. }
        | Field::Email { default, .. }
        | Field::Url { default, .. } => default.as_ref().map(|value| Value::String(value.clone())),
        Field::Number { default, .. } => default.map(Value::from),
        _ => None,
    };
    let current = current.or(default.as_ref().filter(|_| field.fallback().is_none()));
    let text = current
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| value.to_string())
        })
        .unwrap_or_default();
    let datetime = matches!(field, Field::Datetime { .. })
        .then(|| datetime_to_input(&text))
        .flatten();
    let text = datetime.as_deref().unwrap_or(&text);
    // Native controls silently clear invalid values and datetimes finer than milliseconds.
    let input_type = match field {
        Field::Integer { .. } if text.is_empty() || current.is_some_and(Value::is_i64) => "number",
        Field::Number { .. } if text.is_empty() || current.is_some_and(Value::is_number) => {
            "number"
        }
        Field::Date { .. }
            if text.is_empty() || (is_valid_date(text) && !text.starts_with("0000")) =>
        {
            "date"
        }
        Field::Datetime { .. }
            if text.is_empty()
                || (datetime.is_some()
                    && !text.starts_with("0000")
                    && text
                        .split_once('.')
                        .is_none_or(|(_, fraction)| fraction.len() <= 3)) =>
        {
            "datetime-local"
        }
        _ => "text",
    };
    let mut attributes = String::new();
    match field {
        Field::Slug {
            max_length, uses, ..
        } => {
            if let Some(max) = max_length {
                attributes.push_str(&format!(" maxlength='{max}'"));
            }
            if let Some(source) = uses {
                attributes.push_str(&format!(" data-slug-source='{}'", escape_html(source)));
            }
        }
        Field::Integer { min, max, .. } if input_type == "number" => {
            attributes.push_str(" step='1'");
            if let Some(min) = min {
                attributes.push_str(&format!(" min='{min}'"));
            }
            if let Some(max) = max {
                attributes.push_str(&format!(" max='{max}'"));
            }
        }
        Field::Number { min, max, .. } if input_type == "number" => {
            attributes.push_str(" step='any'");
            if let Some(min) = min {
                attributes.push_str(&format!(" min='{min}'"));
            }
            if let Some(max) = max {
                attributes.push_str(&format!(" max='{max}'"));
            }
        }
        Field::Datetime { .. } if input_type == "datetime-local" => {
            attributes.push_str(" step='1'")
        }
        // Text inputs preserve the spelling submitted to shared validation.
        Field::Email { .. } => attributes.push_str(" inputmode='email' autocomplete='email'"),
        Field::Url { .. } => attributes.push_str(" inputmode='url' autocomplete='url'"),
        _ => {}
    }
    if let Some(hint) = hint.filter(|_| matches!(input_type, "number" | "text")) {
        attributes.push_str(&format!(" placeholder='{}'", escape_html(hint)));
    }
    let input = format!(
        "<input type='{input_type}' id='{input_name}' name='{input_name}' value='{}'{attributes}{feedback}>",
        escape_html(text)
    );
    if let Field::Slug {
        uses: Some(source), ..
    } = field
    {
        // The script reveals the button once it has found the source field.
        page.push_str(&format!(
            "<span class='slug-input'>{input}{}</span>",
            action(
                ButtonVariant::Secondary,
                &format!("Generate from {}", source.replace('_', " ")),
                None,
                false,
                "",
                " data-slug-generate hidden"
            ),
        ));
    } else {
        page.push_str(&input);
    }
}

fn field_label(name: &str) -> String {
    let name = name.replace('_', " ");
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    escape_html(&format!("{}{}", first.to_uppercase(), chars.as_str()))
}

fn display_timestamp(value: &str) -> String {
    let Ok(seconds) = value.parse::<i64>() else {
        return value.to_string();
    };
    let (year, month, day, hour, minute, _) = schema::value::utc_from_unix(seconds);
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .get(month.saturating_sub(1) as usize)
    .unwrap_or(&"");
    format!("{day:02} {month} {year} · {hour:02}:{minute:02} UTC")
}

fn render_collection_editor(
    page: &mut String,
    control: &EditorField<'_>,
    fields: &FieldMap,
    limit: usize,
    current: Option<&Value>,
    // `display: table` lays the same items out as grid rows.
    grid: bool,
) {
    let items = current.and_then(Value::as_array);
    let count = items.map_or(0, Vec::len);
    let grid_style = grid.then(|| format!(" style='--grid-columns: {}'", fields.len()));
    begin_ordered_editor(page, control, Some(limit), count, grid_style.as_deref());
    if grid {
        // Each cell keeps its own label for assistive technology; the
        // header row is visual only.
        page.push_str("<div class='collection-table-head' aria-hidden='true'>");
        for (name, field) in fields {
            page.push_str(&format!("<span>{}</span>", display_label(name, field)));
        }
        page.push_str("<span></span></div>");
    }
    page.push_str("<ol class='collection-list' data-collection-items>");
    if let Some(items) = items {
        for (index, item) in items.iter().enumerate() {
            render_collection_item(
                page,
                control.name,
                fields,
                &index.to_string(),
                Some(item),
                control.errors,
            );
        }
    }
    page.push_str("</ol><template>");
    render_collection_item(page, control.name, fields, "__INDEX__", None, &[]);
    page.push_str("</template>");
    end_ordered_editor(page, control, count >= limit, "Add item");
}

fn render_block_editor(
    page: &mut String,
    control: &EditorField<'_>,
    blocks: &BlockVariants,
    limit: usize,
    current: Option<&Value>,
) {
    let items = current.and_then(Value::as_array);
    let count = items.map_or(0, Vec::len);
    begin_ordered_editor(page, control, Some(limit), count, None);
    page.push_str("<ol class='collection-list' data-collection-items>");
    if let Some(items) = items {
        for (index, item) in items.iter().enumerate() {
            let key = item.get("type").and_then(Value::as_str).unwrap_or_default();
            render_block_item(
                page,
                control.name,
                &index.to_string(),
                key,
                blocks.get(key),
                Some(item),
                control.errors,
            );
        }
    }
    page.push_str("</ol><label class='field'><span class='field-label'>Block type</span><select data-block-picker>");
    for key in blocks.keys() {
        page.push_str(&format!(
            "<option value='{}'>{}</option>",
            escape_html(key),
            field_label(key)
        ));
    }
    page.push_str("</select></label>");
    for (key, variant) in blocks {
        page.push_str(&format!(
            "<template data-block-template='{}'>",
            escape_html(key)
        ));
        render_block_item(
            page,
            control.name,
            "__INDEX__",
            key,
            Some(variant),
            None,
            &[],
        );
        page.push_str("</template>");
    }
    end_ordered_editor(page, control, count >= limit, "Add block");
}

fn render_relation_editor(
    page: &mut String,
    control: &EditorField<'_>,
    source: ReferenceSource<'_>,
    required: bool,
    current: Option<&Value>,
) {
    let items = current.and_then(Value::as_array);
    begin_ordered_editor(page, control, None, items.map_or(0, Vec::len), None);
    page.push_str("<ol class='collection-list' data-collection-items>");
    if let Some(items) = items {
        for (index, item) in items.iter().enumerate() {
            render_relation_item(
                page,
                control.name,
                &index.to_string(),
                source,
                item.as_str().unwrap_or_default(),
                control.errors,
            );
        }
    }
    let state = match current {
        Some(Value::Null) => "null",
        Some(Value::Array(_)) => "array",
        _ if required => "array",
        _ => "absent",
    };
    page.push_str(&format!(
        "</ol><input type='hidden' name='{}.__relations' value='{state}' data-relation-state><template>",
        escape_html(control.name)
    ));
    render_relation_item(page, control.name, "__INDEX__", source, "", &[]);
    page.push_str("</template>");
    end_ordered_editor(page, control, false, "Add reference");
}

fn render_relation_item(
    page: &mut String,
    name: &str,
    index: &str,
    source: ReferenceSource<'_>,
    id: &str,
    errors: &[String],
) {
    let prefix = format!("{name}.{index}");
    begin_ordered_item(page, &prefix, index, "");
    render_labelled_reference(
        page,
        &format!("{prefix}.__record"),
        &prefix,
        "Record",
        source,
        id,
        errors,
    );
    page.push_str("</li>");
}

fn render_labelled_reference(
    page: &mut String,
    name: &str,
    path: &str,
    label: &str,
    source: ReferenceSource<'_>,
    id: &str,
    errors: &[String],
) {
    let name = escape_html(name);
    let feedback = FieldFeedback::new(&name, None, field_errors(errors, path, true));
    page.push_str(&labelled_field(&name, label, "", ""));
    render_reference_input(page, &name, source, id, &feedback.attributes);
    page.push_str(&feedback.markup);
    page.push_str("</div>");
}

fn render_reference_input(
    page: &mut String,
    escaped_name: &str,
    source: ReferenceSource<'_>,
    id: &str,
    feedback: &str,
) {
    // Without the script this stays an ID input backed by the datalist.
    let filter = source.filter_json().map_or_else(String::new, |json| {
        format!(" data-reference-filter='{}'", escape_html(&json))
    });
    page.push_str(&format!(
        "<span class='reference-picker' data-reference-picker data-reference-type='{}'{filter}><input type='text' id='{escaped_name}' name='{escaped_name}' value='{}' list='{}' autocomplete='off' data-reference-value{feedback}></span>",
        escape_html(source.target),
        escape_html(id),
        source.datalist_id()
    ));
}

fn begin_ordered_editor(
    page: &mut String,
    control: &EditorField<'_>,
    limit: Option<usize>,
    count: usize,
    grid_style: Option<&str>,
) {
    let class = if grid_style.is_some() {
        " collection-table"
    } else {
        ""
    };
    let grid_style = grid_style.unwrap_or_default();
    let input_name = escape_html(control.name);
    let limit = limit.map_or_else(String::new, |limit| format!(" data-limit='{limit}'"));
    page.push_str(&format!(
        "<fieldset class='collection-field{class}'{grid_style} data-collection data-field-name='{input_name}'{limit} data-next-index='{count}'{}><legend><span class='field-label'>{}</span></legend>",
        control.feedback.attributes, control.label,
    ));
}

fn end_ordered_editor(page: &mut String, control: &EditorField<'_>, disabled: bool, label: &str) {
    let attributes = if disabled {
        " data-collection-action='add' disabled"
    } else {
        " data-collection-action='add'"
    };
    page.push_str(&action(
        ButtonVariant::Secondary,
        label,
        Some(Icon::Plus),
        false,
        " button-small",
        attributes,
    ));
    page.push_str(&control.feedback.markup);
    page.push_str("</fieldset>");
}

fn render_collection_item(
    page: &mut String,
    collection_name: &str,
    fields: &FieldMap,
    index: &str,
    current: Option<&Value>,
    errors: &[String],
) {
    let prefix = format!("{collection_name}.{index}");
    begin_ordered_item(page, &prefix, index, "");
    render_ordered_item_fields(page, &prefix, fields, current, errors);
    page.push_str("</li>");
}

fn render_block_item(
    page: &mut String,
    name: &str,
    index: &str,
    key: &str,
    variant: Option<&BlockVariant>,
    item: Option<&Value>,
    errors: &[String],
) {
    let prefix = format!("{name}.{index}");
    let label = if variant.is_some() {
        field_label(key)
    } else {
        "Unknown block".to_string()
    };
    begin_ordered_item(page, &prefix, index, &format!(" · {label}"));
    page.push_str(&format!(
        "<input type='hidden' name='{}.__type' value='{}'>",
        escape_html(&prefix),
        escape_html(key)
    ));
    match variant {
        Some(BlockVariant::Inline { fields }) => {
            let data = item.and_then(|item| item.get("data"));
            render_ordered_item_fields(page, &format!("{prefix}.data"), fields, data, errors);
        }
        Some(BlockVariant::Reference { component }) => {
            let id = item
                .and_then(|item| item.get("ref"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let name = format!("{prefix}.ref");
            render_labelled_reference(
                page,
                &name,
                &name,
                "Component",
                ReferenceSource::plain(component),
                id,
                errors,
            );
        }
        None => {}
    }
    page.push_str("</li>");
}

fn begin_ordered_item(page: &mut String, prefix: &str, index: &str, label_suffix: &str) {
    let escaped_prefix = escape_html(prefix);
    let item_label = index
        .parse::<usize>()
        .map(|index| format!("Item {}", index + 1))
        .unwrap_or_else(|_| "New item".to_string());
    page.push_str(&format!(
        "<li class='collection-item' data-collection-item data-collection-index='{index}'><div class='collection-item-header'><strong><span data-collection-label>{item_label}</span>{label_suffix}</strong><div class='collection-controls'>{}{}{}</div></div><input type='hidden' name='{escaped_prefix}.__present' value='true'>",
        icon_action(Icon::ArrowUp, "Move item up", "", " data-collection-action='up'"),
        icon_action(Icon::ArrowDown, "Move item down", "", " data-collection-action='down'"),
        icon_action(Icon::Trash, "Remove item", " collection-remove", " data-collection-action='remove'"),
    ));
}

fn render_ordered_item_fields(
    page: &mut String,
    prefix: &str,
    fields: &FieldMap,
    current: Option<&Value>,
    errors: &[String],
) {
    for (name, field) in fields {
        let value = current.and_then(|object| object.get(name));
        let label = display_label(name, field);
        let input = format!("{prefix}.{name}");
        let control = EditorField::new(&input, &label, field, errors);
        render_field_with_fallback(page, &control, field, value, None);
    }
}

fn render_field_with_fallback(
    page: &mut String,
    control: &EditorField<'_>,
    field: &Field,
    current: Option<&Value>,
    derived: Option<&Value>,
) {
    let label = control.label;
    let feedback = &control.feedback.attributes;
    let inherits = field.fallback().is_some();
    let current = current.filter(|value| !inherits || !schema::fallback::is_blank(value));
    let hint = derived.map(|value| match (field, value) {
        (Field::Select { options, .. }, Value::String(key)) => {
            options.get(key).unwrap_or(key).clone()
        }
        (_, Value::String(text)) => text.clone(),
        (_, value) => value.to_string(),
    });
    if let Field::Relation {
        to,
        multiple: true,
        required,
        filter,
        ..
    } = field
    {
        render_relation_editor(
            page,
            control,
            ReferenceSource::from_relation(to, filter),
            *required,
            current,
        );
        return;
    }
    let input_name = escape_html(control.name);
    if matches!(field, Field::Richtext { .. }) {
        render_rich_text_editor(page, control, field.is_required(), current, None);
        return;
    }
    if matches!(field, Field::Video { .. }) {
        render_video_editor(page, control, field.is_required(), current);
        return;
    }
    if let Field::Table(table) = field {
        render_rich_text_editor(page, control, table.required, current, Some(table));
        return;
    }
    if let Field::Select {
        multiple: true,
        options,
        default,
        required,
        limit,
        ..
    } = field
    {
        render_multiple_select(
            page,
            control,
            current.or(default.as_ref()),
            options,
            *required,
            limit.unwrap_or(MAX_SELECT_ITEMS),
        );
        return;
    }
    let required = if field.is_required() && !inherits {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    let classes = if matches!(field, Field::Boolean { .. }) && !inherits {
        " field-boolean"
    } else {
        ""
    };
    let timezone = if matches!(field, Field::Datetime { .. }) {
        " <small class='field-note'>(UTC)</small>"
    } else {
        ""
    };
    page.push_str(&labelled_field(
        &input_name,
        &format!("{label}{required}{timezone}"),
        classes,
        "",
    ));
    match field {
        Field::Textarea {
            default,
            max_length,
            ..
        } => {
            let text = current
                .and_then(Value::as_str)
                .or(default.as_deref().filter(|_| !inherits))
                .unwrap_or_default();
            let max_length = max_length
                .map(|max| format!(" maxlength='{max}'"))
                .unwrap_or_default();
            let placeholder = hint
                .as_ref()
                .map(|hint| format!(" placeholder='{}'", escape_html(hint)))
                .unwrap_or_default();
            page.push_str(&format!(
                "<textarea id='{input_name}' name='{input_name}'{max_length}{placeholder}{feedback}>{}</textarea>",
                escape_html(text)
            ));
        }
        Field::Select {
            options,
            default,
            required,
            ..
        } => {
            render_select_input(
                page,
                control,
                current,
                options,
                default
                    .as_ref()
                    .filter(|_| !inherits)
                    .and_then(Value::as_str),
                *required && !inherits,
                if inherits {
                    "Use fallback"
                } else {
                    "Choose an option"
                },
            );
        }
        Field::Boolean { .. } if inherits => {
            page.push_str(&format!(
                "<select id='{input_name}' name='{input_name}'{feedback}><option value=''>Use fallback</option>"
            ));
            for (value, label) in [(true, "Yes"), (false, "No")] {
                page.push_str(&format!(
                    "<option value='{value}'{}>{label}</option>",
                    if current.and_then(Value::as_bool) == Some(value) {
                        " selected"
                    } else {
                        ""
                    },
                ));
            }
            page.push_str("</select>");
        }
        Field::Boolean { default, .. } => {
            let checked = current
                .and_then(Value::as_bool)
                .or(*default)
                .unwrap_or(false);
            page.push_str(&format!(
                "<input type='hidden' name='{input_name}_present' value='true'><input type='checkbox' id='{input_name}' name='{input_name}' value='true'{}{feedback}>",
                if checked { " checked" } else { "" }
            ));
        }
        Field::Set { .. } => {
            let text = current
                .map(|value| {
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned)
                })
                .unwrap_or_default();
            page.push_str(&format!(
                "<textarea class='code-input' id='{input_name}' name='{input_name}'{feedback}>{}</textarea>",
                escape_html(&text)
            ));
        }
        Field::Relation { to, filter, .. } => {
            let id = current.and_then(Value::as_str).unwrap_or_default();
            render_reference_input(
                page,
                &input_name,
                ReferenceSource::from_relation(to, filter),
                id,
                feedback,
            );
        }
        Field::Collection { .. } | Field::Block { .. } => {
            page.push_str("Nested repeatable fields are not supported.")
        }
        _ => render_scalar_input(page, &input_name, field, current, hint.as_deref(), feedback),
    }
    if let Some(hint) = hint.filter(|_| {
        matches!(
            field,
            Field::Boolean { .. }
                | Field::Select { .. }
                | Field::Date { .. }
                | Field::Datetime { .. },
        )
    }) {
        page.push_str(&format!(
            "<small class='field-note fallback-hint'>Fallback: {}</small>",
            escape_html(&hint)
        ));
    }
    page.push_str(&control.feedback.markup);
    page.push_str("</div>");
}

/// A video field (ADR 0056). The textarea holds the stored JSON or a bare
/// link and stays the editable fallback without scripts; `admin.js` adds the
/// link input, preview card and caption.
fn render_video_editor(
    page: &mut String,
    control: &EditorField<'_>,
    required: bool,
    current: Option<&Value>,
) {
    let name = escape_html(control.name);
    let label = control.label;
    let required = if required {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    let text = match current {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(link)) => link.clone(),
        Some(value) => value.to_string(),
    };
    let id = format!("{name}-video");
    page.push_str(&labelled_field(
        &id,
        &format!("{label}{required}"),
        " video-field",
        " data-video-field",
    ));
    page.push_str(&format!(
        "<textarea class='code-input' id='{id}' name='{name}' placeholder='https://www.youtube.com/watch?v=…'{}>{}</textarea><p class='field-note' data-video-fallback>YouTube, Vimeo or Dailymotion link.</p>",
        control.feedback.attributes, escape_html(&text)
    ));
    page.push_str(&control.feedback.markup);
    page.push_str("</div>");
}

const RICH_TEXT_TOOLS: &[&[(&str, &str, &str)]] = &[
    &[
        ("bold", "Bold (Ctrl+B)", "<path d='M6 12h9a4 4 0 0 1 0 8H7a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1h7a4 4 0 0 1 0 8'/>"),
        ("italic", "Italic (Ctrl+I)", "<path d='M19 4h-9M14 20H5M15 4 9 20'/>"),
        ("link", "Link (Ctrl+K)", "<path d='M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71'/><path d='M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71'/>"),
    ],
    &[
        ("bulletList", "Bulleted list", "<path d='M3 6h.01M3 12h.01M3 18h.01M8 6h13M8 12h13M8 18h13'/>"),
        ("orderedList", "Numbered list", "<path d='M10 6h11M10 12h11M10 18h11M4 6h1v4M4 10h2M6 18H4c0-1 2-2 2-3s-1-1.5-2-1'/>"),
        ("blockquote", "Quotation", "<path d='M17 6H3M21 12H8M21 18H8M3 12v6'/>"),
        ("image", "Image from the media library", "<rect x='3' y='3' width='18' height='18' rx='2'/><circle cx='9' cy='9' r='2'/><path d='m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21'/>"),
        ("table", "Table", "<rect x='3' y='3' width='18' height='18' rx='2'/><path d='M3 9h18M3 15h18M9 3v18M15 3v18'/>"),
        ("embed", "Embed a video, post or map", "<rect x='2' y='4' width='20' height='16' rx='2'/><path d='m10 9 5 3-5 3z'/>"),
    ],
    &[
        ("moveUp", "Move block up (Alt+Up)", "<path d='m5 12 7-7 7 7M12 19V5'/>"),
        ("moveDown", "Move block down (Alt+Down)", "<path d='M12 5v14M19 12l-7 7-7-7'/>"),
    ],
    &[
        ("undo", "Undo (Ctrl+Z)", "<path d='M3 7v6h6'/><path d='M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13'/>"),
        ("redo", "Redo (Ctrl+Shift+Z)", "<path d='M21 7v6h-6'/><path d='M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3l3 2.7'/>"),
    ],
];

const RICH_TEXT_ASSET: &str =
    "<script type='module' src='/admin/assets/richtext.js?v=10'></script>";

fn render_rich_text_editor(
    page: &mut String,
    control: &EditorField<'_>,
    required: bool,
    current: Option<&Value>,
    // A `table` field edits one table with these options (ADR 0053).
    table: Option<&schema::TableField>,
) {
    use std::fmt::Write as _;
    let input_name = escape_html(control.name);
    let label = control.label;
    let feedback = &control.feedback.attributes;
    let label_id = format!("{input_name}-label");
    let valid = |value: &Value| match table {
        Some(table) => schema::rich_text::validate_table(value, "", table.rules()).is_ok(),
        None => schema::rich_text::validate(value, "").is_ok(),
    };
    let invalid = if current.is_some_and(|value| !value.is_null() && !valid(value)) {
        " data-rich-invalid"
    } else {
        ""
    };
    let rules = table.map(schema::TableField::rules);
    let table_mode = rules.map_or_else(String::new, |rules| {
        let header = match rules.header {
            Some(schema::rich_text::HeaderCells::None) => "none",
            Some(schema::rich_text::HeaderCells::Column) => "column",
            Some(schema::rich_text::HeaderCells::Both) => "both",
            _ => "row",
        };
        format!(
            " data-table-field data-table-header='{header}' data-table-rows='{}' data-table-columns='{}'{}{}{}",
            rules.max_rows,
            rules.max_columns,
            if rules.links { " data-table-links" } else { "" },
            if rules.images { " data-table-images" } else { "" },
            if rules.caption { " data-table-caption" } else { "" },
        )
    });
    let tool_allowed = |command: &str| match rules {
        None => true,
        Some(rules) => match command {
            "bold" | "italic" | "undo" | "redo" => true,
            "link" => rules.links,
            "image" => rules.images,
            _ => false,
        },
    };
    let required = if required {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    let _ = write!(
        page,
        "<div class='field'><span class='field-label' id='{label_id}'>{}{required}</span><div class='rich-editor' data-rich-editor role='group' aria-labelledby='{label_id}'{invalid}{table_mode}><div class='rich-toolbar' role='toolbar' aria-label='Formatting' aria-controls='{input_name}-surface'>",
        label
    );
    if table.is_none() {
        page.push_str("<select class='rich-style' data-rich-style aria-label='Text style'><option value='paragraph'>Paragraph</option><option value='2'>Heading 2</option><option value='3'>Heading 3</option><option value='4'>Heading 4</option></select>");
    }
    let mut separator = table.is_none();
    for group in RICH_TEXT_TOOLS {
        let group: Vec<_> = group
            .iter()
            .filter(|(command, ..)| tool_allowed(command))
            .collect();
        if group.is_empty() {
            continue;
        }
        if separator {
            page.push_str("<span class='rich-separator' aria-hidden='true'></span>");
        }
        separator = true;
        page.push_str("<span class='rich-group'>");
        for (command, title, paths) in group {
            let pressed = if matches!(*command, "undo" | "redo" | "moveUp" | "moveDown") {
                ""
            } else {
                " aria-pressed='false'"
            };
            let _ = write!(
                page,
                "<button class='rich-button' type='button' data-rich-command='{command}' title='{title}' aria-label='{title}'{pressed}><svg class='icon' viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='2' stroke-linecap='round' stroke-linejoin='round' aria-hidden='true'>{paths}</svg></button>"
            );
        }
        page.push_str("</span>");
    }
    let small_action = |variant, label, attributes| {
        action(variant, label, None, false, " button-small", attributes)
    };
    page.push_str("</div><div class='rich-link' data-rich-link hidden><input type='text' inputmode='url' placeholder='https://example.com, /path or #section' aria-label='Link address' data-rich-link-input>");
    page.push_str(&small_action(
        ButtonVariant::Primary,
        "Apply",
        " data-rich-link-apply",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Remove",
        " data-rich-link-remove",
    ));
    page.push_str("</div><div class='rich-image' data-rich-image role='group' aria-label='Image' hidden><input type='search' placeholder='Search images' aria-label='Search images' data-rich-image-search><div class='rich-image__results' data-rich-image-results></div><div class='rich-image__text'><label><span>Alternative text</span><input type='text' maxlength='1000' data-rich-image-alt placeholder='Leave empty to use the media item&#x27;s alternative text'></label><label><span>Caption</span><input type='text' maxlength='500' data-rich-image-caption></label></div><div class='rich-image__actions'>");
    page.push_str(&small_action(
        ButtonVariant::Primary,
        "Insert image",
        " data-rich-image-apply disabled",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Remove image",
        " data-rich-image-remove hidden",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Cancel",
        " data-rich-image-cancel",
    ));
    page.push_str("</div></div><div class='rich-image' data-rich-embed role='group' aria-label='Embed' hidden><input type='url' placeholder='YouTube, Vimeo, X, Bluesky, Google Maps or OpenStreetMap link' aria-label='Embed link' data-rich-embed-url><p class='field-note video-field__status' data-rich-embed-status aria-live='polite'></p><div class='video-card' data-rich-embed-preview hidden></div><div class='rich-image__text'><label><span>Caption</span><input type='text' maxlength='500' data-rich-embed-caption></label></div><div class='rich-image__actions'>");
    page.push_str(&small_action(
        ButtonVariant::Primary,
        "Insert embed",
        " data-rich-embed-apply disabled",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Remove embed",
        " data-rich-embed-remove hidden",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Cancel",
        " data-rich-embed-cancel",
    ));
    page.push_str("</div></div><div class='rich-table' data-rich-table role='group' aria-label='Table' hidden>");
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Add row",
        " data-rich-table-command='addRowAfter'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Delete row",
        " data-rich-table-command='deleteRow'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Add column",
        " data-rich-table-command='addColumnAfter'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Delete column",
        " data-rich-table-command='deleteColumn'",
    ));
    page.push_str(&small_action(ButtonVariant::Secondary, "Merge cells", " data-rich-table-command='mergeCells' title='Select cells by dragging or with Shift and the arrow keys'"));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Split cell",
        " data-rich-table-command='splitCell'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Header row",
        " data-rich-table-command='toggleHeaderRow' aria-pressed='false'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Header column",
        " data-rich-table-command='toggleHeaderColumn' aria-pressed='false'",
    ));
    page.push_str("<input type='text' maxlength='500' placeholder='Caption' aria-label='Table caption' data-rich-table-caption>");
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Delete table",
        " data-rich-table-command='deleteTable'",
    ));
    page.push_str("</div>");
    // The textarea is the no-script JSON fallback; the module hides it once mounted.
    let _ = write!(
        page,
        "<div class='rich-surface' id='{input_name}-surface' data-rich-surface></div><div class='rich-status' data-rich-status aria-live='polite'></div><textarea class='code-input' name='{input_name}' aria-labelledby='{label_id}'{feedback}>{}</textarea></div>",
        escape_html(&current.map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_owned)).unwrap_or_default())
    );
    page.push_str(&control.feedback.markup);
    page.push_str("</div>");
}

fn render_multiple_select(
    page: &mut String,
    control: &EditorField<'_>,
    current: Option<&Value>,
    options: &schema::FieldOptions,
    required: bool,
    limit: usize,
) {
    let input_name = escape_html(control.name);
    let label = control.label;
    let min = usize::from(required);
    page.push_str(&format!(
        "<fieldset class='collection-field' data-multiple-select{}><legend><span class='field-label'>{label}</span></legend><p class='field-note'>Choose {min} to {limit} options. Selected options are saved in list order.</p><ol class='collection-list'>",
        control.feedback.attributes
    ));

    let mut ordered = Vec::with_capacity(options.len());
    let mut seen = HashSet::new();
    if let Some(values) = current.and_then(Value::as_array) {
        for key in values.iter().filter_map(Value::as_str) {
            if let Some((key, label)) = options.get_key_value(key) {
                if seen.insert(key) {
                    ordered.push((key, label));
                }
            }
        }
    }
    let selected_count = ordered.len();
    ordered.extend(options.iter().filter(|(key, _)| !seen.contains(key)));
    for (index, (key, label)) in ordered.into_iter().enumerate() {
        let checked = if index < selected_count {
            " checked"
        } else {
            ""
        };
        page.push_str(&format!(
            "<li class='collection-item-header'><label class='ui-choice'><input type='checkbox' name='{input_name}.__choice.{index}' value='{}'{checked}> {}</label><div class='collection-controls' data-choice-controls>{}{}</div></li>",
            escape_html(key), escape_html(label),
            icon_action(Icon::ArrowUp, &format!("Move {label} up"), "", " data-choice-move='up'"),
            icon_action(Icon::ArrowDown, &format!("Move {label} down"), "", " data-choice-move='down'"),
        ));
    }
    page.push_str(&format!(
        "</ol><input type='hidden' name='{input_name}.__choices' value='true'>{}</fieldset>",
        control.feedback.markup,
    ));
}

fn render_select_input(
    page: &mut String,
    control: &EditorField<'_>,
    current: Option<&Value>,
    options: &schema::FieldOptions,
    default: Option<&str>,
    required: bool,
    empty_label: &str,
) {
    let input_name = escape_html(control.name);
    let feedback = &control.feedback.attributes;
    let selected = current
        .and_then(Value::as_str)
        .or(default)
        .unwrap_or_default();
    page.push_str(&format!(
        "<select id='{input_name}' name='{input_name}'{feedback}{}>",
        if required { " required" } else { "" }
    ));
    page.push_str(&format!(
        "<option value=''{}{}>{empty_label}</option>",
        if selected.is_empty() { " selected" } else { "" },
        if required { " disabled hidden" } else { "" }
    ));
    for (option_value, label) in options {
        let value = escape_html(option_value);
        page.push_str(&format!(
            "<option value='{value}'{}>{}</option>",
            if option_value == selected {
                " selected"
            } else {
                ""
            },
            escape_html(label)
        ));
    }
    page.push_str("</select>");
}

fn record_data(
    registry: &Registry,
    record_type: &str,
    fields: &HashMap<String, String>,
) -> (Value, Vec<String>) {
    let Some(definition) = editable_type(registry, record_type) else {
        return (
            Value::Object(Map::new()),
            vec!["Unknown collection".to_string()],
        );
    };
    let mut data = Map::new();
    let mut errors = Vec::new();
    for (name, field) in &definition.fields {
        if record_type == MEDIA_TYPE && MEDIA_FILE_FIELDS.contains(&name.as_str()) {
            // The service keeps the uploaded file facts.
            continue;
        }
        if field
            .admin()
            .is_some_and(schema::FieldAdmin::keeps_stored_value)
        {
            // Hidden and read-only fields are never submitted (ADR 0054).
            continue;
        }
        match field {
            Field::Collection { fields: nested, .. } => {
                let items = parse_collection_input(name, nested, fields, &mut errors);
                data.insert(name.clone(), Value::Array(items));
                continue;
            }
            Field::Relation { multiple: true, .. } => {
                if let Some(value) = parse_relation_form(name, name, field, fields, &mut errors) {
                    data.insert(name.clone(), value);
                }
                continue;
            }
            Field::Block { blocks, .. } => {
                let items = parse_block_input(name, blocks, fields, &mut errors);
                data.insert(name.clone(), Value::Array(items));
                continue;
            }
            _ => {}
        }
        if let Field::Select { multiple: true, .. } = field {
            if let Some(value) = parse_multiple_select(name, fields) {
                data.insert(name.clone(), value);
            }
            continue;
        }
        if matches!(field, Field::Boolean { .. }) && field.fallback().is_none() {
            let present = fields.contains_key(&format!("{name}_present"));
            if present || fields.contains_key(name) {
                let checked = fields
                    .get(name)
                    .is_some_and(|value| value == "true" || value == "on");
                data.insert(name.clone(), Value::Bool(checked));
            }
            continue;
        }
        let Some(value) = fields.get(name) else {
            continue;
        };
        let parsed = parse_field_input(name, field, value, &mut errors);
        if let Some(value) = parsed {
            data.insert(name.clone(), value);
        }
    }
    if definition.seo_preset().is_some() {
        let overrides = seo::form_values(fields);
        if !overrides.is_empty() {
            data.insert("seo".to_string(), Value::Object(overrides));
        }
    }
    (Value::Object(data), errors)
}

fn ordered_item_indices(name: &str, fields: &HashMap<String, String>) -> BTreeSet<usize> {
    let prefix = format!("{name}.");
    fields
        .keys()
        .filter_map(|key| {
            let suffix = key.strip_prefix(&prefix)?;
            let (index, marker) = suffix.split_once('.')?;
            (marker == "__present")
                .then(|| index.parse::<usize>().ok())
                .flatten()
        })
        .collect()
}

fn parse_collection_input(
    name: &str,
    definition: &FieldMap,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Vec<Value> {
    ordered_item_indices(name, fields)
        .into_iter()
        .enumerate()
        .map(|(position, index)| {
            let prefix = format!("{name}.{index}");
            parse_ordered_item(
                &prefix,
                &format!("{name}[{position}]"),
                definition,
                fields,
                errors,
            )
        })
        .collect()
}

fn parse_block_input(
    name: &str,
    blocks: &BlockVariants,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Vec<Value> {
    ordered_item_indices(name, fields)
        .into_iter()
        .enumerate()
        .map(|(position, index)| {
            let prefix = format!("{name}.{index}");
            let key = fields.get(&format!("{prefix}.__type")).map(String::as_str);
            let path = format!("{name}[{position}]");
            let reference = fields.get(&format!("{prefix}.ref"));
            let data_prefix = format!("{prefix}.data");
            let data_fields_prefix = format!("{data_prefix}.");
            match key.and_then(|key| blocks.get(key)) {
                Some(BlockVariant::Inline { fields: definition }) => {
                    if reference.is_some() {
                        errors.push(format!("{path}.ref: unknown block entry key"));
                    }
                    for input in fields
                        .keys()
                        .filter_map(|input| input.strip_prefix(&data_fields_prefix))
                    {
                        if !is_block_field_input(definition, input) {
                            errors.push(format!("{path}.data.{input}: unknown field"));
                        }
                    }
                    let data = parse_ordered_item(
                        &data_prefix,
                        &format!("{path}.data"),
                        definition,
                        fields,
                        errors,
                    );
                    serde_json::json!({"type": key, "data": data})
                }
                Some(BlockVariant::Reference { .. }) => {
                    if fields
                        .keys()
                        .any(|name| name == &data_prefix || name.starts_with(&data_fields_prefix))
                    {
                        errors.push(format!("{path}.data: unknown block entry key"));
                    }
                    serde_json::json!({"type": key, "ref": reference})
                }
                None => serde_json::json!({"type": key}),
            }
        })
        .collect()
}

fn is_block_field_input(fields: &FieldMap, input: &str) -> bool {
    if let Some(field) = fields.get(input) {
        return !matches!(field, Field::Select { multiple: true, .. });
    }
    if input
        .strip_suffix("_present")
        .is_some_and(|name| matches!(fields.get(name), Some(Field::Boolean { .. })))
    {
        return true;
    }
    let relation = input.strip_suffix(".__relations").or_else(|| {
        let (prefix, marker) = input.rsplit_once('.')?;
        if !matches!(marker, "__present" | "__record") {
            return None;
        }
        let (name, index) = prefix.rsplit_once('.')?;
        index.parse::<usize>().ok().map(|_| name)
    });
    if let Some(name) = relation {
        return matches!(
            fields.get(name),
            Some(Field::Relation { multiple: true, .. })
        );
    }
    let multiple_select = input.strip_suffix(".__choices").or_else(|| {
        let (name, index) = input.rsplit_once(".__choice.")?;
        index.parse::<usize>().ok().map(|_| name)
    });
    matches!(
        multiple_select.and_then(|name| fields.get(name)),
        Some(Field::Select { multiple: true, .. })
    )
}

fn parse_ordered_item(
    prefix: &str,
    path: &str,
    definition: &FieldMap,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Value {
    let mut item = Map::new();
    for (name, field) in definition {
        let input = format!("{prefix}.{name}");
        let value = match field {
            Field::Select { multiple: true, .. } => parse_multiple_select(&input, fields),
            Field::Relation { multiple: true, .. } => {
                parse_relation_form(&input, &format!("{path}.{name}"), field, fields, errors)
            }
            Field::Boolean { .. } => fields.contains_key(&format!("{input}_present")).then(|| {
                Value::Bool(
                    fields
                        .get(&input)
                        .is_some_and(|value| value == "true" || value == "on"),
                )
            }),
            _ => fields.get(&input).and_then(|value| {
                parse_field_input(&format!("{path}.{name}"), field, value, errors)
            }),
        };
        if let Some(value) = value {
            item.insert(name.clone(), value);
        }
    }
    Value::Object(item)
}

fn parse_relation_form(
    name: &str,
    path: &str,
    field: &Field,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Option<Value> {
    let Some(state) = fields.get(&format!("{name}.__relations")) else {
        // Accept an editor form opened before the ordered control was deployed.
        return fields
            .get(name)
            .and_then(|value| parse_field_input(path, field, value, errors));
    };
    let values: Vec<_> = ordered_item_indices(name, fields)
        .into_iter()
        .filter_map(|index| fields.get(&format!("{name}.{index}.__record")))
        .filter(|id| !id.trim().is_empty())
        .map(|id| Value::from(id.as_str()))
        .collect();
    if !values.is_empty() || state == "array" {
        Some(Value::Array(values))
    } else if state == "null" {
        Some(Value::Null)
    } else {
        None
    }
}

fn parse_multiple_select(name: &str, fields: &HashMap<String, String>) -> Option<Value> {
    let prefix = format!("{name}.__choice.");
    let mut choices: Vec<_> = fields
        .iter()
        .filter_map(|(name, value)| {
            let index = name.strip_prefix(&prefix)?.parse::<usize>().ok()?;
            Some((index, value))
        })
        .collect();
    if choices.is_empty() && !fields.contains_key(&format!("{name}.__choices")) {
        return None;
    }
    choices.sort_unstable();
    Some(Value::Array(
        choices
            .into_iter()
            .map(|(_, key)| Value::from(key.as_str()))
            .collect(),
    ))
}

fn parse_field_input(
    name: &str,
    field: &Field,
    value: &str,
    errors: &mut Vec<String>,
) -> Option<Value> {
    if field.fallback().is_some() && value.trim().is_empty() {
        return None;
    }
    match field {
        Field::Text { .. } | Field::Textarea { .. } => Some(Value::String(value.to_string())),
        Field::Slug { uses: Some(_), .. } => Some(Value::String(value.to_string())),
        Field::Slug { .. } | Field::Date { .. } | Field::Email { .. } | Field::Url { .. } => {
            (!value.is_empty()).then(|| Value::String(value.to_string()))
        }
        Field::Datetime { .. } => {
            if value.is_empty() {
                None
            } else if let Some(datetime) = datetime_from_input(value) {
                Some(Value::String(datetime))
            } else {
                errors.push(format!("{name}: expected a valid UTC date and time"));
                Some(Value::String(value.to_string()))
            }
        }
        Field::Number { .. } => {
            if value.is_empty() {
                None
            } else {
                match value
                    .parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                {
                    Some(number) => Some(Value::Number(number)),
                    None => {
                        errors.push(format!("{name}: expected a finite number"));
                        Some(Value::String(value.to_string()))
                    }
                }
            }
        }
        Field::Select { .. } => (!value.is_empty()).then(|| Value::String(value.to_string())),
        Field::Integer { .. } => match value.parse::<i64>() {
            Ok(number) => Some(Value::from(number)),
            Err(_) if value.is_empty() => None,
            Err(_) => {
                errors.push(format!("{name}: expected an integer"));
                Some(Value::String(value.to_string()))
            }
        },
        Field::Boolean { .. } => Some(Value::Bool(value == "true" || value == "on")),
        Field::Video { .. } => {
            let value = value.trim();
            if value.is_empty() {
                None
            } else if value.starts_with('{') {
                match serde_json::from_str::<Value>(value) {
                    Ok(value) => Some(value),
                    Err(_) => {
                        errors.push(format!("{name}: expected a video link"));
                        Some(Value::String(value.to_string()))
                    }
                }
            } else {
                // A bare link; the service turns it into a video value.
                Some(Value::String(value.to_string()))
            }
        }
        Field::Set { .. }
        | Field::Richtext { .. }
        | Field::Table(_)
        | Field::Relation { multiple: true, .. }
            if value.is_empty() =>
        {
            None
        }
        Field::Set { .. }
        | Field::Richtext { .. }
        | Field::Table(_)
        | Field::Relation { multiple: true, .. } => match serde_json::from_str::<Value>(value) {
            Ok(value) => Some(value),
            Err(_) => {
                errors.push(format!("{name}: expected valid JSON"));
                Some(Value::String(value.to_string()))
            }
        },
        Field::Relation {
            multiple: false, ..
        } => (!value.trim().is_empty()).then(|| Value::String(value.to_string())),
        // The editor registry turns these into relations before parsing.
        Field::File(_) | Field::Image(_) => {
            (!value.trim().is_empty()).then(|| Value::String(value.to_string()))
        }
        Field::Collection { .. } | Field::Block { .. } => {
            errors.push(format!(
                "{name}: nested repeatable fields are not supported"
            ));
            None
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

fn session_cookie(token: &str, active: bool, secure: bool) -> String {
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
        assert!(!discarded_page.contains("New draft"));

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
}
