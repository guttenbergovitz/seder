mod ui;

use crate::AppSchema;
use application::{render_record, ApplicationError};
use axum::{
    body::Body,
    extract::{Form, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Extension, Router,
};
use schema::{
    validate::MAX_COLLECTION_ITEMS,
    value::{datetime_from_input, datetime_to_input, is_valid_date},
    Field, FieldMap, Registry,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use ui::{admin_page, document, escape_html, icon, theme_toggle, Icon};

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
            registry,
            graphql_schema,
            graphql_admin_token,
            admin_credentials,
            template_path,
            secure_cookie,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }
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
    #[serde(flatten)]
    fields: HashMap<String, String>,
}

pub fn auth_router(state: AppState) -> Router {
    let login = Router::new()
        .route("/login", get(login_page).post(login))
        .route("/assets/{*path}", get(admin_asset));
    let protected = Router::new()
        .route("/dashboard", get(dashboard))
        .route("/logout", post(logout))
        .route("/{record_type}", get(record_list).post(create_record))
        .route("/{record_type}/new", get(new_record))
        .route("/records/{id}/edit", get(edit_record).post(update_record))
        .route("/records/{id}/preview", get(preview_record))
        .route("/records/{id}/publish", post(publish_record))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_authentication,
        ));

    Router::new()
        .route("/health", get(health))
        .route("/favicon.ico", get(favicon))
        .route("/admin", get(|| async { Redirect::to("/admin/dashboard") }))
        .route("/{record_type}/{id}", get(public_record))
        .route(
            "/graphql",
            get(crate::graphql_playground).post(crate::graphql_handler),
        )
        .nest("/admin", login.merge(protected))
        .with_state(state)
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
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = cookie_value(request.headers(), "seder_session") else {
        return Redirect::to("/admin/login").into_response();
    };
    let session = match state.sessions.lock() {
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
        "<main class='login-page'><div class='login-theme'>{}</div><section class='login-card'><a class='brand login-brand' href='/admin/login'><span class='brand-mark'>S</span><span><strong>Seder</strong><small>A little order.</small></span></a><p class='eyebrow'>Your editorial workspace</p><h1>Welcome back.</h1><p class='login-intro'>Sign in to shape something worth reading.</p>{}<form method='post'><label class='field'><span class='field-label'>Username</span><input type='text' name='username' autocomplete='username' required autofocus></label><label class='field'><span class='field-label'>Password</span><input type='password' name='password' autocomplete='current-password' required></label><button class='button button-primary' type='submit'>Sign in {}</button></form><p class='login-footer'>CONTENT, THOUGHTFULLY KEPT.</p></section></main>",
        theme_toggle(),
        error,
        icon(Icon::ChevronRight)
    );
    document("Sign in", &body)
}

async fn login(State(state): State<AppState>, Form(form): Form<LoginForm>) -> Response {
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
    State(state): State<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Html<String> {
    let mut content = "<div class='dashboard-intro'><p class='eyebrow'>Your editorial workspace</p><h1>A little order in a world of content.</h1><p>Choose a collection and pick up where you left off. Your drafts, stories and published work all start here.</p></div><div class='section-heading'><h2>Content collections</h2>".to_owned();
    let collection_count = state.registry.collections.len();
    content.push_str(&format!(
        "<span>{collection_count} {}</span></div><div class='collection-grid'>",
        if collection_count == 1 {
            "collection"
        } else {
            "collections"
        }
    ));
    for (key, definition) in &state.registry.collections {
        content.push_str(&format!(
            "<a class='collection-card' href='/admin/{}'><span class='collection-card-icon'>{}</span><h3>{}</h3><p>{} · {} {}</p><span class='card-link'>View collection {}</span></a>",
            escape_html(key),
            icon(Icon::Folder),
            escape_html(&definition.name),
            escape_html(&definition.singular_name),
            definition.fields.len(),
            if definition.fields.len() == 1 {
                "field"
            } else {
                "fields"
            },
            icon(Icon::ChevronRight)
        ));
    }
    content.push_str("</div>");
    Html(admin_page(
        &state.registry,
        Some("dashboard"),
        "Overview",
        &content,
        &session.csrf_token,
    ))
}

async fn record_list(
    State(state): State<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
) -> Response {
    let Some(definition) = state.registry.collections.get(&record_type) else {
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
    let mut content = format!(
        "<div class='page-header'><div class='page-heading'><p class='eyebrow'>Content collection</p><h1>{name}</h1><p>Write, review and publish {name_lower} from one quiet workspace.</p></div><div class='page-actions'><a class='button button-primary' href='/admin/{record_type_html}/new'>{} New {singular_name}</a></div></div><section class='panel'><div class='panel-header'><h2>All {name}</h2><span>{record_count} {}</span></div>",
        icon(Icon::Plus),
        if record_count == 1 { "entry" } else { "entries" }
    );
    if records.is_empty() {
        content.push_str(&format!(
            "<div class='empty-state'><span class='record-icon'>{}</span><h3>Nothing here yet.</h3><p>Create the first {singular_name} and give this collection a story to tell.</p><a class='button button-primary' href='/admin/{record_type_html}/new'>{} New {singular_name}</a></div>",
            icon(Icon::File),
            icon(Icon::Plus)
        ));
    } else {
        content.push_str("<table class='record-table'><thead><tr><th>Title</th><th>Last modified</th><th><span class='sr-only'>Actions</span></th></tr></thead><tbody>");
        for record in records {
            let label = record
                .data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&record.id);
            let id = escape_html(&record.id);
            let label_html = escape_html(label);
            content.push_str(&format!(
                "<tr><td><a class='record-title' href='/admin/records/{id}/edit'><span class='record-icon'>{}</span><span><strong>{label_html}</strong><small>{id}</small></span></a></td><td><span class='record-date'>{}</span></td><td><div class='record-actions'><a class='icon-button' href='/admin/records/{id}/preview' aria-label='Preview {label_html}' title='Preview draft'>{}</a><a class='icon-button' href='/admin/records/{id}/edit' aria-label='Edit {label_html}' title='Edit record'>{}</a></div></td></tr>",
                icon(Icon::File),
                escape_html(&display_timestamp(&record.updated_at)),
                icon(Icon::Eye),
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
    State(state): State<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
) -> Response {
    if !state.registry.collections.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    Html(render_editor(
        &state.registry,
        &record_type,
        None,
        None,
        &session.csrf_token,
        &[],
    ))
    .into_response()
}

async fn create_record(
    State(state): State<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (data, input_errors) = record_data(&state.registry, &record_type, &form.fields);
    if !input_errors.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Html(render_editor(
                &state.registry,
                &record_type,
                Some(&data),
                None,
                &session.csrf_token,
                &input_errors,
            )),
        )
            .into_response();
    }
    match state.service.create_draft(&record_type, data).await {
        Ok(record) => Redirect::to(&format!("/admin/records/{}/edit", record.id)).into_response(),
        Err(ApplicationError::Validation(errors)) => {
            let (preserved, _) = record_data(&state.registry, &record_type, &form.fields);
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Html(render_editor(
                    &state.registry,
                    &record_type,
                    Some(&preserved),
                    None,
                    &session.csrf_token,
                    &errors
                        .iter()
                        .map(|error| error.message.clone())
                        .collect::<Vec<_>>(),
                )),
            )
                .into_response()
        }
        Err(error) => internal_error(error),
    }
}

async fn edit_record(
    State(state): State<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let record_type = record.record_type.clone();
    Html(render_editor(
        &state.registry,
        &record_type,
        Some(&record.data),
        Some(&record.id),
        &session.csrf_token,
        &[],
    ))
    .into_response()
}

async fn update_record(
    State(state): State<AppState>,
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
    let (data, input_errors) = record_data(&state.registry, &current.record_type, &form.fields);
    if !input_errors.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Html(render_editor(
                &state.registry,
                &current.record_type,
                Some(&data),
                Some(&id),
                &session.csrf_token,
                &input_errors,
            )),
        )
            .into_response();
    }
    match state.service.update_draft(&id, data).await {
        Ok(_) => Redirect::to(&format!("/admin/records/{id}/edit")).into_response(),
        Err(ApplicationError::Validation(errors)) => {
            let (preserved, _) = record_data(&state.registry, &current.record_type, &form.fields);
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Html(render_editor(
                    &state.registry,
                    &current.record_type,
                    Some(&preserved),
                    Some(&id),
                    &session.csrf_token,
                    &errors
                        .iter()
                        .map(|error| error.message.clone())
                        .collect::<Vec<_>>(),
                )),
            )
                .into_response()
        }
        Err(error) => internal_error(error),
    }
}

async fn preview_record(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    render_template(&state, &record).await
}

async fn publish_record(
    State(state): State<AppState>,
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
        Err(error) => internal_error(error),
    }
}

async fn logout(
    State(state): State<AppState>,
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
    State(state): State<AppState>,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    let record = match state.service.public_record(&id).await {
        Ok(Some(record)) if record.record_type == record_type => record,
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    render_template(&state, &record).await
}

async fn render_template(state: &AppState, record: &storage::Record) -> Response {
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
    match render_record(&source, record) {
        Ok(html) => Html(html).into_response(),
        Err(error) => {
            eprintln!("failed to render template: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn render_editor(
    registry: &Registry,
    record_type: &str,
    data: Option<&Value>,
    record_id: Option<&str>,
    csrf_token: &str,
    errors: &[String],
) -> String {
    let Some(definition) = registry.collections.get(record_type) else {
        return document(
            "Unknown collection",
            "<main class='login-page'><section class='login-card'><h1>Unknown collection</h1><p>This content type is not present in the registry.</p></section></main>",
        );
    };
    let singular_name = escape_html(&definition.singular_name);
    let collection_name = escape_html(&definition.name);
    let record_type_html = escape_html(record_type);
    let title = if record_id.is_some() {
        format!("Edit {}", definition.singular_name)
    } else {
        format!("New {}", definition.singular_name)
    };
    let mut content = format!(
        "<a class='back-link' href='/admin/{record_type_html}'>{} Back to {collection_name}</a><div class='page-header'><div class='page-heading'><p class='eyebrow'>{}</p><h1>{title}</h1><p>Shape your {singular_name}, save a draft and publish when it is ready.</p></div></div>",
        icon(Icon::ArrowLeft),
        if record_id.is_some() { "Edit record" } else { "Create record" }
    );
    if !errors.is_empty() {
        content.push_str(&format!(
            "<div class='alert' role='alert'>{}<div><h2>Please correct these errors</h2><ul>",
            icon(Icon::Alert)
        ));
        for error in errors {
            content.push_str(&format!("<li>{}</li>", escape_html(error)));
        }
        content.push_str("</ul></div></div>");
    }
    let form_action = record_id.map_or_else(
        || format!("/admin/{record_type}"),
        |id| format!("/admin/records/{id}/edit"),
    );
    content.push_str(&format!(
        "<div class='editor-grid'><form method='post' action='{}' class='editor-form'><section class='form-card'><div class='form-section'><h2 class='form-section-title'>Content</h2><input type='hidden' name='csrf_token' value='",
        escape_html(&form_action)
    ));
    content.push_str(&escape_html(csrf_token));
    content.push_str("'>");
    for (name, field) in &definition.fields {
        let current = data.and_then(|data| data.get(name));
        let input_name = escape_html(name);
        if let Field::Collection { fields, limit, .. } = field {
            render_collection_editor(
                &mut content,
                name,
                fields,
                limit.unwrap_or(MAX_COLLECTION_ITEMS),
                current,
            );
            continue;
        }
        let required = if field.is_required() {
            "<span class='required-mark' aria-label='required'>*</span>"
        } else {
            ""
        };
        content.push_str(&format!(
            "<label class='field{}'><span class='field-label'>{}{}{}</span>",
            if matches!(field, Field::Boolean { .. }) {
                " field-boolean"
            } else {
                ""
            },
            field_label(name),
            required,
            if matches!(field, Field::Datetime { .. }) {
                " <small class='field-note'>(UTC)</small>"
            } else {
                ""
            }
        ));
        match field {
            Field::Textarea {
                default,
                max_length,
                ..
            } => {
                let text = current
                    .and_then(Value::as_str)
                    .or(default.as_deref())
                    .unwrap_or_default();
                let max_length = max_length
                    .map(|max| format!(" maxlength='{max}'"))
                    .unwrap_or_default();
                content.push_str(&format!(
                    "<textarea name='{}'{}>{}</textarea>",
                    input_name,
                    max_length,
                    escape_html(text)
                ));
            }
            Field::Select {
                options,
                default,
                required,
            } => {
                render_select_input(
                    &mut content,
                    &input_name,
                    current,
                    options,
                    default.as_deref(),
                    *required,
                );
            }
            Field::Boolean { .. } => {
                let checked = current
                    .and_then(Value::as_bool)
                    .or(match field {
                        Field::Boolean { default, .. } => *default,
                        _ => None,
                    })
                    .unwrap_or(false);
                content.push_str(&format!(
                    "<input type='hidden' name='{}_present' value='true'>",
                    input_name
                ));
                content.push_str(&format!(
                    " <input type='checkbox' name='{}' value='true'{}>",
                    input_name,
                    if checked { " checked" } else { "" }
                ));
            }
            Field::Set { .. } | Field::Relation { multiple: true, .. } => {
                let text = current.map(Value::to_string).unwrap_or_default();
                content.push_str(&format!(
                    "<textarea class='code-input' name='{}'>{}</textarea>",
                    input_name,
                    escape_html(&text)
                ));
            }
            _ => render_scalar_input(&mut content, &input_name, field, current),
        }
        content.push_str("</label>");
    }
    content.push_str(&format!(
        "</div><div class='form-actions'><button class='button button-primary' type='submit'>{} Save draft</button></div></section></form><aside class='publish-card'><h2>Publishing</h2><p>Save your changes as a draft or make the current version public.</p><div class='status-box'><span class='status-dot'></span>Draft changes</div>",
        icon(Icon::Save)
    ));
    if let Some(id) = record_id {
        let id = escape_html(id);
        content.push_str(&format!(
            "<a class='button button-secondary' href='/admin/records/{id}/preview'>{} Preview draft</a><form method='post' action='/admin/records/{id}/publish'><input type='hidden' name='csrf_token' value='{}'><button class='button button-primary' type='submit'>{} Publish</button></form>",
            icon(Icon::Eye),
            escape_html(csrf_token),
            icon(Icon::Check)
        ));
    }
    content.push_str("</aside></div>");
    admin_page(registry, Some(record_type), &title, &content, csrf_token)
}

fn render_scalar_input(
    page: &mut String,
    input_name: &str,
    field: &Field,
    current: Option<&Value>,
) {
    let default = match field {
        Field::Slug { default, .. }
        | Field::Date { default, .. }
        | Field::Datetime { default, .. } => {
            default.as_ref().map(|value| Value::String(value.clone()))
        }
        Field::Number { default, .. } => default.map(Value::from),
        _ => None,
    };
    let current = current.or(default.as_ref());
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
        Field::Integer { .. } => "number",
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
        Field::Integer { min, max, .. } => {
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
        _ => {}
    }
    page.push_str(&format!(
        "<input type='{input_type}' name='{input_name}' value='{}'{attributes}>",
        escape_html(text)
    ));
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
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(month - 1) as usize];
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    format!("{day:02} {month} {year} · {hour:02}:{minute:02} UTC")
}

fn render_collection_editor(
    page: &mut String,
    name: &str,
    fields: &FieldMap,
    limit: usize,
    current: Option<&Value>,
) {
    let input_name = escape_html(name);
    let items = current.and_then(Value::as_array);
    let count = items.map_or(0, Vec::len);
    page.push_str(&format!(
        "<fieldset class='collection-field' data-collection data-field-name='{input_name}' data-limit='{limit}' data-next-index='{count}'><legend><span class='field-label'>{}</span></legend><ol class='collection-list' data-collection-items>",
        field_label(name)
    ));
    if let Some(items) = items {
        for (index, item) in items.iter().enumerate() {
            render_collection_item(page, name, fields, &index.to_string(), Some(item));
        }
    }
    page.push_str("</ol><template>");
    render_collection_item(page, name, fields, "__INDEX__", None);
    page.push_str("</template>");
    page.push_str(&format!(
        "<button class='button button-secondary button-small' type='button' data-collection-action='add'{}>{} Add item</button></fieldset>",
        if count >= limit { " disabled" } else { "" },
        icon(Icon::Plus)
    ));
}

fn render_collection_item(
    page: &mut String,
    collection_name: &str,
    fields: &FieldMap,
    index: &str,
    current: Option<&Value>,
) {
    let prefix = format!("{collection_name}.{index}");
    let escaped_prefix = escape_html(&prefix);
    let object = current.and_then(Value::as_object);
    let item_label = index
        .parse::<usize>()
        .map(|index| format!("Item {}", index + 1))
        .unwrap_or_else(|_| "New item".to_string());
    page.push_str(&format!(
        "<li class='collection-item' data-collection-item data-collection-index='{index}'><div class='collection-item-header'><strong>{item_label}</strong><div class='collection-controls'><button class='icon-button' type='button' data-collection-action='up' aria-label='Move item up' title='Move up'>{}</button><button class='icon-button' type='button' data-collection-action='down' aria-label='Move item down' title='Move down'>{}</button><button class='icon-button collection-remove' type='button' data-collection-action='remove' aria-label='Remove item' title='Remove item'>{}</button></div></div><input type='hidden' name='{escaped_prefix}.__present' value='true'>",
        icon(Icon::ArrowUp),
        icon(Icon::ArrowDown),
        icon(Icon::Trash)
    ));
    for (name, field) in fields {
        let value = object.and_then(|object| object.get(name));
        render_nested_field(page, &format!("{prefix}.{name}"), name, field, value);
    }
    page.push_str("</li>");
}

fn render_nested_field(
    page: &mut String,
    input_name: &str,
    label: &str,
    field: &Field,
    current: Option<&Value>,
) {
    let input_name = escape_html(input_name);
    let required = if field.is_required() {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    page.push_str(&format!(
        "<label class='field'><span class='field-label'>{}{}{}</span>",
        field_label(label),
        required,
        if matches!(field, Field::Datetime { .. }) {
            " <small class='field-note'>(UTC)</small>"
        } else {
            ""
        }
    ));
    match field {
        Field::Textarea {
            default,
            max_length,
            ..
        } => {
            let text = current
                .and_then(Value::as_str)
                .or(default.as_deref())
                .unwrap_or_default();
            let max_length = max_length
                .map(|max| format!(" maxlength='{max}'"))
                .unwrap_or_default();
            page.push_str(&format!(
                "<textarea name='{input_name}'{max_length}>{}</textarea>",
                escape_html(text)
            ));
        }
        Field::Select {
            options,
            default,
            required,
        } => {
            render_select_input(
                page,
                &input_name,
                current,
                options,
                default.as_deref(),
                *required,
            );
        }
        Field::Boolean { default, .. } => {
            let checked = current
                .and_then(Value::as_bool)
                .or(*default)
                .unwrap_or(false);
            page.push_str(&format!(
                "<input type='hidden' name='{input_name}_present' value='true'><input type='checkbox' name='{input_name}' value='true'{}>",
                if checked { " checked" } else { "" }
            ));
        }
        Field::Set { .. } | Field::Relation { multiple: true, .. } => {
            let text = current.map(Value::to_string).unwrap_or_default();
            page.push_str(&format!(
                "<textarea name='{input_name}'>{}</textarea>",
                escape_html(&text)
            ));
        }
        Field::Collection { .. } => page.push_str("Nested collections are not supported."),
        _ => render_scalar_input(page, &input_name, field, current),
    }
    page.push_str("</label>");
}

fn render_select_input(
    page: &mut String,
    input_name: &str,
    current: Option<&Value>,
    options: &schema::FieldOptions,
    default: Option<&str>,
    required: bool,
) {
    let selected = current
        .and_then(Value::as_str)
        .or(default)
        .unwrap_or_default();
    page.push_str(&format!(
        "<select name='{input_name}'{}>",
        if required { " required" } else { "" }
    ));
    page.push_str(&format!(
        "<option value=''{}{}>Choose an option</option>",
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
    let Some(definition) = registry.collections.get(record_type) else {
        return (
            Value::Object(Map::new()),
            vec!["Unknown collection".to_string()],
        );
    };
    let mut data = Map::new();
    let mut errors = Vec::new();
    for (name, field) in &definition.fields {
        if let Field::Collection { fields: nested, .. } = field {
            let items = parse_collection_input(name, nested, fields, &mut errors);
            data.insert(name.clone(), Value::Array(items));
            continue;
        }
        if matches!(field, Field::Boolean { .. }) {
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
    (Value::Object(data), errors)
}

fn parse_collection_input(
    name: &str,
    fields_definition: &FieldMap,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Vec<Value> {
    let prefix = format!("{name}.");
    let indices = fields
        .keys()
        .filter_map(|key| {
            let suffix = key.strip_prefix(&prefix)?;
            let (index, marker) = suffix.split_once('.')?;
            (marker == "__present")
                .then(|| index.parse::<usize>().ok())
                .flatten()
        })
        .collect::<BTreeSet<_>>();
    indices
        .into_iter()
        .map(|index| {
            let mut item = Map::new();
            for (field_name, field) in fields_definition.iter() {
                let input_name = format!("{name}.{index}.{field_name}");
                if matches!(field, Field::Boolean { .. }) {
                    if fields.contains_key(&format!("{input_name}_present")) {
                        item.insert(
                            field_name.clone(),
                            Value::Bool(
                                fields
                                    .get(&input_name)
                                    .is_some_and(|value| value == "true" || value == "on"),
                            ),
                        );
                    }
                    continue;
                }
                let Some(value) = fields.get(&input_name) else {
                    continue;
                };
                if let Some(value) = parse_field_input(&input_name, field, value, errors) {
                    item.insert(field_name.clone(), value);
                }
            }
            Value::Object(item)
        })
        .collect()
}

fn parse_field_input(
    name: &str,
    field: &Field,
    value: &str,
    errors: &mut Vec<String>,
) -> Option<Value> {
    match field {
        Field::Text { .. } | Field::Textarea { .. } => Some(Value::String(value.to_string())),
        Field::Slug { uses: Some(_), .. } => Some(Value::String(value.to_string())),
        Field::Slug { .. } | Field::Date { .. } => {
            (!value.is_empty()).then(|| Value::String(value.to_string()))
        }
        Field::Datetime { .. } => {
            if value.is_empty() {
                None
            } else if let Some(datetime) = datetime_from_input(value) {
                Some(Value::String(datetime))
            } else {
                errors.push(format!("{name} must be a valid UTC date and time"));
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
                        errors.push(format!("{name} must be a finite number"));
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
                errors.push(format!("{name} must be an integer"));
                None
            }
        },
        Field::Boolean { .. } => Some(Value::Bool(value == "true" || value == "on")),
        Field::Set { .. } | Field::Relation { multiple: true, .. } => {
            match serde_json::from_str::<Value>(value) {
                Ok(value) => Some(value),
                Err(_) => {
                    errors.push(format!("{name} must be valid JSON"));
                    None
                }
            }
        }
        Field::Relation {
            multiple: false, ..
        } => (!value.trim().is_empty()).then(|| Value::String(value.to_string())),
        Field::Collection { .. } => {
            errors.push(format!("{name} cannot contain a nested collection"));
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

        let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[]);
        assert!(page.contains("<textarea name='summary' maxlength='80'>"));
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

        let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[]);
        assert!(page.contains("data-slug-source='title'"));
        assert!(page.contains("maxlength='80'"));
        assert!(page.contains("type='date' name='publication_date'"));
        assert!(page.contains("type='datetime-local' name='published_at'"));
        assert!(page.contains("value='2026-12-13T10:15:00'"));
        assert!(page.contains("type='number' name='rating' value='4.5' step='any' min='0' max='5'"));
        assert!(page.contains("(UTC)"));
        assert!(page.contains("type='date' name='sections.0.publication_date'"));

        let invalid = HashMap::from([
            ("published_at".to_string(), "not-a-date".to_string()),
            ("rating".to_string(), "not-a-number".to_string()),
        ]);
        let (data, errors) = record_data(&registry, "articles", &invalid);
        assert_eq!(errors.len(), 2);
        assert_eq!(data["published_at"], "not-a-date");
        assert_eq!(data["rating"], "not-a-number");
        let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[]);
        assert!(page.contains("type='text' name='published_at' value='not-a-date'"));
        assert!(page.contains("type='text' name='rating' value='not-a-number'"));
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

        let page = render_editor(&registry, "pages", Some(&data), None, "csrf", &[]);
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
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n        required: true\n      featured:\n        type: boolean\n        default: true\n      views:\n        type: integer\n        min: 0\n      sections:\n        type: collection\n        limit: 3\n        fields:\n          heading:\n            type: text\n            required: true\n",
            )
            .unwrap(),
        );
        let repository = SqliteRepository::connect(&database_url).await.unwrap();
        let repository: Arc<dyn Repository> = Arc::new(repository);
        let service = Arc::new(application::ContentService::new(
            registry.clone(),
            repository,
        ));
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
        let router = auth_router(AppState::new(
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
        ));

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
        let page = to_bytes(new_record.into_body(), usize::MAX).await.unwrap();
        let page = String::from_utf8(page.to_vec()).unwrap();
        assert!(page.contains("data-collection-action='add'"));
        assert!(page.contains("<form method='post' action='/admin/articles' class='editor-form'>"));
        let marker = "name='csrf_token' value='";
        let csrf_token = page
            .split_once(marker)
            .and_then(|(_, tail)| tail.split_once('\''))
            .map(|(value, _)| value)
            .unwrap();

        let invalid_form = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf_token}&title=Invalid&featured_present=true&featured=true&views=-1"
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

        let create = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf_token}&title=%3Cscript%3Ehello%3C%2Fscript%3E&sections.0.__present=true&sections.0.heading=Intro&sections.1.__present=true&sections.1.heading=Details"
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
            .and_then(|path| path.strip_suffix("/edit"))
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
        assert!(!public_after_edit_html.contains("New draft"));

        drop(router);
        drop(registry);
        let reopened: Arc<dyn Repository> =
            Arc::from(storage::create_repository(&database_url).await.unwrap());
        let persisted = reopened.read_published(record_id).await.unwrap().unwrap();
        assert_eq!(persisted.data["title"], "<script>hello</script>");
        drop(reopened);
        std::fs::remove_file(database_path).unwrap();
    }
}
