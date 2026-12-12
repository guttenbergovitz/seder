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
use schema::{Field, Registry};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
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
    let login = Router::new().route("/login", get(login_page).post(login));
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
    Html(
        "<!doctype html><html lang='en'><meta charset='utf-8'><title>Sign in</title><h1>Sign in</h1><form method='post'><label>Username <input name='username' autocomplete='username' required></label><label>Password <input type='password' name='password' autocomplete='current-password' required></label><button>Sign in</button></form></html>"
            .to_string(),
    )
}

async fn login(State(state): State<AppState>, Form(form): Form<LoginForm>) -> Response {
    let Some(credentials) = state.admin_credentials.clone() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Set ADMIN_USERNAME and ADMIN_PASSWORD to enable administrator login.",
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
            Html(
                "<p>Invalid username or password.</p><a href='/admin/login'>Try again</a>"
                    .to_string(),
            ),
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
    let mut page = "<!doctype html><html lang='en'><meta charset='utf-8'><title>Seder administration</title><h1>Content</h1><ul>".to_owned();
    for (key, definition) in &state.registry.collections {
        page.push_str(&format!(
            "<li><a href='/admin/{}'>{}</a></li>",
            escape_html(key),
            escape_html(&definition.name)
        ));
    }
    page.push_str("</ul>");
    page.push_str(&logout_form(&session.csrf_token));
    Html(page)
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
    let mut page = format!(
        "<!doctype html><html lang='en'><meta charset='utf-8'><title>{}</title><h1>{}</h1><a href='/admin/{}/new'>Create {}</a><ul>",
        escape_html(&definition.name),
        escape_html(&definition.name),
        escape_html(&record_type),
        escape_html(&definition.singular_name)
    );
    for record in records {
        let label = record
            .data
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(&record.id);
        page.push_str(&format!(
            "<li><a href='/admin/records/{}/edit'>{}</a> · <a href='/admin/records/{}/preview'>Preview</a></li>",
            escape_html(&record.id),
            escape_html(label),
            escape_html(&record.id)
        ));
    }
    page.push_str("</ul><a href='/admin/'>Back</a>");
    page.push_str(&logout_form(&session.csrf_token));
    Html(page).into_response()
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
        return "<!doctype html><html><h1>Unknown collection</h1></html>".to_string();
    };
    let mut page = format!(
        "<!doctype html><html lang='en'><meta charset='utf-8'><title>Edit {}</title><h1>{}</h1>",
        escape_html(&definition.singular_name),
        escape_html(&definition.singular_name)
    );
    if !errors.is_empty() {
        page.push_str("<div role='alert'><h2>Please correct these errors</h2><ul>");
        for error in errors {
            page.push_str(&format!("<li>{}</li>", escape_html(error)));
        }
        page.push_str("</ul></div>");
    }
    page.push_str("<form method='post'><input type='hidden' name='csrf_token' value='");
    page.push_str(&escape_html(csrf_token));
    page.push_str("'>");
    for (name, field) in &definition.fields {
        let current = data.and_then(|data| data.get(name));
        let label = escape_html(name);
        page.push_str(&format!("<label>{label}"));
        match field {
            Field::Boolean { .. } => {
                let checked = current
                    .and_then(Value::as_bool)
                    .or(match field {
                        Field::Boolean { default, .. } => *default,
                        _ => None,
                    })
                    .unwrap_or(false);
                page.push_str(&format!(
                    "<input type='hidden' name='{}_present' value='true'>",
                    label
                ));
                page.push_str(&format!(
                    " <input type='checkbox' name='{}' value='true'{}>",
                    label,
                    if checked { " checked" } else { "" }
                ));
            }
            Field::Set { .. } | Field::Relation { multiple: true, .. } => {
                let text = current.map(Value::to_string).unwrap_or_default();
                page.push_str(&format!(
                    "<textarea name='{}'>{}</textarea>",
                    label,
                    escape_html(&text)
                ));
            }
            _ => {
                let text = current
                    .map(|value| {
                        value
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| value.to_string())
                    })
                    .unwrap_or_default();
                page.push_str(&format!(
                    " <input type='{}' name='{}' value='{}'>",
                    if matches!(field, Field::Integer { .. }) {
                        "number"
                    } else {
                        "text"
                    },
                    label,
                    escape_html(&text)
                ));
            }
        }
        if field.is_required() {
            page.push_str(" <span aria-label='required'>*</span>");
        }
        page.push_str("</label>");
    }
    page.push_str("<button type='submit'>Save draft</button></form>");
    if let Some(id) = record_id {
        page.push_str(&format!(
            "<a href='/admin/records/{}/preview'>Preview draft</a><form method='post' action='/admin/records/{}/publish'><input type='hidden' name='csrf_token' value='{}'><button>Publish</button></form>",
            escape_html(id),
            escape_html(id),
            escape_html(csrf_token)
        ));
    }
    page.push_str("</html>");
    page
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
        let parsed = match field {
            Field::Text { .. } => Some(Value::String(value.clone())),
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
            } => (!value.trim().is_empty()).then(|| Value::String(value.clone())),
        };
        if let Some(value) = parsed {
            data.insert(name.clone(), value);
        }
    }
    (Value::Object(data), errors)
}

fn logout_form(csrf_token: &str) -> String {
    format!(
        "<form method='post' action='/admin/logout'><input type='hidden' name='csrf_token' value='{}'><button>Sign out</button></form>",
        escape_html(csrf_token)
    )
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

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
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
    fn csrf_comparison_rejects_mismatch_and_accepts_equal_values() {
        assert!(csrf_valid("token", "token"));
        assert!(!csrf_valid("token", "other"));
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
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n        required: true\n      featured:\n        type: boolean\n        default: true\n      views:\n        type: integer\n        min: 0\n",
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
                        "csrf_token={csrf_token}&title=%3Cscript%3Ehello%3C%2Fscript%3E"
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
            "query": format!("query {{ getDocument(id: \"{record_id}\") {{ id }} }}")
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
