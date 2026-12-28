//! The `seder` binary: command line, HTTP server and delivery APIs.

// Production code only: ADR 0092 excludes `cfg(test)` code from the ratchet.
#![cfg_attr(not(test), deny(missing_docs, clippy::pedantic))]

use application::{publication_clock, ContentService};
use async_graphql::{EmptySubscription, Schema};
use axum::{http::HeaderMap, response::Html, Extension};
use schema::Registry;
use std::{env, error::Error, fs, path::PathBuf, sync::Arc};
use storage::Repository;

mod admin;
mod auth;
mod client_ip;
mod codegen;
mod content_sync;
mod cors;
#[expect(
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    reason = "async-graphql derives and resolvers require `async` signatures"
)]
mod graphql;
mod init;
mod limits;
mod llms;
mod mcp;
mod metrics;
mod migrate;
mod oidc;
mod preview_token;
mod pull;
mod rest;
mod roles_cli;
mod schema_change;
mod schema_files;
mod source_cli;
mod telemetry;
mod totp;
use admin::{AdminCredentials, AppState};
use graphql::{AuthenticatedRole, MutationAccess, MutationRoot, QueryRoot};

/// GraphQL schema served by the binary.
pub type AppSchema = Schema<QueryRoot, MutationRoot, EmptySubscription>;

/// Every subcommand `main` handles before starting the server. A word not listed here is
/// refused, so a mistyped command never starts the server. A test checks this list against
/// the handlers, so a new subcommand cannot be left out.
const SUBCOMMANDS: &[&str] = &[
    "init",
    "migrate",
    "schema-plan",
    "verify",
    "content",
    "pull",
    "codegen",
    "backup",
    "restore",
    "roles",
    "reset-admin",
    "reset-totp",
    "reindex-search",
    "source",
];

/// `MEDIA_MAX_BYTES`: one upload's byte cap, 1 byte to 100 MiB.
fn parse_media_max_bytes(value: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .ok()
        .filter(|bytes| (1..=100 * 1024 * 1024).contains(bytes))
        .ok_or_else(|| "MEDIA_MAX_BYTES must be a byte count between 1 and 104857600".to_string())
}

/// `TRASH_RETENTION_DAYS`: whole days, at least one.
fn parse_trash_retention_days(value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|days| *days >= 1)
        .ok_or_else(|| {
            "TRASH_RETENTION_DAYS must be a whole number of days, at least 1".to_string()
        })
}

/// The bootstrap administrator needs both values or neither, and neither may be empty.
fn check_admin_pair(username: Option<&str>, password: Option<&str>) -> Result<(), String> {
    match (username, password) {
        (Some(username), Some(password)) => {
            if username.trim().is_empty() || password.is_empty() {
                Err("ADMIN_USERNAME and ADMIN_PASSWORD must not be empty".to_string())
            } else {
                Ok(())
            }
        }
        (None, None) => Ok(()),
        _ => Err(
            "ADMIN_USERNAME and ADMIN_PASSWORD must either both be set or both be absent"
                .to_string(),
        ),
    }
}

/// Checks every setting the server reads at startup, without changing storage or files.
/// Each value is parsed the same way startup parses it, so a bad one fails here.
fn validate_server_env() -> Result<(), Box<dyn Error + Send + Sync>> {
    let username = env::var("ADMIN_USERNAME").ok();
    let password = env::var("ADMIN_PASSWORD").ok();
    check_admin_pair(username.as_deref(), password.as_deref())?;
    let schema_path = env::var("SCHEMA_PATH").unwrap_or_else(|_| "./contenttypes.yaml".to_string());
    schema_files::load(std::path::Path::new(&schema_path), None)?;
    if let Ok(value) = env::var("MEDIA_MAX_BYTES") {
        parse_media_max_bytes(&value)?;
    }
    if let Ok(value) = env::var("TRASH_RETENTION_DAYS") {
        parse_trash_retention_days(&value)?;
    }
    let presets = match env::var("MEDIA_PRESETS") {
        Ok(path) => std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read MEDIA_PRESETS file {path}: {error}"))?,
        Err(_) => application::media::DEFAULT_PRESETS.to_string(),
    };
    let mut media =
        application::media::MediaStore::new(PathBuf::from("."), 1).with_derivatives(&presets)?;
    application::s3::S3Config::from_env()?;
    if let Ok(value) = env::var("MEDIA_SCAN") {
        media = media.with_scanner(application::media::Scanner::parse(&value)?);
    }
    if let Ok(value) = env::var("MEDIA_PUBLIC_URL") {
        media.with_public_base(&value)?;
    }
    switch_from_env("COOKIE_SECURE", true)?;
    switch_from_env("ENABLE_PUBLIC_HTML", true)?;
    storage::postgres::validate_pool_env()?;
    oidc::OidcConfig::from_env()?;
    Ok(())
}

/// `seder init [dir] [--force]`. An unknown flag is an error, not a directory name.
fn parse_init_args(args: &[String]) -> Result<(PathBuf, bool), String> {
    const USAGE: &str = "usage: seder init [dir] [--force]";
    let mut dir: Option<PathBuf> = None;
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "--force" | "-f" => force = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}'; {USAGE}"));
            }
            _ if dir.is_none() => dir = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument '{arg}'; {USAGE}")),
        }
    }
    Ok((dir.unwrap_or_else(|| PathBuf::from(".")), force))
}

/// `seder restore <backup.db> [--force]`. An unknown flag is an error, never a path.
fn parse_restore_args(args: &[String]) -> Result<(PathBuf, bool), String> {
    const USAGE: &str = "usage: seder restore <backup.db> [--force]";
    let mut source: Option<PathBuf> = None;
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "--force" | "-f" => force = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}'; {USAGE}"));
            }
            _ if source.is_none() => source = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument '{arg}'; {USAGE}")),
        }
    }
    source
        .map(|source| (source, force))
        .ok_or_else(|| USAGE.to_string())
}

/// `seder backup <output.db> [--force]`. An unknown flag is an error, never an output path.
fn parse_backup_args(args: &[String]) -> Result<(PathBuf, bool), String> {
    const USAGE: &str = "usage: seder backup <output.db> [--force]";
    let mut dest: Option<PathBuf> = None;
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "--force" | "-f" => force = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}'; {USAGE}"));
            }
            _ if dest.is_none() => dest = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument '{arg}'; {USAGE}")),
        }
    }
    dest.map(|dest| (dest, force))
        .ok_or_else(|| USAGE.to_string())
}

/// `seder migrate [--dir <d>] [--dry-run] [--backup <path>]`.
#[derive(Debug, PartialEq, Eq)]
struct MigrateArgs {
    dir: PathBuf,
    dry_run: bool,
    backup: Option<PathBuf>,
}

fn parse_migrate_args(args: &[String], default_dir: PathBuf) -> Result<MigrateArgs, String> {
    const USAGE: &str = "usage: seder migrate [--dir <d>] [--dry-run] [--backup <path>]";
    let mut dir = default_dir;
    let mut dry_run = false;
    let mut backup: Option<PathBuf> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--dry-run" => dry_run = true,
            "--dir" => {
                idx += 1;
                let path = args
                    .get(idx)
                    .filter(|value| !value.starts_with('-'))
                    .ok_or_else(|| format!("--dir needs a directory; {USAGE}"))?;
                dir = PathBuf::from(path);
            }
            "--backup" => {
                idx += 1;
                let path = args
                    .get(idx)
                    .filter(|value| !value.starts_with('-'))
                    .ok_or_else(|| format!("--backup needs an output file path; {USAGE}"))?;
                backup = Some(PathBuf::from(path));
            }
            other => return Err(format!("unknown migrate argument '{other}'; {USAGE}")),
        }
        idx += 1;
    }
    Ok(MigrateArgs {
        dir,
        dry_run,
        backup,
    })
}

fn parse_no_args(command: &str, args: &[String]) -> Result<(), Box<dyn Error + Send + Sync>> {
    if let Some(unexpected) = args.first() {
        return Err(format!(
            "unknown option or argument '{unexpected}' for `seder {command}` (usage: seder {command})"
        )
        .into());
    }
    Ok(())
}

fn parse_single_username_arg(
    command: &str,
    usage: &str,
    args: &[String],
) -> Result<String, Box<dyn Error + Send + Sync>> {
    match args {
        [username] if !username.is_empty() && !username.starts_with('-') => Ok(username.clone()),
        [flag] if flag.starts_with('-') => {
            Err(format!("unknown option '{flag}' for `seder {command}` (usage: {usage})").into())
        }
        [_, extra, ..] => Err(format!(
            "unexpected argument '{extra}' for `seder {command}` (usage: {usage})"
        )
        .into()),
        _ => Err(format!("usage: {usage}").into()),
    }
}

fn format_verify_error_json(error: &dyn std::fmt::Display) -> String {
    serde_json::json!({
        "ok": false,
        "error": error.to_string(),
    })
    .to_string()
}

/// `seder verify [--json]`. An unknown option or positional argument is an error.
/// Returns `true` for CLI invocations that must inspect storage without altering
/// schema tables, WAL mode, slug claims, or checkpoints (`seder verify`, `schema-plan`,
/// `migrate --dry-run`, `roles export`, `roles import --dry-run`, `content export`,
/// and `content import --dry-run`).
fn is_readonly_cli(args: &[String]) -> bool {
    let Some(cmd) = args.get(1).map(String::as_str) else {
        return false;
    };
    let rest = &args[2..];
    match cmd {
        "verify" | "schema-plan" => true,
        "migrate" => rest.iter().any(|arg| arg == "--dry-run"),
        "roles" | "content" => {
            rest.first().is_some_and(|sub| sub == "export")
                || (rest.first().is_some_and(|sub| sub == "import")
                    && rest.iter().any(|arg| arg == "--dry-run"))
        }
        _ => false,
    }
}

fn parse_verify_args(args: &[String]) -> Result<bool, String> {
    const USAGE: &str = "usage: seder verify [--json]";
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}'; {USAGE}"));
            }
            other => return Err(format!("unexpected argument '{other}'; {USAGE}")),
        }
    }
    Ok(json)
}

/// Renders a plain-text summary of a store verification report (ADR 0093).
fn format_verify_report(report: &application::VerificationReport) -> String {
    use std::fmt::Write as _;
    const LISTED_PER_CATEGORY: usize = 20;

    let mut out = String::new();
    let s = &report.summary;
    let _ = writeln!(
        out,
        "Verified {} record(s), {} published snapshot(s), {} translation(s), {} slug claim(s), and {} search row(s).",
        s.records_checked,
        s.published_checked,
        s.translations_checked,
        s.slug_claims_checked,
        s.search_entries_checked,
    );
    if report.is_ok() {
        out.push_str("Store verification passed with 0 issues.\n");
        return out;
    }
    let _ = writeln!(out, "Found {} issue(s):", s.issues_found);
    for category in application::VerificationCategory::ALL {
        let items = report.issues_in(category);
        if items.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{} ({}):", category.label(), items.len());
        for issue in items.iter().take(LISTED_PER_CATEGORY) {
            let mut location = issue.record_type.clone();
            if let Some(id) = &issue.record_id {
                if !location.is_empty() {
                    location.push(' ');
                }
                location.push_str(id);
            }
            if let Some(path) = &issue.path {
                if !path.is_empty() {
                    let _ = write!(location, " at '{path}'");
                }
            }
            if location.is_empty() {
                let _ = writeln!(out, "  - {}", issue.message);
            } else {
                let _ = writeln!(out, "  - {location}: {}", issue.message);
            }
        }
        if items.len() > LISTED_PER_CATEGORY {
            let _ = writeln!(out, "  … and {} more", items.len() - LISTED_PER_CATEGORY);
        }
    }
    out
}

#[tokio::main]
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--version" | "-V" | "version") => {
            println!("seder {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--help" | "-h" | "help") => {
            println!(
                "Seder CMS {}\n\n\
Usage:\n  seder                             Start the HTTP server\n  seder init [dir] [--force]        Scaffold a starter self-hosted project\n  seder migrate [--dir <d>] [--dry-run] [--backup <path>]  Run ordered YAML data migrations\n  seder schema-plan                 Dry-run schema changes against stored data\n  seder verify [--json]             Verify stored records, slugs, relations, media and search index\n  seder content export|import       Export or import canonical YAML/JSON content files\n  seder pull --url <url> --target zola|hugo --out <dir>  Incrementally sync published content to Zola or Hugo Markdown files\n  seder codegen ts|openapi|json-schema|config-schema|graphql  Generate types, OpenAPI 3.1, JSON Schema 2020-12, or GraphQL SDL\n  seder backup <out.db> [--force]   Create a consistent online SQLite backup (VACUUM INTO)\n  seder restore <backup.db> [--force] Restore a verified backup over DATABASE_URL (stop the server first)\n  seder roles export|import         Export or import custom roles and permissions (YAML/JSON)\n  seder reset-totp <username>      Turn off two-factor sign-in for an account.\n  seder reindex-search              Rebuild the search index without republishing\n  seder source preview|sync <name>  Try or run an external source\n  seder reset-admin <username>      Reset/promote an administrator (uses RECOVERY_PASSWORD)\n  seder --version                   Print version information",
                env!("CARGO_PKG_VERSION")
            );
            return Ok(());
        }
        Some("init") => {
            // Parse everything before touching the filesystem: a bad flag changes nothing.
            let (dir, force) = parse_init_args(&args[2..])?;
            init::scaffold(&dir, force)?;
            println!(
                "Initialised Seder starter project in '{}'.\nNext steps:\n  1. Copy .env.example to .env and set ADMIN_PASSWORD\n  2. Run `seder` and open http://127.0.0.1:3000/admin",
                dir.display()
            );
            return Ok(());
        }
        Some("codegen") => {
            codegen::run_cli(&args)?;
            return Ok(());
        }
        Some("pull") => {
            pull::run_cli(&args).await?;
            return Ok(());
        }
        Some("restore") => {
            // Parse everything before touching the database or the backup file.
            let (source, force) = parse_restore_args(&args[2..])?;
            let database_url =
                env::var("DATABASE_URL").unwrap_or_else(|_| "./data/seder.db".to_string());
            let bytes = storage::sqlite::restore_database(&source, &database_url, force)?;
            println!(
                "Restored '{}' from '{}' ({bytes} bytes). Stop any running server before restoring.",
                database_url,
                source.display()
            );
            return Ok(());
        }
        Some("backup") => {
            // Parse everything before touching the database or the output path.
            let (dest, force) = parse_backup_args(&args[2..])?;
            let database_url =
                env::var("DATABASE_URL").unwrap_or_else(|_| "./data/seder.db".to_string());
            let bytes = storage::sqlite::backup_database(&database_url, &dest, force)?;
            println!(
                "Created consistent SQLite backup at '{}' ({bytes} bytes).",
                dest.display()
            );
            return Ok(());
        }
        _ => {}
    }

    // Only a bare `seder` starts the server; a mistyped command must not.
    if let Some(unknown) = args.get(1) {
        if !SUBCOMMANDS.contains(&unknown.as_str()) {
            return Err(
                format!("unknown command '{unknown}'; run `seder --help` for usage").into(),
            );
        }
    }
    let host = env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
    let port = env::var("PORT").unwrap_or_else(|_| "3000".to_string());
    // A bad configuration stops the server before the listener, the database, the import,
    // the bootstrap or the scheduler. Maintenance subcommands are not checked here.
    if args.len() <= 1 {
        validate_server_env()?;
    }
    // Bind and check the bootstrap credentials before anything touches the database.
    // A second instance on a busy port, or with bad credentials, then fails without
    // running the schema check, the bootstrap, workers or the scheduler.
    // Only the server binds here; maintenance subcommands (migrate, content, ...) run
    // alongside a live server and must not compete for its port.
    let early_listener = if args.len() <= 1 {
        Some(
            tokio::net::TcpListener::bind(format!("{host}:{port}"))
                .await
                .map_err(|error| format!("cannot listen on {host}:{port}: {error}"))?,
        )
    } else {
        None
    };
    let database_url = env::var("DATABASE_URL").unwrap_or_else(|_| "./data/seder.db".to_string());
    if args.get(1).map(String::as_str) == Some("verify") {
        // Offline / pre-cutover read-only integrity verifier (ADR 0093).
        // Exit codes: 0 = clean, 1 = integrity drift found, 2 = CLI/runtime error.
        let json = match parse_verify_args(&args[2..]) {
            Ok(json) => json,
            Err(error) => {
                if args[2..].iter().any(|arg| arg == "--json") {
                    println!("{}", format_verify_error_json(&error));
                } else {
                    eprintln!("{error}");
                }
                std::process::exit(2);
            }
        };
        let schema_path =
            env::var("SCHEMA_PATH").unwrap_or_else(|_| "./contenttypes.yaml".to_string());
        let run_verify = async {
            let registry =
                Arc::new(schema_files::load(std::path::Path::new(&schema_path), None)?.registry);
            let repository: Arc<dyn Repository> =
                Arc::from(storage::create_maintenance_repository(&database_url, true).await?);
            let service = ContentService::new(registry, repository);
            service
                .verify_store()
                .await
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })
        };
        match run_verify.await {
            Ok(report) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&report.to_json())?);
                } else {
                    print!("{}", format_verify_report(&report));
                }
                std::process::exit(i32::from(!report.is_ok()));
            }
            Err(error) => {
                if json {
                    println!("{}", format_verify_error_json(&error));
                } else {
                    eprintln!("Store verification failed: {error}");
                }
                std::process::exit(2);
            }
        }
    }
    let readonly_cli = is_readonly_cli(&args);
    if !readonly_cli {
        if let Some(parent) = std::path::Path::new(&database_url).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
    }

    let is_cli = args.len() > 1;
    let repository: Arc<dyn Repository> = if is_cli {
        Arc::from(storage::create_maintenance_repository(&database_url, readonly_cli).await?)
    } else {
        Arc::from(storage::create_repository(&database_url).await?)
    };
    if args.get(1).map(String::as_str) == Some("roles")
        && args.get(2).is_some_and(|sub| sub == "export")
    {
        roles_cli::run_cli(repository.as_ref(), None, &args).await?;
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("reset-totp") {
        // Operator recovery for a lost authenticator (ADR 0087): removes TOTP and recovery codes.
        let username =
            parse_single_username_arg("reset-totp", "seder reset-totp <username>", &args[2..])?;
        let user = repository
            .get_user_by_username(&username)
            .await?
            .ok_or_else(|| format!("no account named '{username}'"))?;
        repository.delete_totp(&user.id).await?;
        println!("Two-factor sign-in is off for '{}'.", user.username);
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("reset-admin") {
        // Explicit operator recovery path (ADR 0066).
        let username = parse_single_username_arg(
            "reset-admin",
            "seder reset-admin <username> (set RECOVERY_PASSWORD in environment)",
            &args[2..],
        )?;
        let password = env::var("RECOVERY_PASSWORD")
            .ok()
            .filter(|value| !value.is_empty())
            .ok_or("RECOVERY_PASSWORD must be set to recover an administrator account")?;
        let user = auth::recover_admin(repository.as_ref(), &username, password).await?;
        println!(
            "Administrator '{}' ({}) is active and its password has been reset.",
            user.username, user.id
        );
        return Ok(());
    }
    let schema_path = env::var("SCHEMA_PATH").unwrap_or_else(|_| "./contenttypes.yaml".to_string());
    let schema_yaml = fs::read_to_string(&schema_path)?;
    let registry = Arc::new(schema_files::load(std::path::Path::new(&schema_path), None)?.registry);
    // Validate webhook and form signing secrets before serving traffic so an unset `${VAR}`
    // fails loudly at startup instead of turning into an unsigned delivery or runtime error.
    if args.len() <= 1 {
        application::webhooks::validate_secrets(&registry)?;
        application::sources::validate_secrets(&registry)?;
    }
    if args.get(1).map(String::as_str) == Some("roles") {
        roles_cli::run_cli(repository.as_ref(), Some(&registry), &args).await?;
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("migrate") {
        let default_dir = PathBuf::from(
            env::var("MIGRATIONS_DIR").unwrap_or_else(|_| "./migrations".to_string()),
        );
        let opts = parse_migrate_args(&args[2..], default_dir)?;
        if !opts.dir.is_dir() {
            return Err(format!(
                "migrations directory '{}' does not exist",
                opts.dir.display()
            )
            .into());
        }
        let migrations = migrate::load_migrations(&opts.dir)?;
        if opts.backup.is_some()
            && (database_url.starts_with("postgres://")
                || database_url.starts_with("postgresql://"))
        {
            return Err(
                "--backup is supported for SQLite only; back up PostgreSQL with pg_dump or your database snapshot tool before running `seder migrate`"
                    .into(),
            );
        }
        let acknowledge = env::var("ACCEPT_SCHEMA_CHANGE").as_deref() == Ok("1");
        let backup = opts
            .backup
            .as_deref()
            .map(|path| (database_url.as_str(), path));
        let summary = migrate::run_migrations_with_heartbeat(
            Arc::clone(&repository),
            &migrations,
            &registry,
            &schema_yaml,
            opts.dry_run,
            acknowledge,
            backup,
        )
        .await?;
        if summary.dry_run {
            print!("{}", migrate::format_dry_run_plan(&summary));
        }
        let mode = if summary.dry_run {
            "Dry run"
        } else {
            "Applied"
        };
        println!(
            "{mode}: {} migration(s) ({} skipped), {} record(s) and {} translation(s) updated.",
            summary.applied_ids.len(),
            summary.skipped_ids.len(),
            summary.records_updated,
            summary.translations_updated,
        );
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("schema-plan") {
        parse_no_args("schema-plan", &args[2..])?;
        // Dry run: report what starting with this schema would do (ADR 0055).
        let evaluation =
            schema_change::evaluate(repository.as_ref(), &registry, &schema_yaml).await?;
        let (summary, code) = match &evaluation.decision {
            schema_change::Decision::Unchanged => ("The stored schema matches.".to_string(), 0),
            schema_change::Decision::Record => (
                "The schema will be recorded on the next start.".to_string(),
                0,
            ),
            schema_change::Decision::Accept(plan) => (
                format!(
                    "{}Starting will accept this change.",
                    schema_change::report(plan)
                ),
                0,
            ),
            schema_change::Decision::NeedsAcknowledgement(plan) => (
                format!(
                    "{}Starting needs ACCEPT_SCHEMA_CHANGE=1; the values stay in storage.",
                    schema_change::report(plan)
                ),
                2,
            ),
            schema_change::Decision::Refuse(plan) => (
                format!(
                    "{}Starting will refuse this change.",
                    schema_change::report(plan)
                ),
                1,
            ),
        };
        println!("{summary}");
        std::process::exit(code);
    }
    if readonly_cli && args.get(1).map(String::as_str) == Some("content") {
        // Read-only content commands (`export` and `import --dry-run`) run before
        // `schema_change::check` and `MediaStore` creation so they never write to storage.
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&repository));
        content_sync::run_cli(&service, &registry, &args).await?;
        return Ok(());
    }
    match schema_change::check(
        repository.as_ref(),
        &registry,
        &schema_yaml,
        env::var("ACCEPT_SCHEMA_CHANGE").as_deref() == Ok("1"),
    )
    .await
    {
        Ok(Some(report)) => eprint!("{report}"),
        Ok(None) => {}
        Err(error) => {
            // The report spans lines; print it as text, not as a debug string.
            eprintln!("{error}");
            std::process::exit(1);
        }
    }

    // Uploads are stored under MEDIA_PATH; MEDIA_MAX_BYTES caps one file (ADR 0049).
    let media_max_bytes = match env::var("MEDIA_MAX_BYTES") {
        Ok(value) => parse_media_max_bytes(&value)?,
        Err(_) => 20 * 1024 * 1024,
    };
    let media_path = env::var("MEDIA_PATH").unwrap_or_else(|_| "./data/media".to_string());
    // Trash retention window in days (ADR 0083); unset disables automatic purging.
    let trash_retention_days = match env::var("TRASH_RETENTION_DAYS") {
        Ok(value) => Some(parse_trash_retention_days(&value)?),
        Err(_) => None,
    };
    // Image derivatives through embedded Murklet; MEDIA_PRESETS names a
    // TOML file of [presets.<name>] tables that replaces the defaults (ADR 0052).
    let presets = match env::var("MEDIA_PRESETS") {
        Ok(path) => std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read MEDIA_PRESETS file {path}: {error}"))?,
        Err(_) => application::media::DEFAULT_PRESETS.to_string(),
    };
    let mut media_store = application::media::MediaStore::new(media_path, media_max_bytes)
        .with_derivatives(&presets)?;
    if let Ok(value) = env::var("MEDIA_CROP_CACHE_MAX_BYTES") {
        let limit = value
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|limit| *limit > 0)
            .ok_or_else(|| {
                format!(
                    "MEDIA_CROP_CACHE_MAX_BYTES must be a positive integer byte limit, got {value:?}"
                )
            })?;
        media_store = media_store.with_crop_cache_max_bytes(limit);
    }
    if let Some(s3) = application::s3::S3Config::from_env()? {
        media_store = media_store.with_s3(s3);
    }
    // MEDIA_SCAN=clamd://host:port scans every upload first (ADR 0086).
    if let Ok(value) = env::var("MEDIA_SCAN") {
        media_store = media_store.with_scanner(application::media::Scanner::parse(&value)?);
    }
    // MEDIA_PUBLIC_URL serves published documents from another origin (ADR 0086).
    if let Ok(value) = env::var("MEDIA_PUBLIC_URL") {
        media_store = media_store.with_public_base(&value)?;
    }
    let _media_sweep = media_store.spawn_eviction_sweep();
    let service = Arc::new(
        ContentService::new(Arc::clone(&registry), Arc::clone(&repository))
            .with_media_store(media_store),
    );
    if args.get(1).map(String::as_str) == Some("reindex-search") {
        parse_no_args("reindex-search", &args[2..])?;
        // Rebuilds the search index from stored data. Nothing is republished, and no
        // webhook fires. Use it after a failed index write, reported at startup or in logs.
        let count = service.reindex_search().await?;
        println!("Reindexed {count} search rows.");
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("source") {
        source_cli::run_cli(&service, &registry, &args[2..]).await?;
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("content") {
        content_sync::run_cli(&service, &registry, &args).await?;
        return Ok(());
    }
    let telemetry_config = telemetry::TelemetryConfig::from_env()?;
    let metrics_config = metrics::MetricsConfig::from_env()?;
    let metrics_registry = metrics::global_metrics();
    let telemetry_guard = telemetry::init_server_telemetry(&telemetry_config, &metrics_registry)?;
    service.spawn_webhook_worker();
    if let Ok(content_dir) = env::var("CONTENT_DIR") {
        let trimmed = content_dir.trim();
        if !trimmed.is_empty() {
            let summary =
                content_sync::import_dir(&service, &registry, std::path::Path::new(trimmed), false)
                    .await?;
            tracing::info!(
                records_imported = summary.records_imported,
                records_published = summary.records_published,
                translations_imported = summary.translations_imported,
                content_dir = trimmed,
                "Loaded initial content directory"
            );
        }
    }
    let indexer = Arc::clone(&service);
    // A form's inbox_roles names roles that live in the database, so a typo cannot be caught
    // when the schema loads. Warn at startup; the form then stays admin-only.
    match repository.list_roles().await {
        Ok(roles) => {
            let known: Vec<&str> = roles
                .iter()
                .map(|role| role.slug.as_str())
                .chain(["admin", "editor", "viewer"])
                .collect();
            for (key, form) in &registry.forms {
                for slug in form.inbox_roles.iter().flatten() {
                    if !known.contains(&slug.as_str()) {
                        tracing::warn!(
                            form = %key,
                            role = %slug,
                            "Form lists unknown inbox role; only administrators can read its inbox"
                        );
                    }
                }
            }
        }
        Err(error) => tracing::warn!(error = %error, "Inbox role check failed"),
    }
    // Records written before slug claims existed get them here (ADR 0089). A clash
    // leaves the later record unclaimed; the message names it so an editor can fix it.
    match service.backfill_slug_claims().await {
        Ok(problems) => {
            for problem in problems {
                tracing::warn!(detail = %problem, "Slug claim not recorded during backfill");
            }
        }
        Err(error) => tracing::warn!(error = %error, "Slug claim backfill failed"),
    }
    // Revisions written before the relation reference index get their references here, once
    // (the metadata gate skips later starts). An incomplete index would hide records from the
    // reference filter, so a failure stops startup instead of serving a partial answer.
    service
        .backfill_revision_references()
        .await
        .map_err(|error| format!("relation reference index backfill failed: {error}"))?;
    let graphql_schema = build_schema(Arc::clone(&registry), Arc::clone(&service));

    let admin_credentials = match (env::var("ADMIN_USERNAME"), env::var("ADMIN_PASSWORD")) {
        (Ok(username), Ok(password)) => {
            if username.trim().is_empty() || password.is_empty() {
                return Err("ADMIN_USERNAME and ADMIN_PASSWORD must not be empty".into());
            }
            let password_hash = auth::hash_password(password).await?;
            let _ = auth::bootstrap_initial_admin(repository.as_ref(), &username, &password_hash)
                .await?;
            Some(AdminCredentials {
                username,
                password_hash,
            })
        }
        (Err(_), Err(_)) => None,
        _ => {
            return Err(
                "ADMIN_USERNAME and ADMIN_PASSWORD must either both be set or both be absent"
                    .into(),
            )
        }
    };

    let git_mirror = content_sync::GitMirrorConfig::from_env().map(|cfg| {
        content_sync::GitMirror::spawn(cfg, Arc::clone(&service), Arc::clone(&registry))
    });
    if let Some(mirror) = &git_mirror {
        service.set_change_notifier(mirror.notifier());
    }
    service.apply_due_schedules(publication_clock()?).await?;
    // OIDC sign-in is opt-in: set only when the OIDC_* variables are present (ADR 0084).
    let oidc_config = oidc::OidcConfig::from_env()?;
    let mut app_state = AppState::new(
        service,
        registry,
        graphql_schema,
        env::var("GRAPHQL_ADMIN_TOKEN")
            .ok()
            .filter(|token| !token.is_empty()),
        admin_credentials,
        PathBuf::from(
            env::var("TEMPLATE_PATH")
                .unwrap_or_else(|_| "./themes/default/templates/record.html".to_string()),
        ),
        switch_from_env("COOKIE_SECURE", true)?,
    )
    .with_public_html(switch_from_env("ENABLE_PUBLIC_HTML", true)?);
    if let Some(mirror) = git_mirror {
        app_state = app_state.with_git_mirror(mirror);
    }

    if let Some(config) = oidc_config {
        app_state = app_state.with_oidc(oidc::OidcService::new(config));
    }
    // TOTP_ENCRYPTION_KEY seals authenticator secrets (ADR 0087).
    if let Ok(value) = env::var("TOTP_ENCRYPTION_KEY") {
        app_state = app_state.with_totp_key(totp::parse_key(&value)?);
    }
    // PUBLIC_BASE_URL enables reset links in e-mail (ADR 0087).
    if let Ok(value) = env::var("PUBLIC_BASE_URL") {
        app_state =
            app_state.with_public_base_url(admin::password_reset::parse_public_base(&value)?);
    }

    let editor = if env::var("ENABLE_SCHEMA_EDITOR").as_deref() == Ok("1") {
        Some(admin::settings::Editor::new(
            fs::canonicalize(schema_path)?,
            repository,
        ))
    } else {
        None
    };
    let runtime = Arc::new(admin::settings::Runtime::new(app_state.clone(), editor));
    let scheduler = Arc::clone(&runtime);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let result = async { scheduler.run_schedule(publication_clock()?).await }.await;
            if let Err(error) = result {
                tracing::error!(error = %error, "Publication scheduler tick failed");
            }
        }
    });

    // Its own task: reading a slow source must not delay scheduled publications.
    let sources = Arc::clone(&runtime);
    tokio::spawn(async move {
        loop {
            sources.run_sources().await;
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });

    // TRASH_RETENTION_DAYS purges trashed records once they have been in the
    // Trash that long (ADR 0083). Unset keeps trashed records until purged by hand.
    if let Some(retention_days) = trash_retention_days {
        let service = Arc::clone(&app_state.service);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                let result = match publication_clock() {
                    Ok(now) => service
                        .purge_expired_trash(now, retention_days)
                        .await
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                match result {
                    Ok(0) => {}
                    Ok(purged) => tracing::info!(purged, "Trash retention purged expired records"),
                    Err(error) => tracing::error!(error = %error, "Trash retention sweep failed"),
                }
            }
        });
    }

    // IDEMPOTENCY_RETENTION_SECS bounds growth of completed `idempotency_keys` rows
    // (default 86,400 = 24 hours; 0 disables automatic purging).
    let idempotency_retention_secs: u64 = env::var("IDEMPOTENCY_RETENTION_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(86_400);
    // REVOKED_TOKEN_RETENTION_DAYS purges revoked API tokens older than N days
    // (default 30; 0 disables). Active tokens are never purged (`seder-l58.18`).
    let revoked_token_retention_days: u64 = env::var("REVOKED_TOKEN_RETENTION_DAYS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(30);
    // AUDIT_RETENTION_DAYS optionally purges audit events older than N days
    // (default 0 = retain indefinitely, `seder-l58.18`).
    let audit_retention_days: u64 = env::var("AUDIT_RETENTION_DAYS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    {
        let service = Arc::clone(&app_state.service);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                if let Ok(now) = publication_clock() {
                    if let Err(error) = service.purge_expired_sessions(now).await {
                        tracing::error!(error = %error, "Session retention sweep failed");
                    }
                    if idempotency_retention_secs > 0 {
                        let cutoff = now.saturating_sub(idempotency_retention_secs.cast_signed());
                        if let Err(error) = service.purge_expired_idempotency_keys(cutoff).await {
                            tracing::error!(error = %error, "Idempotency key retention sweep failed");
                        }
                    }
                    if revoked_token_retention_days > 0 {
                        let cutoff =
                            now.saturating_sub(revoked_token_retention_days.cast_signed() * 86_400);
                        if let Err(error) = service.purge_revoked_api_tokens(cutoff).await {
                            tracing::error!(error = %error, "API token retention sweep failed");
                        }
                    }
                    if audit_retention_days > 0 {
                        let cutoff =
                            now.saturating_sub(audit_retention_days.cast_signed() * 86_400);
                        if let Err(error) = service.purge_audit_events(cutoff).await {
                            tracing::error!(error = %error, "Audit retention sweep failed");
                        }
                    }
                }
            }
        });
    }

    let listener = match early_listener {
        Some(listener) => listener,
        None => tokio::net::TcpListener::bind(format!("{host}:{port}")).await?,
    };
    let metrics_state = metrics::MetricsEndpointState {
        registry: Arc::clone(&metrics_registry),
        bearer_token: metrics_config.bearer_token.clone(),
    };
    let metrics_listener = match metrics_config.bind {
        Some(addr) => Some(tokio::net::TcpListener::bind(addr).await?),
        None => None,
    };

    tracing::info!(
        host = %host,
        port = port,
        version = env!("CARGO_PKG_VERSION"),
        otlp_traces = telemetry_config.otlp_traces_enabled,
        otlp_metrics = telemetry_config.otlp_metrics_enabled,
        metrics_enabled = metrics_config.enabled,
        metrics_bind = ?metrics_config.bind,
        "Seder server listening"
    );
    println!("Seder listening on http://{host}:{port}");
    let catalogue_enabled = env::var("ENABLE_COMPONENT_CATALOGUE").as_deref() == Ok("1");
    // Forwarded client headers are trusted only from these peers (seder-dcf).
    if let Ok(value) = env::var("TRUSTED_PROXIES") {
        client_ip::set_trusted(client_ip::parse_trusted(&value)?);
    }
    let mut app = admin::router(app_state, runtime, catalogue_enabled);
    if metrics_config.enabled {
        let metrics_route = axum::Router::new()
            .route("/metrics", axum::routing::get(metrics::metrics_handler))
            .with_state(metrics_state.clone());
        app = app.merge(metrics_route);
    }
    let metrics_handle = metrics_listener.map(|listener| {
        let router = metrics::standalone_metrics_router(metrics_state);
        tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, router).await {
                tracing::error!(error = %error, "Dedicated metrics listener stopped with error");
            }
        })
    });

    // The rebuild repairs the derived index. It runs while the server answers requests, so
    // start-up does not grow with the number of records (ADR 0101).
    tokio::spawn(async move {
        match indexer.reindex_search().await {
            Ok(rows) => tracing::info!(rows, "Search index rebuilt"),
            Err(error) => tracing::warn!(error = %error, "Search reindex at startup failed"),
        }
    });

    let serve_result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await;
    if let Some(handle) = metrics_handle {
        handle.abort();
    }
    telemetry_guard.shutdown().await;
    serve_result?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
    tracing::info!("Shutdown signal received; draining connections and flushing telemetry");
}

fn build_schema(registry: Arc<Registry>, service: Arc<ContentService>) -> AppSchema {
    graphql::limited_schema_builder()
        .data(registry)
        .data(service)
        .finish()
}

fn graphql_timeout() -> std::time::Duration {
    let secs = env::var("GRAPHQL_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(15);
    std::time::Duration::from_secs(secs)
}

async fn execute_graphql_with_timeout(
    schema: &AppSchema,
    request: async_graphql::Request,
) -> async_graphql::Response {
    if let Ok(response) = tokio::time::timeout(graphql_timeout(), schema.execute(request)).await {
        response
    } else {
        let mut err =
            async_graphql::ServerError::new("GraphQL query exceeded the server time budget.", None);
        let mut ext = async_graphql::ErrorExtensionValues::default();
        ext.set("code", "REQUEST_TIMEOUT");
        err.extensions = Some(ext);
        async_graphql::Response::from_errors(vec![err])
    }
}

async fn graphql_handler(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    request: async_graphql_axum::GraphQLRequest,
) -> async_graphql_axum::GraphQLResponse {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty());
    let mut inner = request.into_inner();
    if let Some(token) = bearer {
        if let Ok(Some(user)) =
            auth::authenticate_bearer_token(state.service.identity(), token).await
        {
            let can_create = user.role.can(application::Action::Create);
            inner = inner
                .data(AuthenticatedRole::for_user(user.id, user.role).with_username(user.username))
                .data(MutationAccess(can_create));
            return execute_graphql_with_timeout(&state.graphql_schema, inner)
                .await
                .into();
        }
    }
    let authorized = state
        .graphql_admin_token
        .as_deref()
        .zip(bearer)
        .is_some_and(|(expected, supplied)| constant_time_equal(supplied, expected));
    let inner = inner.data(MutationAccess(authorized));
    execute_graphql_with_timeout(&state.graphql_schema, inner)
        .await
        .into()
}

async fn graphql_playground() -> Html<String> {
    Html(async_graphql::http::playground_source(
        async_graphql::http::GraphQLPlaygroundConfig::new("/graphql"),
    ))
}

fn constant_time_equal(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.as_bytes()
        .iter()
        .zip(right.as_bytes())
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

/// Reads an on/off setting. Unset uses `default`. A value that is not a recognised switch
/// is an error at startup: a misspelt "off" must not quietly turn the setting on.
fn switch_from_env(name: &str, default: bool) -> Result<bool, Box<dyn Error + Send + Sync>> {
    match env::var(name) {
        Err(_) => Ok(default),
        Ok(value) => parse_switch(name, &value),
    }
}

fn parse_switch(name: &str, value: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => {
            Err(format!("{name} must be on/off (1/0, true/false, yes/no): got '{other}'").into())
        }
    }
}

#[cfg(test)]
mod switch_tests {
    use super::parse_switch;

    #[test]
    fn off_values_disable_and_unknown_values_are_refused() {
        for off in ["0", "false", "no", "off", " OFF "] {
            assert!(!parse_switch("X", off).unwrap(), "{off} must disable");
        }
        for on in ["1", "true", "yes", "on"] {
            assert!(parse_switch("X", on).unwrap(), "{on} must enable");
        }
        assert!(parse_switch("ENABLE_PUBLIC_HTML", "of").is_err());
    }
}

#[cfg(test)]
mod subcommand_tests {
    use super::SUBCOMMANDS;

    /// Every command word `main` handles is in SUBCOMMANDS, so none is refused as unknown.
    #[test]
    fn every_handled_subcommand_is_accepted() {
        // Only the production code: the test modules hold literals that are not commands.
        let whole = include_str!("main.rs");
        let source = whole.split("#[cfg(test)]").next().unwrap_or(whole);
        let handled: std::collections::BTreeSet<&str> = source
            .split("Some(\"")
            .skip(1)
            .chain(source.split("== Some(\"").skip(1))
            .filter_map(|chunk| chunk.split('"').next())
            // Flags such as --help and --version are handled before the list applies.
            .filter(|word| {
                !word.starts_with('-') && word.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            })
            .collect();
        let missing: Vec<&&str> = handled
            .iter()
            .filter(|word| !SUBCOMMANDS.contains(word))
            .collect();
        assert!(missing.is_empty(), "handled but not accepted: {missing:?}");
    }
}

#[cfg(test)]
mod cli_arg_tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn init_accepts_a_directory_and_force_and_refuses_anything_else() {
        assert_eq!(
            parse_init_args(&args(&[])).unwrap(),
            (PathBuf::from("."), false)
        );
        assert_eq!(
            parse_init_args(&args(&["site", "--force"])).unwrap(),
            (PathBuf::from("site"), true)
        );
        // A mistyped flag must not become the directory name.
        let typo = parse_init_args(&args(&["--forc"])).unwrap_err();
        assert!(typo.contains("unknown option '--forc'"), "{typo}");
        assert!(parse_init_args(&args(&["a", "b"])).is_err());
    }

    #[test]
    fn backup_needs_one_output_and_refuses_unknown_flags() {
        assert_eq!(
            parse_backup_args(&args(&["out.db", "--force"])).unwrap(),
            (PathBuf::from("out.db"), true)
        );
        // `--forc` must not be written as a file named `--forc`.
        let typo = parse_backup_args(&args(&["--forc"])).unwrap_err();
        assert!(typo.contains("unknown option '--forc'"), "{typo}");
        assert!(parse_backup_args(&args(&[])).is_err());
        assert!(parse_backup_args(&args(&["a.db", "b.db"])).is_err());
    }

    #[test]
    fn restore_needs_one_backup_and_refuses_unknown_flags() {
        assert_eq!(
            parse_restore_args(&args(&["backup.db", "--force"])).unwrap(),
            (PathBuf::from("backup.db"), true)
        );
        // A typo of --force must never be read as a path.
        let typo = parse_restore_args(&args(&["--forc"])).unwrap_err();
        assert!(typo.contains("unknown option '--forc'"), "{typo}");
        assert!(parse_restore_args(&args(&[])).is_err());
        assert!(parse_restore_args(&args(&["a.db", "b.db"])).is_err());
    }

    #[test]
    fn verify_accepts_optional_json_and_refuses_unknown_args() {
        assert!(!parse_verify_args(&args(&[])).unwrap());
        assert!(parse_verify_args(&args(&["--json"])).unwrap());
        let typo = parse_verify_args(&args(&["--jsn"])).unwrap_err();
        assert!(typo.contains("unknown option '--jsn'"), "{typo}");
        assert!(parse_verify_args(&args(&["extra"])).is_err());
        assert!(parse_no_args("schema-plan", &args(&[])).is_ok());
        assert!(parse_no_args("schema-plan", &args(&["--bogus"])).is_err());
        assert!(parse_no_args("reindex-search", &args(&["--bogus"])).is_err());
        assert_eq!(
            parse_single_username_arg("reset-totp", "seder reset-totp <username>", &args(&["ada"]))
                .unwrap(),
            "ada"
        );
        assert!(parse_single_username_arg(
            "reset-totp",
            "seder reset-totp <username>",
            &args(&["ada", "--bogus"])
        )
        .is_err());
        assert!(parse_single_username_arg(
            "reset-admin",
            "seder reset-admin <username>",
            &args(&["--bogus"])
        )
        .is_err());
        let err_json: serde_json::Value =
            serde_json::from_str(&format_verify_error_json(&"db unreachable")).unwrap();
        assert_eq!(err_json["ok"], false);
        assert_eq!(err_json["error"], "db unreachable");
    }

    #[test]
    fn migrate_parses_dir_dry_run_and_backup_and_refuses_unknown_args() {
        let parsed = parse_migrate_args(
            &args(&["--dir", "migs", "--dry-run", "--backup", "snap.db"]),
            PathBuf::from("./migrations"),
        )
        .unwrap();
        assert_eq!(
            parsed,
            MigrateArgs {
                dir: PathBuf::from("migs"),
                dry_run: true,
                backup: Some(PathBuf::from("snap.db")),
            }
        );
        assert!(parse_migrate_args(&args(&["--backup"]), PathBuf::from("./m")).is_err());
        assert!(
            parse_migrate_args(&args(&["--backup", "--dry-run"]), PathBuf::from("./m")).is_err()
        );
        assert!(parse_migrate_args(&args(&["--unknown"]), PathBuf::from("./m")).is_err());
    }

    #[test]
    fn verify_report_formatter_prints_clean_and_grouped_failure_output() {
        let clean = application::VerificationReport {
            summary: application::VerificationSummary {
                records_checked: 2,
                published_checked: 1,
                translations_checked: 1,
                slug_claims_checked: 3,
                search_entries_checked: 4,
                issues_found: 0,
            },
            issues: Vec::new(),
        };
        let text = format_verify_report(&clean);
        assert!(
            text.contains("Store verification passed with 0 issues."),
            "{text}"
        );

        let broken = application::VerificationReport {
            summary: application::VerificationSummary {
                issues_found: 1,
                ..clean.summary
            },
            issues: vec![application::VerificationIssue {
                category: application::VerificationCategory::Slugs,
                record_type: "articles".into(),
                record_id: Some("rec-1".into()),
                path: Some("slug".into()),
                message: "missing record draft slug claim 'hello'".into(),
            }],
        };
        let text = format_verify_report(&broken);
        assert!(text.contains("Slug claims (1):"), "{text}");
        assert!(text.contains("articles rec-1 at 'slug'"), "{text}");
    }

    #[test]
    fn readonly_cli_detection_covers_verify_plan_exports_and_dry_runs() {
        assert!(is_readonly_cli(&args(&["seder", "verify"])));
        assert!(is_readonly_cli(&args(&["seder", "verify", "--json"])));
        assert!(is_readonly_cli(&args(&["seder", "schema-plan"])));
        assert!(is_readonly_cli(&args(&["seder", "migrate", "--dry-run"])));
        assert!(!is_readonly_cli(&args(&["seder", "migrate"])));
        assert!(is_readonly_cli(&args(&["seder", "roles", "export"])));
        assert!(is_readonly_cli(&args(&[
            "seder",
            "roles",
            "import",
            "roles.yaml",
            "--dry-run"
        ])));
        assert!(!is_readonly_cli(&args(&[
            "seder",
            "roles",
            "import",
            "roles.yaml"
        ])));
        assert!(is_readonly_cli(&args(&[
            "seder", "content", "export", "./out"
        ])));
        assert!(is_readonly_cli(&args(&[
            "seder",
            "content",
            "import",
            "./in",
            "--dry-run"
        ])));
        assert!(!is_readonly_cli(&args(&[
            "seder", "content", "import", "./in"
        ])));
        assert!(!is_readonly_cli(&args(&["seder"])));
        assert!(!is_readonly_cli(&args(&["seder", "reindex-search"])));
    }
}

#[cfg(test)]
mod startup_env_tests {
    use super::*;

    #[test]
    fn media_and_trash_settings_are_checked_before_startup() {
        assert_eq!(parse_media_max_bytes("1").unwrap(), 1);
        assert!(parse_media_max_bytes("0").is_err());
        assert!(parse_media_max_bytes("104857601").is_err());
        assert!(parse_media_max_bytes("20M").is_err());
        assert_eq!(parse_trash_retention_days("30").unwrap(), 30);
        assert!(parse_trash_retention_days("0").is_err());
        assert!(parse_trash_retention_days("soon").is_err());
    }

    #[test]
    fn bootstrap_admin_needs_both_values_and_non_empty_ones() {
        assert!(check_admin_pair(None, None).is_ok());
        assert!(check_admin_pair(Some("admin"), Some("secret")).is_ok());
        assert!(check_admin_pair(Some("admin"), Some("")).is_err());
        assert!(check_admin_pair(Some(" "), Some("secret")).is_err());
        assert!(check_admin_pair(Some("admin"), None).is_err());
        assert!(check_admin_pair(None, Some("secret")).is_err());
    }
}
