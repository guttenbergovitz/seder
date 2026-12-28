use super::{
    admin_page, csrf_valid, escape_html, internal_error, random_token, AppState,
    AuthenticatedSession,
};
use crate::schema_change::{self, Decision};
use axum::{
    extract::{Form, Query, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{Html, IntoResponse, Response},
    Extension,
};
use serde::Deserialize;
use std::fmt::Write as _;
use std::{
    error::Error,
    fs::{self, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use storage::Repository;
use tokio::sync::RwLock;

const SETTINGS_PATH: &str = "/admin/settings/schema";
const MAX_SCHEMA_BYTES: usize = 256 * 1024;
type BoxError = Box<dyn Error + Send + Sync>;

pub struct Editor {
    path: PathBuf,
    repository: Arc<dyn Repository>,
    known_files: Mutex<Vec<PathBuf>>,
}

impl Editor {
    pub fn new(path: PathBuf, repository: Arc<dyn Repository>) -> Self {
        let known_files = crate::schema_files::load(&path, None).map_or_else(
            |_| vec![path.clone()],
            |schema| schema.files.into_iter().map(|(path, _)| path).collect(),
        );
        Self {
            path,
            repository,
            known_files: Mutex::new(known_files),
        }
    }
    fn snapshot(
        &self,
        registry: &schema::Registry,
    ) -> Result<crate::schema_files::SchemaFiles, BoxError> {
        if let Ok(files) = crate::schema_files::load(&self.path, None) {
            *self.known_files.lock().map_err(|error| error.to_string())? =
                files.files.iter().map(|(path, _)| path.clone()).collect();
            Ok(files)
        } else {
            let paths = self.known_files.lock().map_err(|error| error.to_string())?;
            let files = paths
                .iter()
                .map(|path| {
                    let content = fs::read_to_string(path)?;
                    Ok((path.clone(), content))
                })
                .collect::<Result<Vec<_>, std::io::Error>>()?;
            Ok(crate::schema_files::SchemaFiles {
                registry: registry.clone(),
                files,
            })
        }
    }
}

pub struct Runtime {
    active: RwLock<AppState>,
    editor: Option<Editor>,
}

impl Runtime {
    pub fn new(state: AppState, editor: Option<Editor>) -> Self {
        Self {
            active: RwLock::new(state),
            editor,
        }
    }

    pub async fn run_sources(&self) {
        // Cloned so that a long run does not hold up a schema change.
        let service = Arc::clone(&self.active.read().await.service);
        service.run_due_sources().await;
    }

    pub async fn run_schedule(&self, now: i64) -> Result<(), BoxError> {
        self.active
            .read()
            .await
            .service
            .apply_due_schedules(now)
            .await?;
        Ok(())
    }
}

pub(super) async fn snapshot(
    State(runtime): State<Arc<Runtime>>,
    mut request: Request,
    next: Next,
) -> Response {
    // Keep admitted writes inside the read permit even if the client disconnects.
    if runtime.editor.is_some() {
        match tokio::spawn(async move {
            let state = runtime.active.read().await;
            request.extensions_mut().insert(state.clone());
            let response = next.run(request).await;
            drop(state);
            response
        })
        .await
        {
            Ok(response) => response,
            Err(error) => internal_error(error),
        }
    } else {
        request
            .extensions_mut()
            .insert(runtime.active.read().await.clone());
        next.run(request).await
    }
}

#[derive(Deserialize)]
pub(super) struct SchemaForm {
    csrf_token: String,
    version: String,
    #[serde(default)]
    file: usize,
    yaml: String,
    intent: Intent,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Intent {
    Check,
    Save,
    Reload,
}

#[derive(Default, Deserialize)]
pub(super) struct Selection {
    #[serde(default)]
    file: usize,
}

pub(super) async fn page(
    State(runtime): State<Arc<Runtime>>,
    Extension(session): Extension<AuthenticatedSession>,
    Query(selection): Query<Selection>,
) -> Response {
    if !session.role.can_manage_settings() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let state = runtime.active.read().await;
    let Some(editor) = &runtime.editor else {
        return Html(render(
            &state,
            &session,
            &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
            None,
            None,
        ))
        .into_response();
    };
    match editor.snapshot(&state.content_registry) {
        Ok(files) => {
            let Some((_, yaml)) = files.files.get(selection.file) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            Html(render(
                &state,
                &session,
                &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
                Some((&files, selection.file, yaml, &files.version())),
                None,
            ))
            .into_response()
        }
        Err(error) => internal_error(error),
    }
}

pub(super) async fn apply(
    State(runtime): State<Arc<Runtime>>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<SchemaForm>,
) -> Response {
    if !session.role.can_manage_settings()
        || runtime.editor.is_none()
        || !csrf_valid(&form.csrf_token, &session.csrf_token)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if form.yaml.len() > MAX_SCHEMA_BYTES {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    match tokio::spawn(async move {
        let Some(editor) = &runtime.editor else { return StatusCode::FORBIDDEN.into_response(); };
        // The lock covers only this snapshot. The reload check reads stored records, which can
        // take a while, and it must not hold back readers such as /health.
        let base = Arc::clone(&runtime.active.read().await.content_registry);
        let files = match editor.snapshot(&base) {
            Ok(files) => files,
            Err(error) => return internal_error(error),
        };
        let Some((path, disk)) = files.files.get(form.file) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let disk_version = files.version();
        let edited = form.yaml.replace("\r\n", "\n");
        let candidate = match form.intent { Intent::Reload => disk.clone(), _ => edited };
        if matches!(form.intent, Intent::Save) && form.version != disk_version {
            let state = runtime.active.read().await;
            return (StatusCode::CONFLICT, Html(render(
                &state, &session, &super::ui::readable_types(&state.service, &state.registry, &session.role).await, Some((&files, form.file, &candidate, &form.version)),
                Some((false, "A schema file has changed since this form opened. Reload Settings to review it.")),
            ))).into_response();
        }
        let result = match prepare(editor, &base, path, &candidate).await {
            Ok(prepared) => {
                commit(editor, &runtime.active, &base, path, &candidate, &disk_version, &form.intent, prepared).await
            }
            Err(error) => Err(error),
        };
        let state = runtime.active.read().await;
        let (status, success, message) = match result {
            Ok(message) => (StatusCode::OK, true, message),
            Err(error) => (StatusCode::UNPROCESSABLE_ENTITY, false, error.to_string()),
        };
        let selected_path = path.clone();
        let current = editor.snapshot(&state.content_registry).unwrap_or(files);
        let selected = current.files.iter().position(|(path, _)| path == &selected_path).unwrap_or(0);
        let next_version = if success && matches!(form.intent, Intent::Save | Intent::Reload) {
            current.version()
        } else {
            form.version
        };
        (status, Html(render(&state, &session, &super::ui::readable_types(&state.service, &state.registry, &session.role).await,
            Some((&current, selected, &candidate, &next_version)), Some((success, &message))))).into_response()
    }).await {
        Ok(response) => response,
        Err(error) => internal_error(error),
    }
}

/// What a reload found. Computed without the state lock, so it can be stale by the time it is
/// committed; `commit` checks that.
struct Prepared {
    registry: schema::Registry,
    evaluation: schema_change::Evaluation,
    report: String,
}

async fn prepare(
    editor: &Editor,
    base: &schema::Registry,
    path: &Path,
    candidate: &str,
) -> Result<Prepared, BoxError> {
    let registry = crate::schema_files::load(&editor.path, Some((path, candidate)))?.registry;
    let evaluation =
        schema_change::evaluate_reload(editor.repository.as_ref(), base, &registry).await?;
    let report = match &evaluation.decision {
        Decision::Refuse(plan) | Decision::NeedsAcknowledgement(plan) => {
            return Err(schema_change::report(plan).into());
        }
        Decision::Accept(plan) => format!("\n{}", schema_change::report(plan)),
        Decision::Unchanged | Decision::Record => String::new(),
    };
    Ok(Prepared {
        registry,
        evaluation,
        report,
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "one call site; each argument is a distinct check input"
)]
async fn commit(
    editor: &Editor,
    active: &RwLock<AppState>,
    base: &Arc<schema::Registry>,
    path: &Path,
    candidate: &str,
    disk_version: &str,
    intent: &Intent,
    prepared: Prepared,
) -> Result<String, BoxError> {
    let Prepared {
        registry,
        evaluation,
        report,
    } = prepared;
    if matches!(intent, Intent::Check) {
        return Ok(format!("Schema is valid.{report}"));
    }
    let mut state = active.write().await;
    // Another reload committed while this one was being checked, so its check is stale.
    if !Arc::ptr_eq(&state.content_registry, base) {
        return Err(
            "The schema changed while it was being checked. Reload Settings and try again.".into(),
        );
    }
    if editor.snapshot(&state.content_registry)?.version() != disk_version {
        return Err("The file changed during validation. Reload Settings and try again.".into());
    }
    if matches!(intent, Intent::Save) {
        save(editor, &state, path, candidate, disk_version, &evaluation).await?;
    } else {
        evaluation.record(editor.repository.as_ref()).await?;
    }
    state.replace_schema(Arc::new(registry));
    Ok(format!("Schema reloaded.{report}"))
}

async fn save(
    editor: &Editor,
    state: &AppState,
    path: &Path,
    candidate: &str,
    disk_version: &str,
    evaluation: &schema_change::Evaluation,
) -> Result<(), BoxError> {
    let staged = path.with_file_name(format!(".seder-schema-{}.tmp", random_token()?));
    let original_bytes = fs::read(path)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)?;
    let repository = editor.repository.as_ref();
    let result = async {
        file.set_permissions(fs::metadata(path)?.permissions())?;
        file.write_all(candidate.as_bytes())?;
        file.sync_all()?;
        drop(file);
        evaluation.record(repository).await?;
        let publish_file = || -> Result<(), BoxError> {
            // Re-check both the schema tree version and the exact target bytes right before
            // the atomic rename to close the save TOCTOU window (`seder-9nx.25`).
            if editor.snapshot(&state.content_registry)?.version() != disk_version
                || fs::read(path)? != original_bytes
            {
                return Err(
                    "The file changed during the save. Reload Settings and try again.".into(),
                );
            }
            fs::rename(&staged, path)?;
            // Fsync the parent directory entry so a power loss right after rename cannot
            // drop the directory update (`seder-9nx.25`).
            if let Some(parent) = path.parent() {
                let dir_path = if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
                if let Ok(dir) = fs::File::open(dir_path) {
                    dir.sync_all()?;
                }
            }
            Ok(())
        };
        if let Err(error) = publish_file() {
            if let Err(rollback) =
                schema_change::roll_back(repository, evaluation, &state.content_registry).await
            {
                return Err(
                    format!("{error}; the schema checkpoint was not restored: {rollback}").into(),
                );
            }
            return Err(error);
        }
        Ok::<(), BoxError>(())
    }
    .await;
    if result.is_err() {
        if let Err(error) = fs::remove_file(&staged) {
            tracing::warn!(error = %error, "Could not remove staged schema file");
        }
    }
    result
}

fn render(
    state: &AppState,
    session: &AuthenticatedSession,
    readable: &std::collections::HashSet<String>,
    editor: Option<(&crate::schema_files::SchemaFiles, usize, &str, &str)>,
    notice: Option<(bool, &str)>,
) -> String {
    use super::ui::{form_action, labelled_field, ButtonVariant};
    let mut content = "<div class='page-header'><div class='page-heading'><h1>Settings</h1></div></div><section class='ui-box ui-stack' aria-labelledby='schema-heading'><h2 id='schema-heading'>Content schema</h2>".to_owned();
    if let Some((success, message)) = notice {
        let role = if success { "status" } else { "alert" };
        let _ = write!(
            content,
            "<pre class='readonly-value' role='{role}'>{}</pre>",
            escape_html(message)
        );
    }
    if let Some((files, selected, yaml, version)) = editor {
        if files.files.len() > 1 {
            content.push_str("<nav aria-label='Schema files' class='ui-cluster'>");
            for (index, (path, _)) in files.files.iter().enumerate() {
                let name = path
                    .strip_prefix(files.files[0].0.parent().unwrap_or(Path::new("")))
                    .unwrap_or(path);
                let _ = write!(
                    content,
                    "<a href='{SETTINGS_PATH}?file={index}'{}>{}</a>",
                    if index == selected {
                        " aria-current='page'"
                    } else {
                        ""
                    },
                    escape_html(&name.to_string_lossy())
                );
            }
            content.push_str("</nav>");
        }
        let filename = files.files.get(selected).map_or_default(|(path, _)| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
        });
        let _ = write!(content, "<form class='ui-stack' method='post' action='{SETTINGS_PATH}'><input type='hidden' name='csrf_token' value='{}'><input type='hidden' name='version' value='{}'><input type='hidden' name='file' value='{selected}'>{}<textarea class='code-input' id='schema-yaml' name='yaml' rows='24' spellcheck='false'>\n{}</textarea></div><div class='ui-cluster'>",
            escape_html(&session.csrf_token), escape_html(version), labelled_field("schema-yaml", &escape_html(&filename), "", ""), escape_html(yaml),
        );
        // Only the Save button is primary. Named submitters select the action.
        for (intent, label, variant) in [
            ("check", "Check YAML", ButtonVariant::Secondary),
            ("reload", "Reload from disk", ButtonVariant::Secondary),
            ("save", "Save and reload", ButtonVariant::Primary),
        ] {
            content.push_str(&form_action(variant, label, intent));
        }
        content.push_str("</div></form>");
    } else {
        content.push_str("<p>Schema editing is disabled. Start Seder with <code>ENABLE_SCHEMA_EDITOR=1</code> to enable it for development.</p>");
    }
    content.push_str("</section>");
    admin_page(
        &state.registry,
        &session.role,
        readable,
        Some("/settings/schema"),
        "Settings",
        &content,
        &session.csrf_token,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin;
    use axum::{
        body::{to_bytes, Body},
        http::{header, Request},
        Router,
    };
    use storage::prelude::*;
    use storage::sqlite::SqliteRepository;
    use tower::ServiceExt;

    const YAML: &str = "# <schema>\ncollections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n";

    async fn state(repository: Arc<dyn Repository>) -> AppState {
        let registry = Arc::new(schema_change::parse_registry(YAML).unwrap());
        schema_change::check(repository.as_ref(), &registry, YAML, false)
            .await
            .unwrap();
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            repository,
        ));
        let graphql = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
        let state = AppState::new(
            service,
            registry,
            graphql,
            None,
            None,
            PathBuf::new(),
            false,
        );
        let admin_user = storage::User {
            email: None,
            id: "admin-test".into(),
            username: "admin".into(),
            password_hash: "hash".into(),
            role: storage::Role::Admin,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        };
        let _ = state
            .service
            .identity()
            .bootstrap_admin(&admin_user)
            .await
            .unwrap();
        state
            .service
            .identity()
            .create_session(&storage::Session {
                token_hash: crate::auth::hash_token("test"),
                user_id: "admin-test".into(),
                csrf_token: "expected".into(),
                expires_at: crate::auth::now_unix() + 60,
                created_at: crate::auth::now_unix(),
            })
            .await
            .unwrap();
        state
    }

    async fn send(app: &Router, request: Request<Body>) -> (StatusCode, String) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    fn get(path: &str) -> Request<Body> {
        Request::get(path)
            .header(header::COOKIE, "seder_session=test")
            .body(Body::empty())
            .unwrap()
    }

    async fn submit(
        app: &Router,
        csrf: &str,
        intent: &str,
        fingerprint: &str,
        yaml: &str,
    ) -> (StatusCode, String) {
        let escaped: String = yaml.bytes().map(|byte| format!("%{byte:02X}")).collect();
        send(
            app,
            Request::post(SETTINGS_PATH)
                .header(header::COOKIE, "seder_session=test")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf_token={csrf}&intent={intent}&version={fingerprint}&yaml={escaped}"
                )))
                .unwrap(),
        )
        .await
    }

    async fn graphql_accepts(app: &Router, field: &str) -> bool {
        let body = serde_json::json!({
            "query": format!(r#"{{ validateDocument(type:"articles", data: {{ {field}: "Example" }}) {{ valid }} }}"#),
        });
        let (status, body) = send(
            app,
            Request::post("/graphql")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let result: serde_json::Value = serde_json::from_str(&body).unwrap();
        result["data"]["validateDocument"]["valid"]
            .as_bool()
            .unwrap()
    }

    #[tokio::test]
    async fn settings_requires_authentication_and_defaults_to_read_only() {
        let repository = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let state = state(repository).await;
        let runtime = Arc::new(Runtime::new(state.clone(), None));
        let app = admin::router(state, runtime, false);
        let anonymous = Request::get(SETTINGS_PATH).body(Body::empty()).unwrap();
        assert_eq!(send(&app, anonymous).await.0, StatusCode::SEE_OTHER);
        let (status, page) = send(&app, get(SETTINGS_PATH)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains("Schema editing is disabled"));
        assert!(!page.contains("name='yaml'"));
        assert_eq!(
            submit(&app, "expected", "save", "", YAML).await.0,
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn a_reload_checked_against_an_older_schema_is_not_committed() {
        let directory =
            std::env::temp_dir().join(format!("seder-stale-reload-{}", random_token().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("schema.yaml");
        fs::write(&path, YAML).unwrap();
        let repository = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let editor = Editor::new(path.clone(), Arc::<SqliteRepository>::clone(&repository));
        let active = RwLock::new(state(Arc::<SqliteRepository>::clone(&repository)).await);
        let stored_before = repository.get_metadata("schema_hash").await.unwrap();

        // The check runs against the schema loaded now, without holding the state lock.
        let base = Arc::clone(&active.read().await.content_registry);
        let disk_version = editor.snapshot(&base).unwrap().version();
        let edited = format!("{YAML}      subtitle: {{type: text}}\n");
        let prepared = prepare(&editor, &base, &path, &edited).await.unwrap();

        // Meanwhile another reload commits a different schema.
        let other = Arc::new(schema_change::parse_registry(&edited).unwrap());
        active.write().await.replace_schema(other);

        let error = commit(
            &editor,
            &active,
            &base,
            &path,
            &edited,
            &disk_version,
            &Intent::Reload,
            prepared,
        )
        .await
        .err()
        .unwrap();
        assert!(error
            .to_string()
            .contains("changed while it was being checked"));
        assert_eq!(
            repository.get_metadata("schema_hash").await.unwrap(),
            stored_before
        );
    }

    #[tokio::test]
    async fn settings_applies_safe_changes_to_admin_and_graphql() {
        let directory =
            std::env::temp_dir().join(format!("seder-test-schema-{}", random_token().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("schema.yaml");
        fs::write(&path, YAML).unwrap();
        let repository = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let state = state(Arc::<SqliteRepository>::clone(&repository)).await;
        state
            .service
            .create_draft("articles", serde_json::json!({"title": "Existing"}))
            .await
            .unwrap();
        let runtime = Arc::new(Runtime::new(
            state.clone(),
            Some(Editor::new(
                path.clone(),
                Arc::<SqliteRepository>::clone(&repository),
            )),
        ));
        let app = admin::router(state, runtime, false);

        let (status, page) = send(&app, get(SETTINGS_PATH)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains("# &lt;schema&gt;"));
        let original = crate::schema_files::load(&path, None).unwrap().version();
        let proposed = format!("{YAML}      subtitle: {{type: text}}\n");
        let removed = YAML.replace("      title: {type: text}", "      subtitle: {type: text}");
        assert_eq!(
            submit(&app, "bad", "save", &original, &proposed).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            submit(&app, "expected", "save", &original, "[").await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let (status, report) = submit(&app, "expected", "save", &original, &removed).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(report.contains("title"));
        assert_eq!(
            submit(&app, "expected", "check", &original, &proposed)
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), YAML);
        assert!(!graphql_accepts(&app, "subtitle").await);

        assert_eq!(
            submit(&app, "expected", "save", &original, &proposed)
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), proposed);
        assert!(graphql_accepts(&app, "subtitle").await);
        assert!(send(&app, get("/admin/articles/new"))
            .await
            .1
            .contains("name='subtitle'"));
        assert_eq!(
            submit(&app, "expected", "save", &original, YAML).await.0,
            StatusCode::CONFLICT
        );

        fs::write(&path, "[").unwrap();
        assert_eq!(
            submit(&app, "expected", "reload", "", "").await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert!(graphql_accepts(&app, "subtitle").await);
        fs::write(&path, format!("{proposed}      summary: {{type: text}}\n")).unwrap();
        assert_eq!(
            submit(&app, "expected", "reload", "", "").await.0,
            StatusCode::OK
        );
        assert!(graphql_accepts(&app, "summary").await);
        assert!(send(&app, get("/admin/articles/new"))
            .await
            .1
            .contains("name='summary'"));
        assert!(repository
            .get_metadata("schema_definition")
            .await
            .unwrap()
            .unwrap()
            .contains("summary"));
        fs::remove_dir_all(directory).unwrap();
    }
    #[tokio::test]
    async fn edits_imported_file_and_detects_changes_in_other_files() {
        let directory =
            std::env::temp_dir().join(format!("seder-import-editor-{}", random_token().unwrap()));
        fs::create_dir(&directory).unwrap();
        let entry = directory.join("schema.yaml");
        let fragment = directory.join("articles.yaml");
        fs::write(&entry, "imports: [articles.yaml]\n").unwrap();
        fs::write(&fragment, YAML).unwrap();
        let repository = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let state = state(Arc::<SqliteRepository>::clone(&repository)).await;
        let runtime = Arc::new(Runtime::new(
            state.clone(),
            Some(Editor::new(entry.clone(), repository)),
        ));
        let app = admin::router(state, runtime, false);
        let (status, page) = send(&app, get("/admin/settings/schema?file=1")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains("articles.yaml"));
        assert!(page.contains("name='file' value='1'"));
        let original = crate::schema_files::load(&entry, None).unwrap().version();
        let updated = format!("{YAML}      subtitle: {{type: text}}\n");
        let encoded: String = updated.bytes().map(|byte| format!("%{byte:02X}")).collect();
        let request = |fingerprint: &str| {
            Request::post(SETTINGS_PATH)
                .header(header::COOKIE, "seder_session=test")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf_token=expected&intent=save&file=1&version={fingerprint}&yaml={encoded}"
                )))
                .unwrap()
        };
        fs::write(&entry, "# changed\nimports: [articles.yaml]\n").unwrap();
        assert_eq!(send(&app, request(&original)).await.0, StatusCode::CONFLICT);
        assert_eq!(fs::read_to_string(&fragment).unwrap(), YAML);
        let latest = crate::schema_files::load(&entry, None).unwrap().version();
        assert_eq!(send(&app, request(&latest)).await.0, StatusCode::OK);
        assert_eq!(fs::read_to_string(&fragment).unwrap(), updated);
        assert!(graphql_accepts(&app, "subtitle").await);
        fs::remove_dir_all(directory).unwrap();
    }
}
