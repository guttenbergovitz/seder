use crate::{
    hierarchy, inspect_active_references, schedule, AccessScope, ApiToken, AppliedMigration,
    AuditEvent, AuthError, CreateRecord, DuePublication, FieldAccess, HierarchyParent,
    InvalidReference, PasswordReset, Publication, Record, RecordRevision, RecordTranslation,
    ReferenceInspector, RelationReference, Repository, ReviewState, ReviewStatus, RevisionConflict,
    Role, RoleDefinition, RolePermission, Schedule, ScheduleChange, Session, SingletonExists,
    TrashedRecord, UpdateRecord, User,
};
use crate::{
    ClaimScope, ClaimSource, IdempotencyClaim, IdempotencyComplete, MigrationRewrite,
    PublishedManifestRow, PublishedManifestSnapshot, SlugClaim, SlugConflict, TotpRecord,
    WebhookDelivery, IDEMPOTENCY_CREATED_ID_SENTINEL, IDEMPOTENCY_IN_PROGRESS_TTL_SECS,
};
use crate::{PublishedSelect, RevisionRow};
use async_trait::async_trait;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::sync::{Arc, Mutex};

pub struct SqliteRepository {
    conn: Arc<Mutex<Connection>>,
}

/// Creates a consistent online SQLite snapshot using `VACUUM INTO` (WAL-safe).
///
/// The snapshot is written to a sibling `.partial` file, checked with `integrity_check`,
/// fsynced and renamed over `destination`, so a failed run never replaces an existing backup.
pub fn backup_database(
    database_url: &str,
    destination: &std::path::Path,
    force: bool,
) -> Result<u64, Box<dyn Error + Send + Sync>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        return Err(
            "seder backup supports SQLite databases only; use pg_dump for PostgreSQL.".into(),
        );
    }
    let source_path = database_url
        .strip_prefix("sqlite://")
        .unwrap_or(database_url);
    if source_path == ":memory:" {
        return Err("cannot back up an in-memory SQLite database".into());
    }
    let source = std::path::Path::new(source_path);
    // Connection::open would create a missing file and "back up" an empty database.
    if !source.is_file() || std::fs::metadata(source)?.len() == 0 {
        return Err(format!("source database '{source_path}' does not exist or is empty").into());
    }
    let source_canonical = std::fs::canonicalize(source)?;
    let destination_parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(destination_parent)?;
    let destination_name = destination
        .file_name()
        .ok_or("backup destination must name a file")?;
    let destination_path = std::fs::canonicalize(destination_parent)?.join(destination_name);
    // The live database and its WAL/SHM/journal sidecars must never be a target.
    let live_files: Vec<std::path::PathBuf> = ["", "-wal", "-shm", "-journal"]
        .iter()
        .map(|suffix| {
            let mut name = source_canonical.as_os_str().to_owned();
            name.push(suffix);
            std::path::PathBuf::from(name)
        })
        .collect();
    if live_files.contains(&destination_path) {
        return Err("backup destination is the live database or one of its sidecar files".into());
    }
    if destination.exists() && !force {
        return Err(format!(
            "backup destination '{}' already exists (pass --force to overwrite)",
            destination.display()
        )
        .into());
    }
    // A unique temporary name in the destination directory: concurrent runs never share it,
    // and an existing file is never removed as a side effect.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let mut partial_name = destination_name.to_owned();
    partial_name.push(format!(".{}-{nonce}.partial", std::process::id()));
    let partial = destination_parent.join(partial_name);
    let result = write_verified_snapshot(source, &partial)
        .and_then(|()| std::fs::rename(&partial, destination).map_err(Into::into))
        // The rename is durable only once the directory entry is synced.
        .and_then(|()| sync_directory(destination_parent).map_err(Into::into))
        .and_then(|()| Ok(std::fs::metadata(destination)?.len()));
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// Restores a backup over the SQLite database at `database_url`. The backup is checked first: a
/// damaged or non-SQLite file is refused and nothing is written. An existing database is replaced
/// only with `force`. Stop the server first, so no connection writes during the swap.
pub fn restore_database(
    backup: &std::path::Path,
    database_url: &str,
    force: bool,
) -> Result<u64, Box<dyn Error + Send + Sync>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        return Err("seder restore supports SQLite databases only.".into());
    }
    let target_text = database_url
        .strip_prefix("sqlite://")
        .unwrap_or(database_url);
    if target_text == ":memory:" {
        return Err("cannot restore into an in-memory SQLite database".into());
    }
    if !backup.is_file() || std::fs::metadata(backup)?.len() == 0 {
        return Err(format!("backup '{}' does not exist or is empty", backup.display()).into());
    }
    let verify = Connection::open_with_flags(backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let verdict: String = verify
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| format!("backup is not a readable SQLite database: {error}"))?;
    if verdict != "ok" {
        return Err(format!("backup failed integrity check, nothing restored: {verdict}").into());
    }
    drop(verify);

    let target = std::path::Path::new(target_text);
    if target.exists() {
        if !force {
            return Err(format!(
                "database '{}' already exists (pass --force to replace it)",
                target.display()
            )
            .into());
        }
        if std::fs::canonicalize(target)? == std::fs::canonicalize(backup)? {
            return Err("the backup is the live database".into());
        }
    }
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = target
        .file_name()
        .ok_or("restore target must name a file")?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let mut partial_name = name.to_owned();
    partial_name.push(format!(".{}-{nonce}.restore-partial", std::process::id()));
    let partial = parent.join(partial_name);

    let copy = || -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&partial)?;
        std::io::copy(&mut std::fs::File::open(backup)?, &mut output)?;
        output.sync_all()?;
        // A stale WAL or shared-memory file belongs to the old database: applied to the restored
        // file it would corrupt it. Removed before the swap; a crash here loses only the old
        // database's un-checkpointed writes, which the restore replaces anyway.
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = target.as_os_str().to_owned();
            sidecar.push(suffix);
            match std::fs::remove_file(std::path::PathBuf::from(sidecar)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        std::fs::rename(&partial, target)?;
        sync_directory(parent)?;
        Ok(())
    };
    match copy() {
        Ok(()) => Ok(std::fs::metadata(target)?.len()),
        Err(error) => {
            let _ = std::fs::remove_file(&partial);
            Err(error)
        }
    }
}

/// Makes a rename or create in `dir` durable.
fn sync_directory(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

fn write_verified_snapshot(
    source: &std::path::Path,
    partial: &std::path::Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    // The file is created owner-only before SQLite writes into it: a backup holds
    // credentials and sessions, so it is never readable by others, even briefly.
    // VACUUM INTO accepts an existing empty file.
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(partial)?;
    }
    {
        let conn = Connection::open(source)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let partial_str = partial
            .to_str()
            .ok_or("backup destination path must be valid UTF-8")?;
        conn.execute("VACUUM INTO ?1", params![partial_str])?;
    }
    let check = Connection::open(partial)?;
    let verdict: String = check.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if verdict != "ok" {
        return Err(format!("backup failed integrity check: {verdict}").into());
    }
    drop(check);
    std::fs::File::open(partial)?.sync_all()?;
    Ok(())
}

fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
    let data_json: String = row.get(2)?;
    let data = serde_json::from_str(&data_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(Record {
        id: row.get(0)?,
        record_type: row.get(1)?,
        data,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        locale: row.get(5)?,
        base_id: row.get(6)?,
        revision: row.get(7)?,
        created_by: row.get(8)?,
    })
}

const TRASH_SELECT: &str = "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by, deleted_at, deleted_by FROM records";

fn trashed_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrashedRecord> {
    Ok(TrashedRecord {
        record: record_from_row(row)?,
        deleted_at: row.get(9)?,
        deleted_by: row.get(10)?,
    })
}

fn ensure_record_column(
    connection: &Connection,
    column: &str,
    declaration: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut statement = connection.prepare("PRAGMA table_info(records)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == column) {
        connection.execute(&format!("ALTER TABLE records ADD COLUMN {declaration}"), [])?;
    }
    Ok(())
}

fn ensure_webhook_subject_column(
    connection: &Connection,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut statement = connection.prepare("PRAGMA table_info(webhook_deliveries)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == "subject") {
        connection.execute("ALTER TABLE webhook_deliveries ADD COLUMN subject TEXT", [])?;
    }
    if !columns.iter().any(|name| name == "signature_v2") {
        connection.execute(
            "ALTER TABLE webhook_deliveries ADD COLUMN signature_v2 TEXT",
            [],
        )?;
    }
    if !columns.iter().any(|name| name == "signed_at") {
        connection.execute(
            "ALTER TABLE webhook_deliveries ADD COLUMN signed_at INTEGER",
            [],
        )?;
    }
    connection.execute(
        "CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_subject ON webhook_deliveries(subject)",
        [],
    )?;
    Ok(())
}

fn ensure_role_permission_column(
    connection: &Connection,
    column: &str,
    declaration: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut statement = connection.prepare("PRAGMA table_info(role_permissions)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == column) {
        connection.execute(
            &format!("ALTER TABLE role_permissions ADD COLUMN {declaration}"),
            [],
        )?;
    }
    Ok(())
}

fn ensure_user_column(
    connection: &Connection,
    column: &str,
    declaration: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut statement = connection.prepare("PRAGMA table_info(users)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == column) {
        connection.execute(&format!("ALTER TABLE users ADD COLUMN {declaration}"), [])?;
    }
    Ok(())
}

/// Publishing a translation copies its draft claims to the published source. Storage
/// copies rather than asking the application, because the draft already passed the
/// clash check against every source.
fn copy_translation_claims(
    conn: &Connection,
    record_id: &str,
    locale: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    conn.execute(
        "DELETE FROM slug_claims
         WHERE record_id = ?1 AND scope = 'translation' AND locale = ?2 AND source = 'published'",
        params![record_id, locale],
    )?;
    conn.execute(
        "INSERT INTO slug_claims (record_type, scope, locale, field, value, source, record_id)
         SELECT record_type, scope, locale, field, value, 'published', record_id FROM slug_claims
         WHERE record_id = ?1 AND scope = 'translation' AND locale = ?2 AND source = 'draft'",
        params![record_id, locale],
    )?;
    Ok(())
}

/// Replaces one source's slug claims for a record. Runs inside the caller's write
/// transaction, so a clash rolls the whole write back.
/// Stores one webhook delivery inside the caller's transaction, so it commits or rolls
/// back with the change that caused it.
fn insert_webhook_delivery(
    transaction: &rusqlite::Transaction<'_>,
    delivery: &WebhookDelivery,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    transaction.execute(
        "INSERT INTO webhook_deliveries
            (webhook, url, event, body, signature, status, attempts, last_error,
             next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            delivery.webhook,
            delivery.url,
            delivery.event,
            delivery.body,
            delivery.signature,
            delivery.status,
            delivery.attempts,
            delivery.last_error,
            delivery.next_attempt_at,
            delivery.created_at,
            delivery.updated_at,
            delivery.subject,
            delivery.signature_v2,
            delivery.signed_at
        ],
    )?;
    Ok(())
}

/// Stores one audit event inside the caller's transaction so an audit insert failure
/// rolls back the mutation that produced it.
fn insert_audit_event(
    transaction: &rusqlite::Transaction<'_>,
    event: &AuditEvent,
    fallback_resource_id: Option<&str>,
    resolved_revision: Option<i64>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let resource_id = if event.resource_id.is_empty() {
        fallback_resource_id.unwrap_or("")
    } else {
        event.resource_id.as_str()
    };
    let details_json = crate::resolve_audit_details(&event.details, resolved_revision)?;
    transaction.execute(
        "INSERT INTO audit_events (id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            &event.id,
            &event.timestamp,
            &event.actor_id,
            &event.actor_username,
            &event.action,
            &event.resource_type,
            resource_id,
            &details_json,
        ],
    )?;
    Ok(())
}

fn write_slug_claims(
    conn: &Connection,
    record_id: &str,
    scope: &str,
    locale: Option<&str>,
    source: &str,
    claims: &[SlugClaim],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let record_type: String = conn.query_row(
        "SELECT type FROM records WHERE id = ?1",
        params![record_id],
        |row| row.get(0),
    )?;
    conn.execute(
        "DELETE FROM slug_claims
         WHERE record_id = ?1 AND scope = ?2 AND source = ?3 AND (?4 IS NULL OR locale = ?4)",
        params![record_id, scope, source, locale],
    )?;
    for claim in claims {
        conn.execute(
            "INSERT OR IGNORE INTO slug_claim_owners (record_type, scope, locale, field, value, record_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![&record_type, scope, &claim.locale, &claim.field, &claim.value, record_id],
        )?;
        let owner: String = conn.query_row(
            "SELECT record_id FROM slug_claim_owners
             WHERE record_type = ?1 AND scope = ?2 AND locale = ?3 AND field = ?4 AND value = ?5",
            params![
                &record_type,
                scope,
                &claim.locale,
                &claim.field,
                &claim.value
            ],
            |row| row.get(0),
        )?;
        if owner != record_id {
            return Err(Box::new(SlugConflict {
                field: claim.field.clone(),
                value: claim.value.clone(),
            }));
        }
        conn.execute(
            "INSERT OR IGNORE INTO slug_claims (record_type, scope, locale, field, value, source, record_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![&record_type, scope, &claim.locale, &claim.field, &claim.value, source, record_id],
        )?;
    }
    Ok(())
}

fn check_relation_targets(
    connection: &Connection,
    references: Vec<RelationReference>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut statement = connection
        .prepare("SELECT type, data FROM records WHERE id = ?1 AND deleted_at IS NULL")?;
    for reference in references {
        let target: Option<(String, String)> = statement
            .query_row([&reference.target_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((_, data)) = target.filter(|(kind, _)| kind == &reference.target_type) else {
            return Err(Box::new(InvalidReference(reference)));
        };
        if !reference.filter.is_empty() && !reference.matches_filter(&serde_json::from_str(&data)?)
        {
            return Err(Box::new(InvalidReference(reference)));
        }
    }
    Ok(())
}

fn parent_graph(
    connection: &Connection,
    vocabulary: &str,
    field: &str,
) -> Result<HashMap<String, Vec<String>>, Box<dyn Error + Send + Sync>> {
    let mut graph = HashMap::new();
    let mut statement = connection.prepare(&format!("{}?1", hierarchy::ACTIVE_EDGES))?;
    let mut rows = statement.query([vocabulary])?;
    while let Some(row) = rows.next()? {
        let snapshots: [Option<String>; 3] = [row.get(1)?, row.get(2)?, row.get(3)?];
        hierarchy::add_edges(
            &mut graph,
            row.get(0)?,
            snapshots.each_ref().map(Option::as_deref),
            field,
        )?;
    }
    Ok(graph)
}

fn check_inbound_references(
    connection: &Connection,
    id: &str,
    inspector: &ReferenceInspector,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let Some(target_type): Option<String> = connection
        .query_row("SELECT type FROM records WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    let mut statement = connection.prepare(
        "SELECT r.id, r.type, r.data, v.data
         FROM records r LEFT JOIN record_revisions v
           ON v.record_id = r.id AND v.revision = r.published_revision
         WHERE r.id <> ?1 AND r.deleted_at IS NULL ORDER BY r.id",
    )?;
    let mut rows = statement.query([id])?;
    while let Some(row) = rows.next()? {
        inspect_active_references(
            inspector,
            &target_type,
            &row.get::<_, String>(0)?,
            &row.get::<_, String>(1)?,
            &row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?.as_deref(),
        )?;
    }
    let mut t_stmt = connection.prepare(
        "SELECT t.record_id, r.type, t.data, t.published_data
         FROM record_translations t
         JOIN records r ON r.id = t.record_id
         WHERE t.record_id <> ?1 AND r.deleted_at IS NULL
         ORDER BY t.record_id, t.locale",
    )?;
    let mut t_rows = t_stmt.query([id])?;
    while let Some(row) = t_rows.next()? {
        inspect_active_references(
            inspector,
            &target_type,
            &row.get::<_, String>(0)?,
            &row.get::<_, String>(1)?,
            &row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?.as_deref(),
        )?;
    }
    Ok(())
}

impl SqliteRepository {
    pub async fn connect(path: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let path = path.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = Connection::open(&path)?;
            // SQLite checks foreign keys only when this is on, and it is per connection.
            // PostgreSQL enforces the same references, so the backends stay in step.
            conn.pragma_update(None, "foreign_keys", true)?;
            conn.busy_timeout(std::time::Duration::from_secs(5))?;
            // WAL lets readers run beside the single writer. A file that refuses it is an error,
            // not a silent fallback to the rollback journal. In-memory databases report "memory".
            if path != ":memory:" {
                // Switching the mode is not covered by the busy timeout, so a switch that finds
                // another starting process retries here.
                let mut attempts = 0;
                let mode: String = loop {
                    match conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0)) {
                        Ok(mode) => break mode,
                        Err(error)
                            if attempts < 200
                                && matches!(
                                    error.sqlite_error_code(),
                                    Some(rusqlite::ErrorCode::DatabaseBusy)
                                        | Some(rusqlite::ErrorCode::DatabaseLocked)
                                ) =>
                        {
                            attempts += 1;
                            std::thread::sleep(std::time::Duration::from_millis(25));
                        }
                        Err(error) => return Err(error.into()),
                    }
                };
                if mode != "wal" {
                    return Err(format!("SQLite refused WAL journal mode, got '{mode}'").into());
                }
            }

            // The whole bootstrap runs in one immediate transaction. Two processes starting on
            // the same file would otherwise both see a column missing and both add it.
            conn.execute_batch("BEGIN IMMEDIATE")?;
            conn.execute(
                r#"
                CREATE TABLE IF NOT EXISTS records (
                    id TEXT PRIMARY KEY,
                    type TEXT NOT NULL,
                    data TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    locale TEXT,
                    base_id TEXT
                )
                "#,
                [],
            )?;

            ensure_record_column(&conn, "locale", "locale TEXT")?;
            ensure_record_column(&conn, "base_id", "base_id TEXT")?;
            ensure_record_column(&conn, "created_by", "created_by TEXT")?;

            conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_records_type ON records(type)",
                [],
            )?;

            conn.execute(
                r#"
                CREATE TABLE IF NOT EXISTS schema_metadata (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                )
                "#,
                [],
            )?;

            ensure_record_column(&conn, "revision", "revision INTEGER NOT NULL DEFAULT 1")?;
            ensure_record_column(
                &conn,
                "published_revision",
                "published_revision INTEGER",
            )?;
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS record_revisions (
                    record_id TEXT NOT NULL,
                    revision INTEGER NOT NULL,
                    data TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    PRIMARY KEY (record_id, revision)
                );
                CREATE TABLE IF NOT EXISTS record_revision_references (
                    record_id TEXT NOT NULL,
                    revision INTEGER NOT NULL,
                    path TEXT NOT NULL,
                    target_type TEXT NOT NULL,
                    target_id TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS record_revision_references_target
                    ON record_revision_references (target_type, target_id, record_id, revision);
                CREATE INDEX IF NOT EXISTS record_revision_references_revision
                    ON record_revision_references (record_id, revision);
                CREATE TABLE IF NOT EXISTS record_reviews (
                    record_id TEXT PRIMARY KEY,
                    revision INTEGER NOT NULL,
                    status TEXT NOT NULL,
                    requested_by TEXT,
                    decided_by TEXT,
                    note TEXT,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS record_translations (
                    record_id TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    data TEXT NOT NULL,
                    revision INTEGER NOT NULL DEFAULT 1,
                    published_revision INTEGER,
                    published_data TEXT,
                    updated_at TEXT NOT NULL,
                    PRIMARY KEY (record_id, locale)
                );
                CREATE INDEX IF NOT EXISTS idx_record_translations_locale
                    ON record_translations(locale);
                CREATE TABLE IF NOT EXISTS slug_claims (
                    record_type TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    field TEXT NOT NULL,
                    value TEXT NOT NULL,
                    source TEXT NOT NULL,
                    record_id TEXT NOT NULL,
                    PRIMARY KEY (record_type, scope, locale, field, value, source, record_id)
                );
                CREATE INDEX IF NOT EXISTS idx_slug_claims_record ON slug_claims(record_id);
                CREATE TABLE IF NOT EXISTS slug_claim_owners (
                    record_type TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    field TEXT NOT NULL,
                    value TEXT NOT NULL,
                    record_id TEXT NOT NULL,
                    PRIMARY KEY (record_type, scope, locale, field, value)
                );
                CREATE INDEX IF NOT EXISTS idx_slug_claim_owners_record
                    ON slug_claim_owners(record_id);
                CREATE TRIGGER IF NOT EXISTS slug_claims_ad_owner
                AFTER DELETE ON slug_claims
                BEGIN
                    DELETE FROM slug_claim_owners
                    WHERE record_type = OLD.record_type
                      AND scope = OLD.scope
                      AND locale = OLD.locale
                      AND field = OLD.field
                      AND value = OLD.value
                      AND record_id = OLD.record_id
                      AND NOT EXISTS (
                          SELECT 1 FROM slug_claims c
                          WHERE c.record_type = OLD.record_type
                            AND c.scope = OLD.scope
                            AND c.locale = OLD.locale
                            AND c.field = OLD.field
                            AND c.value = OLD.value
                            AND c.record_id = OLD.record_id
                      );
                END;
                CREATE TABLE IF NOT EXISTS audit_events (
                    id TEXT PRIMARY KEY,
                    timestamp TEXT NOT NULL,
                    actor_id TEXT,
                    actor_username TEXT NOT NULL,
                    action TEXT NOT NULL,
                    resource_type TEXT NOT NULL,
                    resource_id TEXT NOT NULL,
                    details TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_audit_events_timestamp
                    ON audit_events(timestamp DESC, id DESC);
                CREATE TABLE IF NOT EXISTS idempotency_keys (
                    scope_key TEXT PRIMARY KEY,
                    request_hash TEXT NOT NULL,
                    status_code INTEGER NOT NULL,
                    response_body TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_idempotency_keys_created_at
                    ON idempotency_keys(created_at);
                CREATE TABLE IF NOT EXISTS schema_migrations (
                    id TEXT PRIMARY KEY,
                    checksum TEXT NOT NULL,
                    applied_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS form_submissions (
                    id TEXT PRIMARY KEY,
                    form_key TEXT NOT NULL,
                    data TEXT NOT NULL,
                    status TEXT NOT NULL DEFAULT 'unread',
                    submitted_at TEXT NOT NULL,
                    ip_hash TEXT
                );
                CREATE INDEX IF NOT EXISTS idx_form_submissions_form_status
                    ON form_submissions(form_key, status, submitted_at DESC);
                CREATE TABLE IF NOT EXISTS roles (
                    slug TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    description TEXT NOT NULL DEFAULT '',
                    is_system INTEGER NOT NULL DEFAULT 0,
                    is_admin INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS role_permissions (
                    role_slug TEXT NOT NULL REFERENCES roles(slug) ON DELETE CASCADE,
                    record_type TEXT NOT NULL,
                    create_scope TEXT NOT NULL DEFAULT 'none',
                    read_scope TEXT NOT NULL DEFAULT 'none',
                    update_scope TEXT NOT NULL DEFAULT 'none',
                    delete_scope TEXT NOT NULL DEFAULT 'none',
                    publish_scope TEXT NOT NULL DEFAULT 'none',
                    approve_scope TEXT NOT NULL DEFAULT 'none',
                    request_review_scope TEXT NOT NULL DEFAULT 'none',
                    field_rules TEXT NOT NULL DEFAULT '{}',
                    PRIMARY KEY (role_slug, record_type)
                );
                INSERT OR IGNORE INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at) VALUES
                    ('admin', 'Administrator', 'Full access to content, schema settings, roles, and user accounts.', 1, 1, '0', '0'),
                    ('editor', 'Editor', 'Creates, edits, and publishes content records.', 1, 0, '0', '0'),
                    ('viewer', 'Viewer', 'Read-only access to drafts and the editorial workspace.', 1, 0, '0', '0');",
            )?;
            // Once only. Run on every start, it would recreate a deleted revision row from the
            // current draft, and the draft would then be served as the published snapshot.
            let revisions_backfilled: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM schema_metadata WHERE key = 'revision_rows_v1')",
                    [],
                    |row| row.get(0),
                )?;
            if !revisions_backfilled {
                conn.execute(
                    "INSERT OR IGNORE INTO record_revisions (record_id, revision, data, created_at)
                     SELECT id, revision, data, updated_at FROM records",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO schema_metadata (key, value) VALUES ('revision_rows_v1', 'done')",
                    [],
                )?;
            }

            // A record that points at a published revision with no stored row is corrupt. Start
            // stops rather than serve some other revision in its place.
            let missing: i64 = conn.query_row(
                "SELECT COUNT(*) FROM records r
                 WHERE r.published_revision IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM record_revisions v
                                   WHERE v.record_id = r.id AND v.revision = r.published_revision)",
                [],
                |row| row.get(0),
            )?;
            if missing > 0 {
                return Err(format!(
                    "{missing} record(s) point at a published revision that is not stored; restore the database from a backup"
                )
                .into());
            }

            // Ensure `records_fts` includes the `locale` column (ADR 0019 + locale-aware search).
            // Since `records_fts` is a derived index rebuilt on startup, recreate if upgrading.
            {
                let mut stmt = conn.prepare("PRAGMA table_info(records_fts)")?;
                let cols: Vec<String> = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<Result<Vec<_>, _>>()?;
                if !cols.is_empty() && !cols.iter().any(|c| c == "locale") {
                    conn.execute("DROP TABLE IF EXISTS records_fts", [])?;
                }
                conn.execute(
                    "CREATE VIRTUAL TABLE IF NOT EXISTS records_fts USING fts5(
                        record_id UNINDEXED,
                        record_type UNINDEXED,
                        scope UNINDEXED,
                        locale UNINDEXED,
                        title,
                        body,
                        tokenize='unicode61 remove_diacritics 2'
                    )",
                    [],
                )?;
            }

            let migrated: Option<String> = match conn.query_row(
                    "SELECT value FROM schema_metadata WHERE key = 'publication_migration_v1'",
                    [],
                    |row| row.get(0),
                ) {
                    Ok(value) => Some(value),
                    Err(rusqlite::Error::QueryReturnedNoRows) => None,
                    Err(error) => return Err(Box::new(error) as Box<dyn Error + Send + Sync>),
                };
            if migrated.is_none() {
                conn.execute(
                    "UPDATE records SET published_revision = revision WHERE published_revision IS NULL",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO schema_metadata (key, value) VALUES ('publication_migration_v1', 'done')",
                    [],
                )?;
            }

            ensure_record_column(&conn, "first_published_at", "first_published_at TEXT")?;
            ensure_record_column(&conn, "last_published_at", "last_published_at TEXT")?;
            ensure_record_column(&conn, "deleted_at", "deleted_at TEXT")?;
            ensure_record_column(&conn, "deleted_by", "deleted_by TEXT")?;
            for (column, declaration) in schedule::COLUMNS {
                ensure_record_column(&conn, column, &format!("{column} {declaration}"))?;
            }
            conn.execute_batch(schedule::INDEXES)?;
            // Records published before these columns existed take the time their
            // published revision was saved; the exact publication time is unknown.
            conn.execute(
                "UPDATE records SET
                   first_published_at = (SELECT v.created_at FROM record_revisions v
                     WHERE v.record_id = records.id AND v.revision = records.published_revision),
                   last_published_at = (SELECT v.created_at FROM record_revisions v
                     WHERE v.record_id = records.id AND v.revision = records.published_revision)
                 WHERE published_revision IS NOT NULL AND first_published_at IS NULL",
                [],
            )?;

            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS users (
                    id TEXT PRIMARY KEY,
                    username TEXT NOT NULL UNIQUE,
                    password_hash TEXT NOT NULL,
                    role TEXT NOT NULL,
                    active INTEGER NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    email TEXT
                );
                CREATE TABLE IF NOT EXISTS sessions (
                    token_hash TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    csrf_token TEXT NOT NULL,
                    expires_at INTEGER NOT NULL,
                    created_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);
                CREATE TABLE IF NOT EXISTS password_resets (
                    token_hash TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    expires_at INTEGER NOT NULL,
                    used_at INTEGER,
                    created_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_password_resets_user_id ON password_resets(user_id);
                CREATE TABLE IF NOT EXISTS user_totp (
                    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                    secret TEXT NOT NULL,
                    confirmed INTEGER NOT NULL DEFAULT 0,
                    last_step INTEGER NOT NULL DEFAULT -1,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS totp_recovery_codes (
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    code_hash TEXT NOT NULL,
                    used_at INTEGER,
                    PRIMARY KEY (user_id, code_hash)
                );
                CREATE TABLE IF NOT EXISTS login_challenges (
                    token_hash TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    expires_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS webhook_deliveries (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    webhook TEXT NOT NULL,
                    url TEXT NOT NULL,
                    event TEXT NOT NULL,
                    body TEXT NOT NULL,
                    signature TEXT,
                    status TEXT NOT NULL,
                    attempts INTEGER NOT NULL DEFAULT 0,
                    last_error TEXT,
                    next_attempt_at INTEGER NOT NULL,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL,
                    subject TEXT,
                    signature_v2 TEXT,
                    signed_at INTEGER
                );
                CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_due
                    ON webhook_deliveries(status, next_attempt_at);
                CREATE TABLE IF NOT EXISTS user_identities (
                    issuer TEXT NOT NULL,
                    subject TEXT NOT NULL,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    linked_at TEXT NOT NULL,
                    PRIMARY KEY (issuer, subject)
                );
                CREATE TABLE IF NOT EXISTS api_tokens (
                    id TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    name TEXT NOT NULL,
                    token_hash TEXT NOT NULL UNIQUE,
                    created_at TEXT NOT NULL,
                    revoked_at TEXT
                );
                CREATE INDEX IF NOT EXISTS idx_api_tokens_user_id ON api_tokens(user_id);",
            )?;
            ensure_user_column(&conn, "email", "email TEXT")?;
            ensure_webhook_subject_column(&conn)?;
            ensure_role_permission_column(&conn, "approve_scope", "approve_scope TEXT NOT NULL DEFAULT 'none'")?;
            ensure_role_permission_column(&conn, "request_review_scope", "request_review_scope TEXT NOT NULL DEFAULT 'none'")?;
            conn.execute_batch(
                "CREATE UNIQUE INDEX IF NOT EXISTS idx_users_email ON users(email) WHERE email IS NOT NULL",
            )?;

            // Databases written before foreign keys were enforced can hold sessions for users
            // that no longer exist. Report and remove them at startup.
            let orphaned = conn.execute(
                "DELETE FROM sessions WHERE user_id NOT IN (SELECT id FROM users)",
                [],
            )?;
            if orphaned > 0 {
                eprintln!("Removed {orphaned} session(s) whose user no longer exists.");
            }

            // Content rows must belong to a record. SQLite cannot add a foreign key to an existing
            // table, so triggers refuse orphaned writes, and leftover rows are removed first.
            for table in [
                "record_revisions",
                "record_translations",
                "record_reviews",
                "slug_claims",
            ] {
                conn.execute(
                    &format!("DELETE FROM {table} WHERE record_id NOT IN (SELECT id FROM records)"),
                    [],
                )?;
                conn.execute_batch(&format!(
                    "CREATE TRIGGER IF NOT EXISTS {table}_requires_record_insert
                       BEFORE INSERT ON {table}
                       WHEN NOT EXISTS (SELECT 1 FROM records WHERE id = NEW.record_id)
                     BEGIN SELECT RAISE(ABORT, 'content row refers to a missing record'); END;
                     CREATE TRIGGER IF NOT EXISTS {table}_requires_record_update
                       BEFORE UPDATE OF record_id ON {table}
                       WHEN NOT EXISTS (SELECT 1 FROM records WHERE id = NEW.record_id)
                     BEGIN SELECT RAISE(ABORT, 'content row refers to a missing record'); END;"
                ))?;
            }

            // Deduplicate any legacy cross-record slug_claims before enforcing the unique index.
            let duplicates: Vec<(String, String, String, String, String, String)> = {
                let mut stmt = conn.prepare(
                    "SELECT c.record_type, c.scope, c.locale, c.field, c.value, c.record_id
                     FROM slug_claims c
                     WHERE c.record_id <> (
                         SELECT MIN(c2.record_id) FROM slug_claims c2
                         WHERE c2.record_type = c.record_type
                           AND c2.scope = c.scope
                           AND c2.locale = c.locale
                           AND c2.field = c.field
                           AND c2.value = c.value
                     )",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            for (rt, sc, loc, fld, val, rid) in &duplicates {
                eprintln!(
                    "Deduplicated legacy slug_claim on {rt}.{fld}='{val}' ({sc}, locale='{loc}'): dropped record '{rid}'"
                );
                conn.execute(
                    "DELETE FROM slug_claims
                     WHERE record_type = ?1 AND scope = ?2 AND locale = ?3
                       AND field = ?4 AND value = ?5 AND record_id = ?6",
                    params![rt, sc, loc, fld, val, rid],
                )?;
            }
            conn.execute_batch(
                "CREATE UNIQUE INDEX IF NOT EXISTS idx_slug_claims_unique_source
                    ON slug_claims (record_type, scope, locale, field, value, source);
                 DELETE FROM slug_claim_owners WHERE record_id NOT IN (SELECT id FROM records);
                 INSERT OR IGNORE INTO slug_claim_owners
                    (record_type, scope, locale, field, value, record_id)
                 SELECT record_type, scope, locale, field, value, MIN(record_id)
                 FROM slug_claims
                 GROUP BY record_type, scope, locale, field, value;",
            )?;

            conn.execute_batch("COMMIT")?;

            Ok::<_, Box<dyn Error + Send + Sync>>(Self {
                conn: Arc::new(Mutex::new(conn)),
            })
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    /// Opens an existing SQLite database file in strict read-only mode without
    /// altering journal mode, creating tables, or executing startup backfills.
    pub async fn connect_readonly(path: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let path = path.to_string();
        tokio::task::spawn_blocking(move || {
            let file_path = path.strip_prefix("sqlite://").unwrap_or(&path);
            if file_path == ":memory:" {
                return Err("cannot open an in-memory SQLite database in read-only mode".into());
            }
            if !std::path::Path::new(file_path).is_file() {
                return Err(format!("database file '{file_path}' does not exist").into());
            }
            let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let conn = Connection::open_with_flags(file_path, flags)?;
            conn.pragma_update(None, "query_only", true)?;
            conn.busy_timeout(std::time::Duration::from_secs(5))?;
            Ok::<_, Box<dyn Error + Send + Sync>>(Self {
                conn: Arc::new(Mutex::new(conn)),
            })
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    fn generate_id() -> Result<String, getrandom::Error> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes)?;
        let mut id = String::with_capacity(bytes.len() * 2);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in bytes {
            id.push(HEX[usize::from(byte >> 4)] as char);
            id.push(HEX[usize::from(byte & 0x0f)] as char);
        }
        Ok(id)
    }

    fn now() -> Result<String, std::time::SystemTimeError> {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs().to_string())
    }
}

/// Stores the relation references of one revision. Written in the same transaction as the
/// revision, so the index never describes a revision that is not stored.
fn write_revision_references(
    conn: &Connection,
    record_id: &str,
    revision: i64,
    references: &[RelationReference],
) -> rusqlite::Result<()> {
    for reference in references {
        conn.execute(
            "INSERT INTO record_revision_references (record_id, revision, path, target_type, target_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                record_id,
                revision,
                reference.path,
                reference.target_type,
                reference.target_id
            ],
        )?;
    }
    Ok(())
}

/// Writes a record snapshot inside an open transaction. `Ok(false)` when the record is no
/// longer at `expected_revision`; nothing is written then.
fn rewrite_record_in(
    conn: &Connection,
    id: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft: (&str, &[RelationReference]),
    published: Option<(&str, &[RelationReference])>,
    now: &str,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let (draft_json, draft_references) = draft;
    let (revision, published_revision): (i64, Option<i64>) = conn.query_row(
        "SELECT revision, published_revision FROM records WHERE id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if revision != expected_revision {
        // A newer edit landed after the migration read the record; writing now would
        // overwrite it, so nothing is changed.
        return Ok(false);
    }
    if expected_published.is_some_and(|expected| published_revision != expected) {
        // Published or withdrawn since the migration read it.
        return Ok(false);
    }
    // A rewrite is a new revision: approvals and review requests made for the old content no
    // longer match, so they must be made again. A schedule pinned to the old revision follows
    // the rewrite, so the due publish takes the migrated draft rather than the old one.
    let next = revision + 1;
    conn.execute(
        "UPDATE records SET data = ?1, updated_at = ?2, revision = ?3 WHERE id = ?4",
        params![draft_json, now, next, id],
    )?;
    conn.execute(
        "UPDATE records SET scheduled_revision = ?1 WHERE id = ?2 AND scheduled_revision = ?3",
        params![next, id, revision],
    )?;
    conn.execute(
        "INSERT INTO record_revisions (record_id, revision, data, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![id, next, draft_json, now],
    )?;
    write_revision_references(conn, id, next, draft_references)?;
    // Clear record-scoped claims; `apply_migration` writes the migrated claims in the same transaction.
    conn.execute(
        "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'record'",
        params![id],
    )?;
    if let (Some(pub_rev), Some((pub_json, published_references))) = (published_revision, published)
    {
        conn.execute(
            "UPDATE record_revisions SET data = ?1 WHERE record_id = ?2 AND revision = ?3",
            params![pub_json, id, pub_rev],
        )?;
        conn.execute(
            "DELETE FROM record_revision_references WHERE record_id = ?1 AND revision = ?2",
            params![id, pub_rev],
        )?;
        write_revision_references(conn, id, pub_rev, published_references)?;
    }
    Ok(true)
}

/// Writes a translation snapshot inside an open transaction and bumps the record revision,
/// since translation edits bump it too. `Ok(false)` when the translation is not at
/// `expected_revision`; nothing is written then.
#[expect(
    clippy::too_many_arguments,
    reason = "the migration check adds revision bump and expectation flags to an already wide parameter list"
)]
fn rewrite_translation_in(
    conn: &Connection,
    record_id: &str,
    locale: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft_json: &str,
    published_json: Option<&str>,
    now: &str,
    bump_record: bool,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let published_now: Option<Option<i64>> = conn
        .query_row(
            "SELECT published_revision FROM record_translations WHERE record_id = ?1 AND locale = ?2",
            params![record_id, locale],
            |row| row.get(0),
        )
        .optional()?;
    if expected_published.is_some_and(|expected| published_now != Some(expected)) {
        // Published or unpublished since the migration read it.
        return Ok(false);
    }
    let changed = conn.execute(
        "UPDATE record_translations
         SET data = ?1, published_data = COALESCE(?2, published_data), updated_at = ?3
         WHERE record_id = ?4 AND locale = ?5 AND revision = ?6",
        params![
            draft_json,
            published_json,
            now,
            record_id,
            locale,
            expected_revision
        ],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    if bump_record {
        // Approval covers the record's revision, which translation edits bump once per migration.
        conn.execute(
            "INSERT INTO record_revisions (record_id, revision, data, created_at)
             SELECT id, revision + 1, data, ?2 FROM records WHERE id = ?1",
            params![record_id, now],
        )?;
        conn.execute(
            "UPDATE records
             SET scheduled_revision = CASE WHEN scheduled_revision = revision THEN revision + 1 ELSE scheduled_revision END,
                 revision = revision + 1
             WHERE id = ?1",
            params![record_id],
        )?;
    }
    // Clear translation-scoped claims for this locale; `apply_migration` writes the migrated ones.
    conn.execute(
        "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'translation' AND locale = ?2",
        params![record_id, locale],
    )?;
    Ok(true)
}

#[async_trait]
impl Repository for SqliteRepository {
    async fn replace_slug_claims(
        &self,
        record_id: &str,
        scope: ClaimScope,
        locale: Option<&str>,
        source: ClaimSource,
        claims: Vec<SlugClaim>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let locale = locale.map(str::to_owned);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            write_slug_claims(
                &transaction,
                &record_id,
                scope.as_str(),
                locale.as_deref(),
                source.as_str(),
                &claims,
            )?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn record_ids_mentioning(
        &self,
        record_type: &str,
        needle: &str,
    ) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
        let record_type = record_type.to_string();
        let needle = needle.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
        let conn = conn
            .lock()
            .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
        let mut stmt = conn.prepare(
            "SELECT r.id FROM records r
             WHERE r.type = ?1 AND r.deleted_at IS NULL AND (
                 instr(r.data, ?2) > 0
                 OR EXISTS (SELECT 1 FROM record_revisions v
                            WHERE v.record_id = r.id AND v.revision = r.published_revision
                              AND instr(v.data, ?2) > 0)
                 OR EXISTS (SELECT 1 FROM record_translations t
                            WHERE t.record_id = r.id
                              AND (instr(t.data, ?2) > 0 OR instr(COALESCE(t.published_data, ''), ?2) > 0))
             ) ORDER BY r.id",
        )?;
        let ids = stmt
            .query_map(rusqlite::params![record_type, needle], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(ids)
        })
        .await?
    }

    async fn create_checked_audited(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
        fixed_id: Option<String>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let id = match fixed_id {
            Some(id) => id,
            None => Self::generate_id()?,
        };
        let now = Self::now()?;
        let data_json = serde_json::to_string(&record.data)?;
        let record_type = record.record_type.clone();
        let data = record.data.clone();
        let audit = audit.cloned();
        let idempotency = idempotency.cloned();

        let conn = Arc::clone(&self.conn);
        let id_clone = id.clone();
        let record_type_clone = record_type.clone();
        let data_json_clone = data_json.clone();
        let now_clone = now.clone();

        let locale_clone = record.locale.clone();
        let base_id_clone = record.base_id.clone();
        let created_by_clone = record.created_by.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if singleton {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE type = ?1 AND deleted_at IS NULL)",
                    [&record_type_clone],
                    |row| row.get(0),
                )?;
                if exists {
                    return Err(Box::new(SingletonExists(record_type_clone)) as Box<dyn Error + Send + Sync>);
                }
            }
            if !references.is_empty() {
                check_relation_targets(&transaction, references.clone())?;
            }
            transaction.execute(
                "INSERT INTO records (id, type, data, created_at, updated_at, locale, base_id, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![&id_clone, &record_type_clone, &data_json_clone, &now_clone, &now_clone, &locale_clone, &base_id_clone, &created_by_clone],
            )?;
            transaction.execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at) VALUES (?1, 1, ?2, ?3)",
                params![&id_clone, &data_json_clone, &now_clone],
            )?;
            write_revision_references(&transaction, &id_clone, 1, &references)?;
            if let Some(claims) = &claims {
                write_slug_claims(&transaction, &id_clone, "record", None, "draft", claims)?;
            }
            if let Some(event) = &audit {
                insert_audit_event(&transaction, event, Some(&id_clone), Some(1))?;
            }
            if let Some(idem) = &idempotency {
                complete_idempotency_in(&transaction, idem, Some(&id_clone))?;
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)??;

        Ok(Record {
            id,
            record_type,
            data,
            created_at: now.clone(),
            updated_at: now,
            locale: record.locale.clone(),
            base_id: record.base_id.clone(),
            revision: 1,
            created_by: record.created_by.clone(),
        })
    }

    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by FROM records WHERE id = ?1 AND deleted_at IS NULL"
            )?;

            let mut rows = stmt.query(params![&id])?;

            if let Some(row) = rows.next()? {
                Ok(Some(record_from_row(row)?))
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn update_checked_revision_audited(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
        expected_revision: Option<i64>,
        claims: Option<Vec<SlugClaim>>,
        audit: Option<&AuditEvent>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let data_json = serde_json::to_string(&record.data)?;
        let id = id.to_string();
        let data = record.data.clone();
        let audit = audit.cloned();

        let conn = Arc::clone(&self.conn);
        let id_clone = id.clone();
        let data_json_clone = data_json.clone();
        let now_clone = now.clone();

        let (record_type, revision) = tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(parent) = parent {
                let graph = parent_graph(&transaction, &parent.vocabulary, parent.field)?;
                hierarchy::check_cycle(&graph, &id_clone, &parent.target_id)?;
            }
            if !references.is_empty() {
                check_relation_targets(&transaction, references.clone())?;
            }
            let (record_type, current_revision, next_revision): (String, i64, i64) = transaction.query_row(
                "SELECT type, revision, (SELECT MAX(revision) + 1 FROM record_revisions WHERE record_id = ?1)
                 FROM records WHERE id = ?1 AND deleted_at IS NULL",
                params![&id_clone],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            if let Some(expected) = expected_revision {
                if current_revision != expected {
                    return Err(Box::new(RevisionConflict {
                        expected,
                        actual: current_revision,
                    }) as Box<dyn Error + Send + Sync>);
                }
            }

            transaction.execute(
                "UPDATE records SET data = ?1, updated_at = ?2, revision = ?3 WHERE id = ?4",
                params![&data_json_clone, &now_clone, next_revision, &id_clone],
            )?;
            transaction.execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![&id_clone, next_revision, &data_json_clone, &now_clone],
            )?;
            write_revision_references(&transaction, &id_clone, next_revision, &references)?;
            if let Some(claims) = &claims {
                write_slug_claims(&transaction, &id_clone, "record", None, "draft", claims)?;
            }
            if let Some(event) = &audit {
                insert_audit_event(&transaction, event, Some(&id_clone), Some(next_revision))?;
            }
            transaction.commit()?;

            Ok::<_, Box<dyn Error + Send + Sync>>((record_type, next_revision))
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)??;

        Ok(Record {
            id,
            record_type,
            data,
            created_at: String::new(),
            updated_at: now,
            revision,
            locale: None,
            base_id: None,
            created_by: None,
        })
    }

    async fn check_vocabulary_hierarchy(
        &self,
        vocabulary: &str,
        field: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let vocabulary = vocabulary.to_owned();
        let field = field.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            hierarchy::check_vocabulary(&parent_graph(&conn, &vocabulary, &field)?)?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
    }

    async fn delete_with_reference_check(
        &self,
        id: &str,
        inspector: Option<ReferenceInspector>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(inspector) = inspector {
                check_inbound_references(&transaction, &id, &inspector)?;
            }
            transaction.execute(
                "DELETE FROM record_translations WHERE record_id = ?1",
                params![&id],
            )?;
            transaction.execute(
                "DELETE FROM record_revision_references WHERE record_id = ?1",
                params![&id],
            )?;
            transaction.execute(
                "DELETE FROM record_revisions WHERE record_id = ?1",
                params![&id],
            )?;
            transaction.execute(
                "DELETE FROM record_reviews WHERE record_id = ?1",
                params![&id],
            )?;
            let affected =
                transaction.execute("DELETE FROM records WHERE id = ?1", params![&id])?;
            transaction.execute("DELETE FROM slug_claims WHERE record_id = ?1", params![&id])?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(affected > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn trash_checked_audited(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let deleted_by = deleted_by.map(str::to_owned);
        let audit = audit.cloned();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(inspector) = inspector {
                check_inbound_references(&transaction, &id, &inspector)?;
            }
            let changed = transaction.execute(
                &format!(
                    "UPDATE records SET deleted_at = ?2, deleted_by = ?3, published_revision = NULL, {}
                     WHERE id = ?1 AND deleted_at IS NULL",
                    schedule::CLEAR
                ),
                params![&id, &now, &deleted_by],
            )?;
            // A restored record must not bring back translations published before the trash.
            if changed > 0 {
                transaction.execute(
                    "UPDATE record_translations SET published_revision = NULL, published_data = NULL
                     WHERE record_id = ?1",
                    params![&id],
                )?;
            }
            if changed > 0 {
                // A restored record needs a new review request: the approval does not carry over.
                transaction.execute("DELETE FROM record_reviews WHERE record_id = ?1", params![&id])?;
                transaction.execute(
                    "DELETE FROM slug_claims WHERE record_id = ?1 AND (scope = 'record' OR source = 'published')",
                    params![&id],
                )?;
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
                if let Some(event) = &audit {
                    insert_audit_event(&transaction, event, Some(&id), None)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn restore_checked(
        &self,
        id: &str,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if singleton {
                let trashed_type: Option<String> = transaction
                    .query_row(
                        "SELECT type FROM records WHERE id = ?1 AND deleted_at IS NOT NULL",
                        params![&id],
                        |row| row.get(0),
                    )
                    .optional()?;
                let Some(record_type) = trashed_type else {
                    return Ok::<_, Box<dyn Error + Send + Sync>>(false);
                };
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE type = ?1 AND deleted_at IS NULL)",
                    [&record_type],
                    |row| row.get(0),
                )?;
                if exists {
                    return Err(
                        Box::new(SingletonExists(record_type)) as Box<dyn Error + Send + Sync>
                    );
                }
            }
            check_relation_targets(&transaction, references)?;
            let changed = transaction.execute(
                "UPDATE records SET deleted_at = NULL, deleted_by = NULL
                 WHERE id = ?1 AND deleted_at IS NOT NULL",
                params![&id],
            )?;
            if let (true, Some(claims)) = (changed > 0, &claims) {
                write_slug_claims(&transaction, &id, "record", None, "draft", claims)?;
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn read_trashed(
        &self,
        id: &str,
    ) -> Result<Option<TrashedRecord>, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(&format!(
                "{TRASH_SELECT} WHERE id = ?1 AND deleted_at IS NOT NULL"
            ))?;
            let mut rows = statement.query(params![&id])?;
            match rows.next()? {
                Some(row) => Ok(Some(trashed_from_row(row)?)),
                None => Ok(None),
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_trashed(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<TrashedRecord>, Box<dyn Error + Send + Sync>> {
        let record_type = record_type.map(str::to_owned);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(&format!(
                "{TRASH_SELECT} WHERE deleted_at IS NOT NULL AND (?1 IS NULL OR type = ?1)
                 ORDER BY CAST(deleted_at AS INTEGER) DESC, id LIMIT ?2 OFFSET ?3"
            ))?;
            let rows =
                statement.query_map(params![record_type, limit, offset], trashed_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn review_state(
        &self,
        id: &str,
    ) -> Result<Option<ReviewState>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let review = conn
                .query_row(
                    "SELECT record_id, revision, status, requested_by, decided_by, note, updated_at
                     FROM record_reviews WHERE record_id = ?1",
                    params![id],
                    |row| {
                        let status: String = row.get(2)?;
                        Ok(ReviewState {
                            record_id: row.get(0)?,
                            revision: row.get(1)?,
                            status: ReviewStatus::parse(&status).unwrap_or(ReviewStatus::InReview),
                            requested_by: row.get(3)?,
                            decided_by: row.get(4)?,
                            note: row.get(5)?,
                            updated_at: row.get(6)?,
                        })
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(review)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn decide_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let review = review.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = transaction.execute(
                "UPDATE record_reviews
                    SET status = ?1, decided_by = ?2, note = ?3, updated_at = ?4
                  WHERE record_id = ?5 AND revision = ?6 AND status = 'in_review'
                    AND EXISTS (SELECT 1 FROM records r
                                WHERE r.id = record_reviews.record_id AND r.deleted_at IS NULL)",
                params![
                    review.status.as_str(),
                    review.decided_by,
                    review.note,
                    review.updated_at,
                    review.record_id,
                    review.revision,
                ],
            )?;
            if changed == 1 {
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn request_review_state(
        &self,
        review: &ReviewState,
        expected: Option<&ReviewState>,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let review = review.clone();
        let expected = expected.cloned();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let params = params![
                review.record_id,
                review.revision,
                review.status.as_str(),
                review.requested_by,
                review.decided_by,
                review.note,
                review.updated_at,
            ];
            let changed = match expected {
                None => transaction.execute(
                    "INSERT INTO record_reviews
                        (record_id, revision, status, requested_by, decided_by, note, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(record_id) DO NOTHING",
                    params,
                )?,
                Some(expected) => transaction.execute(
                    "UPDATE record_reviews SET
                        revision = ?2, status = ?3, requested_by = ?4, decided_by = ?5,
                        note = ?6, updated_at = ?7
                     WHERE record_id = ?1 AND revision = ?8 AND status = ?9 AND updated_at = ?10",
                    params![
                        review.record_id,
                        review.revision,
                        review.status.as_str(),
                        review.requested_by,
                        review.decided_by,
                        review.note,
                        review.updated_at,
                        expected.revision,
                        expected.status.as_str(),
                        expected.updated_at,
                    ],
                )?,
            };
            if changed == 1 {
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn set_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let review = review.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "INSERT INTO record_reviews
                    (record_id, revision, status, requested_by, decided_by, note, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(record_id) DO UPDATE SET
                    revision = excluded.revision,
                    status = excluded.status,
                    requested_by = excluded.requested_by,
                    decided_by = excluded.decided_by,
                    note = excluded.note,
                    updated_at = excluded.updated_at",
                params![
                    review.record_id,
                    review.revision,
                    review.status.as_str(),
                    review.requested_by,
                    review.decided_by,
                    review.note,
                    review.updated_at,
                ],
            )?;
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery)?;
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn purge_trashed(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let trashed: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM records WHERE id = ?1 AND deleted_at IS NOT NULL)",
                params![&id],
                |row| row.get(0),
            )?;
            if !trashed {
                return Ok(false);
            }
            transaction.execute(
                "DELETE FROM record_translations WHERE record_id = ?1",
                params![&id],
            )?;
            transaction.execute(
                "DELETE FROM record_revision_references WHERE record_id = ?1",
                params![&id],
            )?;
            transaction.execute(
                "DELETE FROM record_revisions WHERE record_id = ?1",
                params![&id],
            )?;
            transaction.execute(
                "DELETE FROM record_reviews WHERE record_id = ?1",
                params![&id],
            )?;
            transaction.execute("DELETE FROM records WHERE id = ?1", params![&id])?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(true)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn publish_checked_audited(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let audit = audit.cloned();
        let idempotency = idempotency.cloned();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            check_relation_targets(&transaction, references)?;
            let current_state: Option<(i64, Option<i64>)> = transaction
                .query_row(
                    "SELECT revision, published_revision FROM records WHERE id = ?1 AND deleted_at IS NULL",
                    params![&id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((current_rev, Some(pub_rev))) = current_state {
                if pub_rev == current_rev && expected.is_none_or(|exp| exp == current_rev) {
                    if let Some(idem) = &idempotency {
                        complete_idempotency_in(&transaction, idem, None)?;
                        transaction.commit()?;
                    }
                    return Ok::<_, Box<dyn Error + Send + Sync>>(true);
                }
            }
            if require_approval {
                let approved = transaction
                    .query_row(
                        "SELECT 1 FROM record_reviews
                         WHERE record_id = ?1 AND revision = ?2 AND status = 'approved'",
                        params![&id, expected],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                if !approved {
                    return Ok::<_, Box<dyn Error + Send + Sync>>(false);
                }
            }
            let changed = transaction.execute(
                &format!(
                    "UPDATE records SET published_revision = revision, last_published_at = ?2,
                   first_published_at = COALESCE(first_published_at, ?2), {}
                 WHERE id = ?1 AND deleted_at IS NULL AND (?3 IS NULL OR revision = ?3)",
                    schedule::CLEAR
                ),
                params![id, now, expected],
            )?;
            if let (true, Some(claims)) = (changed > 0, &claims) {
                write_slug_claims(&transaction, &id, "record", None, "published", claims)?;
            }
            if changed > 0 {
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
                if let Some(event) = &audit {
                    insert_audit_event(&transaction, event, Some(&id), expected)?;
                }
                if let Some(idem) = &idempotency {
                    complete_idempotency_in(&transaction, idem, None)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn discard_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let published: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT v.data, v.revision FROM records r JOIN record_revisions v
                       ON v.record_id = r.id AND v.revision = r.published_revision
                     WHERE r.id = ?1",
                    params![&id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((data, revision)) = published else {
                return Ok(false);
            };
            if expected.is_some_and(|expected| expected != revision) {
                return Ok(false);
            }
            check_relation_targets(&transaction, references)?;
            transaction.execute(
                "UPDATE records SET data = ?2, updated_at = ?3, revision = ?4 WHERE id = ?1",
                params![&id, &data, &now, revision],
            )?;
            transaction.execute(
                "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'record' AND source = 'draft'",
                params![&id],
            )?;
            transaction.execute(
                "INSERT INTO slug_claims (record_type, scope, locale, field, value, source, record_id)
                 SELECT record_type, scope, locale, field, value, 'draft', record_id FROM slug_claims
                 WHERE record_id = ?1 AND scope = 'record' AND source = 'published'",
                params![&id],
            )?;
            transaction.execute(
                &format!(
                    "UPDATE records SET {} WHERE id = ?1 AND publish_at IS NOT NULL",
                    schedule::DROP_PUBLISH
                ),
                params![&id],
            )?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(true)
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn publication(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, Publication>, Box<dyn Error + Send + Sync>> {
        let ids = ids.to_vec();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(
                "SELECT revision, published_revision, first_published_at, last_published_at,
                    schedule_version, publish_at, unpublish_at, scheduled_revision, schedule_error
                 FROM records WHERE id = ?1",
            )?;
            let mut states = HashMap::with_capacity(ids.len());
            for id in ids {
                let state = statement
                    .query_row([&id], |row| {
                        Ok(Publication::new(
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            Schedule {
                                version: row.get(4)?,
                                publish_at: row.get(5)?,
                                unpublish_at: row.get(6)?,
                                revision: row.get(7)?,
                                error: row.get(8)?,
                            },
                        ))
                    })
                    .optional()?;
                if let Some(state) = state {
                    states.insert(id, state);
                }
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(states)
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn unpublish_with_outbox_audited(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let audit = audit.cloned();
        let idempotency = idempotency.cloned();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = transaction.execute(
                &format!(
                    "UPDATE records SET published_revision = NULL, {} WHERE id = ?1 AND deleted_at IS NULL",
                    schedule::CLEAR
                ),
                params![id],
            )?;
            if changed > 0 {
                transaction.execute(
                    "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'record' AND source = 'published'",
                    params![&id],
                )?;
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
                if let Some(event) = &audit {
                    insert_audit_event(&transaction, event, Some(&id), None)?;
                }
                if let Some(idem) = &idempotency {
                    complete_idempotency_in(&transaction, idem, None)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_owned();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if change.publish_at.is_some() {
                check_relation_targets(&transaction, references)?;
            }
            let changed = transaction.execute(
                schedule::CHANGE,
                params![
                    id,
                    change.revision,
                    change.version,
                    change.publish_at,
                    change.unpublish_at
                ],
            )?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await?
    }

    async fn due_publications(
        &self,
        now: i64,
        limit: i64,
    ) -> Result<Vec<DuePublication>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(schedule::DUE)?;
            let mut rows = statement.query(params![now, limit])?;
            let mut due = Vec::new();
            while let Some(row) = rows.next()? {
                let raw: Option<String> = row.get(3)?;
                due.push(DuePublication {
                    id: row.get(0)?,
                    version: row.get(1)?,
                    record_type: row.get(2)?,
                    data: raw.as_deref().map(serde_json::from_str).transpose()?,
                    expires: row.get(4)?,
                    revision: row.get(5)?,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(due)
        })
        .await?
    }

    async fn apply_due_publication(
        &self,
        due: &DuePublication,
        now: i64,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let (id, version, expires) = (due.id.clone(), due.version, due.expires);
        let scheduled_revision = due.revision;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = if expires {
                let changed = transaction.execute(schedule::EXPIRE, params![id, version])?;
                if changed > 0 {
                    transaction.execute(
                        "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'record' AND source = 'published'",
                        params![&id],
                    )?;
                }
                changed
            } else {
                check_relation_targets(&transaction, references)?;
                if require_approval {
                    let approved = transaction
                        .query_row(
                            "SELECT 1 FROM record_reviews
                             WHERE record_id = ?1 AND revision = ?2 AND status = 'approved'",
                            params![&id, scheduled_revision],
                            |_| Ok(()),
                        )
                        .optional()?
                        .is_some();
                    if !approved {
                        return Ok::<_, Box<dyn Error + Send + Sync>>(false);
                    }
                }
                let changed =
                    transaction.execute(schedule::PUBLISH, params![id, version, now.to_string()])?;
                if let (true, Some(claims)) = (changed > 0, &claims) {
                    write_slug_claims(&transaction, &id, "record", None, "published", claims)?;
                }
                changed
            };
            if changed > 0 {
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await?
    }

    async fn fail_due_publication(
        &self,
        due: &DuePublication,
        error: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let (id, version, error) = (due.id.clone(), due.version, error.to_owned());
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(schedule::FAIL, params![id, version, error])?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
    }

    async fn read_published(
        &self,
        id: &str,
    ) -> Result<Option<Record>, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
                 FROM records r JOIN record_revisions v
                   ON v.record_id = r.id AND v.revision = r.published_revision
                 WHERE r.id = ?1 AND r.deleted_at IS NULL",
            )?;
            let mut rows = statement.query(params![id])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            Ok(Some(record_from_row(row)?))
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let record_type = record_type.to_string();
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
                 FROM records r JOIN record_revisions v
                   ON v.record_id = r.id AND v.revision = r.published_revision
                 WHERE r.type = ?1 AND r.deleted_at IS NULL ORDER BY r.id LIMIT ?2 OFFSET ?3",
            )?;
            let rows = statement.query_map(params![record_type, limit, offset], record_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        use rusqlite::types::Value as Sql;
        let mut sql = String::from(
            "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
             FROM records r JOIN record_revisions v
               ON v.record_id = r.id AND v.revision = r.published_revision
             WHERE r.type = ? AND r.deleted_at IS NULL",
        );
        let mut args = vec![Sql::Text(record_type.to_string())];
        for (field, value) in &select.equals {
            sql.push_str(" AND json_extract(v.data, ?) = ?");
            args.push(sqlite_path(field)?);
            args.push(sqlite_scalar(value)?);
        }
        for (field, value) in &select.contains {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM json_each(v.data, ?) WHERE json_each.value = ?)",
            );
            args.push(sqlite_path(field)?);
            args.push(sqlite_scalar(value)?);
        }
        if let Some(locale) = &select.locale {
            sql.push_str(" AND r.locale = ?");
            args.push(Sql::Text(locale.clone()));
        }
        if let Some((target_type, target_id)) = &select.references_to {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM record_revision_references ref
                   WHERE ref.record_id = r.id AND ref.revision = r.published_revision
                     AND ref.target_type = ? AND ref.target_id = ?)",
            );
            args.push(Sql::Text(target_type.clone()));
            args.push(Sql::Text(target_id.clone()));
        }
        match &select.sort {
            None => sql.push_str(" ORDER BY r.id ASC"),
            Some(sort) => {
                // Missing values sort first when ascending and last when descending, as the
                // in-memory order does. The id tie-break always ascends.
                let direction = if sort.ascending { "ASC" } else { "DESC" };
                sql.push_str(&format!(
                    " ORDER BY (json_extract(v.data, ?) IS NOT NULL) {direction}, json_extract(v.data, ?) {direction}, r.id ASC"
                ));
                args.push(sqlite_path(&sort.field)?);
                args.push(sqlite_path(&sort.field)?);
            }
        }
        sql.push_str(" LIMIT ? OFFSET ?");
        args.push(Sql::Integer(select.limit as i64));
        args.push(Sql::Integer(select.offset as i64));
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(&sql)?;
            let rows =
                statement.query_map(rusqlite::params_from_iter(args.iter()), record_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>)?
    }

    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let record_type = record_type.to_string();
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by FROM records WHERE type = ?1 AND deleted_at IS NULL ORDER BY id LIMIT ?2 OFFSET ?3"
            )?;

            let rows = stmt.query_map(params![&record_type, limit, offset], record_from_row)?;

            let mut records = Vec::new();
            for record in rows {
                records.push(record?);
            }

            Ok::<_, Box<dyn Error + Send + Sync>>(records)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_metadata(
        &self,
        key: &str,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let key = key.to_string();
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare("SELECT value FROM schema_metadata WHERE key = ?1")?;
            let mut rows = stmt.query(params![&key])?;

            if let Some(row) = rows.next()? {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn set_schema_checkpoint_if(
        &self,
        expected: Option<&str>,
        hash: &str,
        definition: &str,
        forms: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let expected = expected.map(str::to_owned);
        let hash = hash.to_owned();
        let definition = definition.to_owned();
        let forms = forms.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            // Immediate takes the write lock before the read, so no other writer slips in between.
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let stored: Option<String> = transaction
                .query_row(
                    "SELECT value FROM schema_metadata WHERE key = 'schema_hash'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if stored != expected {
                return Ok::<_, Box<dyn Error + Send + Sync>>(false);
            }
            transaction.execute(
                "INSERT INTO schema_metadata (key, value) VALUES ('schema_hash', ?1), ('schema_definition', ?2), ('schema_forms', ?3)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![hash, definition, forms],
            )?;
            transaction.commit()?;
            Ok(true)
        })
        .await?
    }

    async fn replace_revision_references(
        &self,
        record_id: &str,
        revision: i64,
        references: &[RelationReference],
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let references = references.to_vec();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "DELETE FROM record_revision_references WHERE record_id = ?1 AND revision = ?2",
                params![&record_id, revision],
            )?;
            write_revision_references(&transaction, &record_id, revision, &references)?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn revision_rows_after(
        &self,
        after: Option<(&str, i64)>,
        limit: usize,
    ) -> Result<Vec<RevisionRow>, Box<dyn Error + Send + Sync>> {
        let (after_id, after_revision) = match after {
            Some((id, revision)) => (id.to_string(), revision),
            None => (String::new(), -1),
        };
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(
                "SELECT v.record_id, r.type, v.revision, v.data FROM record_revisions v
                 JOIN records r ON r.id = v.record_id
                 WHERE (v.record_id, v.revision) > (?1, ?2)
                 ORDER BY v.record_id, v.revision LIMIT ?3",
            )?;
            let rows =
                statement.query_map(params![after_id, after_revision, limit as i64], |row| {
                    let data: String = row.get(3)?;
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        data,
                    ))
                })?;
            let mut out = Vec::new();
            for row in rows {
                let (record_id, record_type, revision, data) = row?;
                out.push(RevisionRow {
                    record_id,
                    record_type,
                    revision,
                    data: serde_json::from_str(&data)?,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(out)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn set_metadata(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let key = key.to_string();
        let value = value.to_string();
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT OR REPLACE INTO schema_metadata (key, value) VALUES (?1, ?2)",
                params![&key, &value],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn count_users(&self) -> Result<i64, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
            Ok::<_, Box<dyn Error + Send + Sync>>(count)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_users(&self) -> Result<Vec<User>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users ORDER BY username",
            )?;
            let rows = stmt.query_map([], user_from_row)?;
            let mut users = Vec::new();
            for row in rows {
                users.push(row?);
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(users)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_user_by_id(&self, id: &str) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&id],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_user_by_username(
        &self,
        username: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let username = username.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE username = ?1",
                    [&username],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_user_by_email(
        &self,
        email: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let email = email.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE email = ?1",
                    [&email],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn set_user_email(
        &self,
        id: &str,
        email: Option<&str>,
        updated_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let email = email.map(str::to_string);
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let result = conn.execute(
                "UPDATE users SET email = ?1, updated_at = ?2 WHERE id = ?3",
                params![email, updated_at, id],
            );
            match result {
                Ok(0) => Err(Box::new(AuthError::NotFound(id)) as Box<dyn Error + Send + Sync>),
                Ok(_) => Ok(()),
                Err(rusqlite::Error::SqliteFailure(error, Some(message)))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation
                        && message.contains("users.email") =>
                {
                    Err(Box::new(AuthError::EmailTaken(email.unwrap_or_default()))
                        as Box<dyn Error + Send + Sync>)
                }
                Err(error) => Err(Box::new(error) as Box<dyn Error + Send + Sync>),
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_user_by_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let issuer = issuer.to_string();
        let subject = subject.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                     FROM user_identities i JOIN users u ON u.id = i.user_id
                     WHERE i.issuer = ?1 AND i.subject = ?2",
                    [&issuer, &subject],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn link_identity(
        &self,
        issuer: &str,
        subject: &str,
        user_id: &str,
        linked_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let issuer = issuer.to_string();
        let subject = subject.to_string();
        let user_id = user_id.to_string();
        let linked_at = linked_at.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO user_identities (issuer, subject, user_id, linked_at)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(issuer, subject) DO NOTHING",
                params![issuer, subject, user_id, linked_at],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn bootstrap_admin(&self, user: &User) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user = user.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
            if count > 0 {
                return Ok::<_, Box<dyn Error + Send + Sync>>(false);
            }
            tx.execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    user.id,
                    user.username,
                    user.password_hash,
                    user.role.as_str(),
                    i64::from(user.active),
                    user.created_at,
                    user.updated_at,
                    user.email,
                ],
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn create_user(&self, user: &User) -> Result<User, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user = user.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            match conn.execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    user.id,
                    user.username,
                    user.password_hash,
                    user.role.as_str(),
                    i64::from(user.active),
                    user.created_at,
                    user.updated_at,
                    user.email,
                ],
            ) {
                Ok(_) => Ok::<_, Box<dyn Error + Send + Sync>>(user),
                Err(rusqlite::Error::SqliteFailure(error, Some(message)))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation
                        && message.contains("users.email") =>
                {
                    Err(Box::new(AuthError::EmailTaken(user.email.unwrap_or_default()))
                        as Box<dyn Error + Send + Sync>)
                }
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    Err(Box::new(AuthError::UsernameTaken(user.username))
                        as Box<dyn Error + Send + Sync>)
                }
                Err(error) => Err(Box::new(error) as Box<dyn Error + Send + Sync>),
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn update_user(
        &self,
        id: &str,
        role: Role,
        active: bool,
        updated_at: &str,
    ) -> Result<User, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(existing) = tx
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&id],
                    user_from_row,
                )
                .optional()?
            else {
                return Err(Box::new(AuthError::NotFound(id)) as Box<dyn Error + Send + Sync>);
            };
            let losing_admin =
                existing.role == Role::Admin && existing.active && (role != Role::Admin || !active);
            if losing_admin {
                let active_admins: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM users WHERE role = 'admin' AND active = 1",
                    [],
                    |row| row.get(0),
                )?;
                if active_admins <= 1 {
                    return Err(Box::new(AuthError::LastActiveAdmin));
                }
            }
            tx.execute(
                "UPDATE users SET role = ?1, active = ?2, updated_at = ?3 WHERE id = ?4",
                params![role.as_str(), i64::from(active), updated_at, id],
            )?;
            if !active {
                tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&id])?;
                tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&id])?;
                // Deactivation ends API tokens too, so reactivating the account does not
                // bring them back.
                tx.execute(
                    "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                    params![updated_at, id],
                )?;
            }
            let updated = tx.query_row(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = ?1",
                [&id],
                user_from_row,
            )?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(updated)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn reset_user_password(
        &self,
        id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let password_hash = password_hash.to_string();
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
                params![password_hash, updated_at, id],
            )?;
            if changed == 0 {
                return Err(Box::new(AuthError::NotFound(id)) as Box<dyn Error + Send + Sync>);
            }
            tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&id])?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL",
                [&id],
            )?;
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&id])?;
            // API tokens are credentials too: a reset ends them, not only the sessions.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                params![updated_at, id],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn recover_admin(
        &self,
        id: &str,
        username: &str,
        password_hash: &str,
        now: &str,
    ) -> Result<User, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let username = username.to_string();
        let password_hash = password_hash.to_string();
        let now = now.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing = tx
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE username = ?1",
                    [&username],
                    user_from_row,
                )
                .optional()?;
            let user = if let Some(existing) = existing {
                tx.execute(
                    "UPDATE users SET password_hash = ?1, role = 'admin', active = 1, updated_at = ?2 WHERE id = ?3",
                    params![password_hash, now, existing.id],
                )?;
                tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&existing.id])?;
                tx.execute("DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL", [&existing.id])?;
                tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&existing.id])?;
                // Recovery replaces the credential, so tokens issued under the old one end too.
                tx.execute(
                    "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                    params![now, existing.id],
                )?;
                tx.query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&existing.id],
                    user_from_row,
                )?
            } else {
                tx.execute(
                    "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'admin', 1, ?4, ?5)",
                    params![id, username, password_hash, now, now],
                )?;
                tx.query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&id],
                    user_from_row,
                )?
            };
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_totp(
        &self,
        user_id: &str,
    ) -> Result<Option<TotpRecord>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let row = conn
                .query_row(
                    "SELECT secret, confirmed, last_step FROM user_totp WHERE user_id = ?1",
                    [&user_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(row.map(|(secret, confirmed, last_step)| {
                TotpRecord {
                    user_id,
                    secret,
                    confirmed: confirmed != 0,
                    last_step,
                }
            }))
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn store_totp_pending(
        &self,
        user_id: &str,
        secret: &str,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        let secret = secret.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "INSERT INTO user_totp (user_id, secret, confirmed, last_step, created_at)
                 VALUES (?1, ?2, 0, -1, ?3)
                 ON CONFLICT(user_id) DO UPDATE SET secret = excluded.secret, last_step = -1,
                     created_at = excluded.created_at
                 WHERE user_totp.confirmed = 0",
                params![user_id, secret, now],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn confirm_totp(
        &self,
        user_id: &str,
        step: i64,
        recovery_hashes: &[String],
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        let recovery_hashes = recovery_hashes.to_vec();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE user_totp SET confirmed = 1, last_step = ?2
                 WHERE user_id = ?1 AND confirmed = 0",
                params![user_id, step],
            )?;
            if changed == 0 {
                return Ok::<_, Box<dyn Error + Send + Sync>>(false);
            }
            tx.execute(
                "DELETE FROM totp_recovery_codes WHERE user_id = ?1",
                [&user_id],
            )?;
            for hash in &recovery_hashes {
                tx.execute(
                    "INSERT INTO totp_recovery_codes (user_id, code_hash, used_at)
                     VALUES (?1, ?2, NULL)",
                    params![user_id, hash],
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn advance_totp_step(
        &self,
        user_id: &str,
        step: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE user_totp SET last_step = ?2
                 WHERE user_id = ?1 AND confirmed = 1 AND last_step < ?2",
                params![user_id, step],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn use_recovery_code(
        &self,
        user_id: &str,
        code_hash: &str,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        let code_hash = code_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE totp_recovery_codes SET used_at = ?3
                 WHERE user_id = ?1 AND code_hash = ?2 AND used_at IS NULL",
                params![user_id, code_hash, now],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_totp(&self, user_id: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM totp_recovery_codes WHERE user_id = ?1",
                [&user_id],
            )?;
            tx.execute("DELETE FROM user_totp WHERE user_id = ?1", [&user_id])?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn create_login_challenge(
        &self,
        token_hash: &str,
        user_id: &str,
        expires_at: i64,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO login_challenges (token_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
                params![token_hash, user_id, expires_at],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn enqueue_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
    ) -> Result<i64, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let d = delivery.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO webhook_deliveries
                    (webhook, url, event, body, signature, status, attempts, last_error,
                     next_attempt_at, created_at, updated_at, signature_v2, signed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    d.webhook,
                    d.url,
                    d.event,
                    d.body,
                    d.signature,
                    d.status,
                    d.attempts,
                    d.last_error,
                    d.next_attempt_at,
                    d.created_at,
                    d.updated_at,
                    d.signature_v2,
                    d.signed_at
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(conn.last_insert_rowid())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn due_webhook_deliveries(
        &self,
        now: i64,
        limit: i64,
    ) -> Result<Vec<WebhookDelivery>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT id, webhook, url, event, body, signature, status, attempts, last_error,
                        next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at
                   FROM webhook_deliveries
                  WHERE status = 'pending' AND next_attempt_at <= ?1
                  ORDER BY next_attempt_at, id
                  LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(params![now, limit], webhook_delivery_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn save_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let d = delivery.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "UPDATE webhook_deliveries
                    SET status = ?1, attempts = ?2, last_error = ?3,
                        next_attempt_at = ?4, updated_at = ?5
                  WHERE id = ?6",
                params![
                    d.status,
                    d.attempts,
                    d.last_error,
                    d.next_attempt_at,
                    d.updated_at,
                    d.id
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn claim_webhook_delivery(
        &self,
        id: i64,
        expected_next_attempt_at: i64,
        lease_until: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE webhook_deliveries SET next_attempt_at = ?3
                  WHERE id = ?1 AND next_attempt_at = ?2 AND status = 'pending'",
                params![id, expected_next_attempt_at, lease_until],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn recent_webhook_deliveries(
        &self,
        limit: i64,
    ) -> Result<Vec<WebhookDelivery>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT id, webhook, url, event, body, signature, status, attempts, last_error,
                        next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at
                   FROM webhook_deliveries ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![limit], webhook_delivery_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_login_challenge(
        &self,
        token_hash: &str,
        now: i64,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user_id = conn
                .query_row(
                    "SELECT user_id FROM login_challenges WHERE token_hash = ?1 AND expires_at > ?2",
                    params![token_hash, now],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user_id)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_login_challenge(
        &self,
        token_hash: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "DELETE FROM login_challenges WHERE token_hash = ?1",
                [&token_hash],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn create_password_reset(
        &self,
        reset: &PasswordReset,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let reset = reset.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL",
                [&reset.user_id],
            )?;
            tx.execute(
                "INSERT INTO password_resets (token_hash, user_id, expires_at, used_at, created_at)
                 VALUES (?1, ?2, ?3, NULL, ?4)",
                params![
                    reset.token_hash,
                    reset.user_id,
                    reset.expires_at,
                    reset.created_at
                ],
            )?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn consume_password_reset(
        &self,
        token_hash: &str,
        now: i64,
        password_hash: &str,
        updated_at: &str,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        let password_hash = password_hash.to_string();
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, i64, Option<i64>)> = tx
                .query_row(
                    "SELECT user_id, expires_at, used_at FROM password_resets WHERE token_hash = ?1",
                    [&token_hash],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((user_id, expires_at, used_at)) = row else {
                return Ok(None);
            };
            if used_at.is_some() || expires_at <= now {
                return Ok(None);
            }
            tx.execute(
                "UPDATE password_resets SET used_at = ?1 WHERE token_hash = ?2",
                params![now, token_hash],
            )?;
            tx.execute(
                "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
                params![password_hash, updated_at, user_id],
            )?;
            tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&user_id])?;
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&user_id])?;
            // API tokens are credentials too: a reset ends them, not only the sessions.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                params![updated_at, user_id],
            )?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL",
                [&user_id],
            )?;
            tx.commit()?;
            Ok(Some(user_id))
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn create_session(&self, session: &Session) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let session = session.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    session.token_hash,
                    session.user_id,
                    session.csrf_token,
                    session.expires_at,
                    session.created_at,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> Result<Option<(Session, User)>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let found = conn
                .query_row(
                    "SELECT s.token_hash, s.user_id, s.csrf_token, s.expires_at, s.created_at,
                            u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                     FROM sessions s JOIN users u ON u.id = s.user_id
                     WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND u.active = 1",
                    params![token_hash, now],
                    |row| {
                        let role_str: String = row.get(8)?;
                        let role = Role::parse(&role_str).ok_or_else(|| {
                            rusqlite::Error::FromSqlConversionFailure(
                                8,
                                rusqlite::types::Type::Text,
                                format!("unknown role '{role_str}'").into(),
                            )
                        })?;
                        Ok((
                            Session {
                                token_hash: row.get(0)?,
                                user_id: row.get(1)?,
                                csrf_token: row.get(2)?,
                                expires_at: row.get(3)?,
                                created_at: row.get(4)?,
                            },
                            User {
                                email: row.get(12)?,
                                id: row.get(5)?,
                                username: row.get(6)?,
                                password_hash: row.get(7)?,
                                role,
                                active: row.get::<_, i64>(9)? != 0,
                                created_at: row.get(10)?,
                                updated_at: row.get(11)?,
                            },
                        ))
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(found)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_session(&self, token_hash: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [&token_hash])?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_user_sessions(
        &self,
        user_id: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM sessions WHERE user_id = ?1", [&user_id])?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn create_api_token(&self, token: &ApiToken) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token = token.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO api_tokens (id, user_id, name, token_hash, created_at, revoked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    token.id,
                    token.user_id,
                    token.name,
                    token.token_hash,
                    token.created_at,
                    token.revoked_at,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_api_tokens(
        &self,
        user_id: &str,
    ) -> Result<Vec<ApiToken>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT id, user_id, name, token_hash, created_at, revoked_at
                 FROM api_tokens WHERE user_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map([&user_id], |row| {
                Ok(ApiToken {
                    id: row.get(0)?,
                    user_id: row.get(1)?,
                    name: row.get(2)?,
                    token_hash: row.get(3)?,
                    created_at: row.get(4)?,
                    revoked_at: row.get(5)?,
                })
            })?;
            let mut tokens = Vec::new();
            for row in rows {
                tokens.push(row?);
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(tokens)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_user_by_api_token(
        &self,
        token_hash: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                     FROM api_tokens t JOIN users u ON u.id = t.user_id
                     WHERE t.token_hash = ?1 AND t.revoked_at IS NULL AND u.active = 1",
                    [&token_hash],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn revoke_api_token(
        &self,
        id: &str,
        revoked_at: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let revoked_at = revoked_at.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE api_tokens SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
                params![revoked_at, id],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_roles(&self) -> Result<Vec<RoleDefinition>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles
                 ORDER BY is_admin DESC, is_system DESC, name ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(RoleDefinition {
                    slug: row.get(0)?,
                    name: row.get(1)?,
                    description: row.get(2)?,
                    is_system: row.get::<_, i64>(3)? != 0,
                    is_admin: row.get::<_, i64>(4)? != 0,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_role(
        &self,
        slug: &str,
    ) -> Result<Option<RoleDefinition>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let slug = slug.trim().to_ascii_lowercase();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let role = conn
                .query_row(
                    "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                     FROM roles WHERE slug = ?1",
                    [&slug],
                    |row| {
                        Ok(RoleDefinition {
                            slug: row.get(0)?,
                            name: row.get(1)?,
                            description: row.get(2)?,
                            is_system: row.get::<_, i64>(3)? != 0,
                            is_admin: row.get::<_, i64>(4)? != 0,
                            created_at: row.get(5)?,
                            updated_at: row.get(6)?,
                        })
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(role)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn upsert_role(
        &self,
        role: RoleDefinition,
    ) -> Result<RoleDefinition, Box<dyn Error + Send + Sync>> {
        if !Role::is_valid_slug(&role.slug) {
            return Err(Box::new(AuthError::RoleSlugInvalid(role.slug)));
        }
        let conn = Arc::clone(&self.conn);
        let role_clone = role.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(slug) DO UPDATE SET
                   name = excluded.name,
                   description = excluded.description,
                   updated_at = excluded.updated_at",
                params![
                    role_clone.slug,
                    role_clone.name,
                    role_clone.description,
                    i64::from(role_clone.is_system),
                    i64::from(role_clone.is_admin),
                    role_clone.created_at,
                    role_clone.updated_at,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(role_clone)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_role(&self, slug: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let slug = slug.trim().to_ascii_lowercase();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let is_system: Option<i64> = tx
                .query_row(
                    "SELECT is_system FROM roles WHERE slug = ?1",
                    [&slug],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(is_system) = is_system else {
                return Ok::<_, Box<dyn Error + Send + Sync>>(false);
            };
            if is_system != 0 {
                return Err(Box::new(AuthError::SystemRoleImmutable(slug)));
            }
            let assigned: i64 = tx.query_row(
                "SELECT COUNT(*) FROM users WHERE role = ?1",
                [&slug],
                |row| row.get(0),
            )?;
            if assigned > 0 {
                return Err(Box::new(AuthError::RoleInUse(slug)));
            }
            tx.execute("DELETE FROM role_permissions WHERE role_slug = ?1", [&slug])?;
            let deleted = tx.execute("DELETE FROM roles WHERE slug = ?1", [&slug])?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_role_permissions(
        &self,
        role_slug: &str,
    ) -> Result<Vec<RolePermission>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let role_slug = role_slug.trim().to_ascii_lowercase();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 WHERE role_slug = ?1
                 ORDER BY record_type ASC",
            )?;
            let rows = stmt.query_map([&role_slug], |row| {
                let rules_json: String = row.get(9)?;
                // A stored rule set that does not parse must refuse the role, not drop its
                // field rules: dropped rules would expose hidden fields.
                let field_rules: BTreeMap<String, FieldAccess> = serde_json::from_str(&rules_json)
                    .map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(error))
                    })?;
                Ok(RolePermission {
                    role_slug: row.get(0)?,
                    record_type: row.get(1)?,
                    create_scope: AccessScope::parse(&row.get::<_, String>(2)?).unwrap_or_default(),
                    read_scope: AccessScope::parse(&row.get::<_, String>(3)?).unwrap_or_default(),
                    update_scope: AccessScope::parse(&row.get::<_, String>(4)?).unwrap_or_default(),
                    delete_scope: AccessScope::parse(&row.get::<_, String>(5)?).unwrap_or_default(),
                    publish_scope: AccessScope::parse(&row.get::<_, String>(6)?).unwrap_or_default(),
                    approve_scope: AccessScope::parse(&row.get::<_, String>(7)?).unwrap_or_default(),
                    request_review_scope: AccessScope::parse(&row.get::<_, String>(8)?).unwrap_or_default(),
                    field_rules,
                })
            })?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> Result<Option<RolePermission>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let record_type = record_type.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let perm = conn
                .query_row(
                    "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                     FROM role_permissions
                     WHERE role_slug = ?1 AND record_type = ?2",
                    params![role_slug, record_type],
                    |row| {
                        let rules_json: String = row.get(9)?;
                        let field_rules: BTreeMap<String, FieldAccess> =
                            serde_json::from_str(&rules_json)
                                .map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(error))
                    })?;
                        Ok(RolePermission {
                            role_slug: row.get(0)?,
                            record_type: row.get(1)?,
                            create_scope: AccessScope::parse(&row.get::<_, String>(2)?)
                                .unwrap_or_default(),
                            read_scope: AccessScope::parse(&row.get::<_, String>(3)?)
                                .unwrap_or_default(),
                            update_scope: AccessScope::parse(&row.get::<_, String>(4)?)
                                .unwrap_or_default(),
                            delete_scope: AccessScope::parse(&row.get::<_, String>(5)?)
                                .unwrap_or_default(),
                            publish_scope: AccessScope::parse(&row.get::<_, String>(6)?)
                                .unwrap_or_default(),
                            approve_scope: AccessScope::parse(&row.get::<_, String>(7)?)
                                .unwrap_or_default(),
                            request_review_scope: AccessScope::parse(&row.get::<_, String>(8)?)
                                .unwrap_or_default(),
                            field_rules,
                        })
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(perm)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> Result<RolePermission, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let perm_clone = permission.clone();
        let rules_json = serde_json::to_string(&permission.field_rules)?;
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO role_permissions
                    (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(role_slug, record_type) DO UPDATE SET
                    create_scope = excluded.create_scope,
                    read_scope = excluded.read_scope,
                    update_scope = excluded.update_scope,
                    delete_scope = excluded.delete_scope,
                    publish_scope = excluded.publish_scope,
                    approve_scope = excluded.approve_scope,
                    request_review_scope = excluded.request_review_scope,
                    field_rules = excluded.field_rules",
                params![
                    perm_clone.role_slug,
                    perm_clone.record_type,
                    perm_clone.create_scope.as_str(),
                    perm_clone.read_scope.as_str(),
                    perm_clone.update_scope.as_str(),
                    perm_clone.delete_scope.as_str(),
                    perm_clone.publish_scope.as_str(),
                    perm_clone.approve_scope.as_str(),
                    perm_clone.request_review_scope.as_str(),
                    rules_json,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(perm_clone)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let record_type = record_type.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let deleted = conn.execute(
                "DELETE FROM role_permissions WHERE role_slug = ?1 AND record_type = ?2",
                params![role_slug, record_type],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn export_roles_snapshot(
        &self,
    ) -> Result<Vec<(RoleDefinition, Vec<RolePermission>)>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let roles: Vec<RoleDefinition> = {
                let mut stmt = tx.prepare(
                    "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                     FROM roles
                     ORDER BY slug ASC",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok(RoleDefinition {
                        slug: row.get(0)?,
                        name: row.get(1)?,
                        description: row.get(2)?,
                        is_system: row.get::<_, i64>(3)? != 0,
                        is_admin: row.get::<_, i64>(4)? != 0,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let all_perms: Vec<RolePermission> = {
                let mut stmt = tx.prepare(
                    "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                     FROM role_permissions
                     ORDER BY role_slug ASC, record_type ASC",
                )?;
                let rows = stmt.query_map([], |row| {
                    let rules_json: String = row.get(9)?;
                    let field_rules: BTreeMap<String, FieldAccess> =
                        serde_json::from_str(&rules_json).map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                9,
                                rusqlite::types::Type::Text,
                                Box::new(error),
                            )
                        })?;
                    Ok(RolePermission {
                        role_slug: row.get(0)?,
                        record_type: row.get(1)?,
                        create_scope: AccessScope::parse(&row.get::<_, String>(2)?)
                            .unwrap_or_default(),
                        read_scope: AccessScope::parse(&row.get::<_, String>(3)?)
                            .unwrap_or_default(),
                        update_scope: AccessScope::parse(&row.get::<_, String>(4)?)
                            .unwrap_or_default(),
                        delete_scope: AccessScope::parse(&row.get::<_, String>(5)?)
                            .unwrap_or_default(),
                        publish_scope: AccessScope::parse(&row.get::<_, String>(6)?)
                            .unwrap_or_default(),
                        approve_scope: AccessScope::parse(&row.get::<_, String>(7)?)
                            .unwrap_or_default(),
                        request_review_scope: AccessScope::parse(&row.get::<_, String>(8)?)
                            .unwrap_or_default(),
                        field_rules,
                    })
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let mut by_role: HashMap<String, Vec<RolePermission>> = HashMap::new();
            for perm in all_perms {
                by_role.entry(perm.role_slug.clone()).or_default().push(perm);
            }
            let out = roles
                .into_iter()
                .map(|role| {
                    let perms = by_role.remove(&role.slug).unwrap_or_default();
                    (role, perms)
                })
                .collect();
            Ok::<_, Box<dyn Error + Send + Sync>>(out)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn apply_roles_bundle(
        &self,
        roles: &[RoleDefinition],
        permissions: &[RolePermission],
        prune_permissions: &[(String, String)],
        prune_roles: &[String],
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        let roles = roles.to_vec();
        let permissions = permissions.to_vec();
        let prune_permissions = prune_permissions.to_vec();
        let prune_roles = prune_roles.to_vec();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for role in &roles {
                let slug = role.slug.trim().to_ascii_lowercase();
                let existing_system: Option<i64> = tx
                    .query_row(
                        "SELECT is_system FROM roles WHERE slug = ?1",
                        [&slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                if existing_system.is_some_and(|v| v != 0) || role.is_system || role.is_admin {
                    return Err(Box::new(AuthError::SystemRoleImmutable(slug))
                        as Box<dyn Error + Send + Sync>);
                }
                tx.execute(
                    "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 0, 0, ?4, ?5)
                     ON CONFLICT(slug) DO UPDATE SET
                        name = excluded.name,
                        description = excluded.description,
                        updated_at = excluded.updated_at",
                    params![&slug, &role.name, &role.description, &role.created_at, &role.updated_at],
                )?;
            }
            for perm in &permissions {
                let role_slug = perm.role_slug.trim().to_ascii_lowercase();
                let role_row: Option<i64> = tx
                    .query_row(
                        "SELECT is_system FROM roles WHERE slug = ?1",
                        [&role_slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                match role_row {
                    None => {
                        return Err(format!(
                            "cannot grant permission on missing role '{role_slug}'"
                        )
                        .into());
                    }
                    Some(v) if v != 0 => {
                        return Err(Box::new(AuthError::SystemRoleImmutable(role_slug)));
                    }
                    Some(_) => {}
                }
                let rules_json = serde_json::to_string(&perm.field_rules)?;
                tx.execute(
                    "INSERT INTO role_permissions
                        (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(role_slug, record_type) DO UPDATE SET
                        create_scope = excluded.create_scope,
                        read_scope = excluded.read_scope,
                        update_scope = excluded.update_scope,
                        delete_scope = excluded.delete_scope,
                        publish_scope = excluded.publish_scope,
                        approve_scope = excluded.approve_scope,
                        request_review_scope = excluded.request_review_scope,
                        field_rules = excluded.field_rules",
                    params![
                        &role_slug,
                        &perm.record_type,
                        perm.create_scope.as_str(),
                        perm.read_scope.as_str(),
                        perm.update_scope.as_str(),
                        perm.delete_scope.as_str(),
                        perm.publish_scope.as_str(),
                        perm.approve_scope.as_str(),
                        perm.request_review_scope.as_str(),
                        &rules_json,
                    ],
                )?;
            }
            for (role_slug, record_type) in &prune_permissions {
                let role_slug = role_slug.trim().to_ascii_lowercase();
                let is_system: Option<i64> = tx
                    .query_row(
                        "SELECT is_system FROM roles WHERE slug = ?1",
                        [&role_slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                if is_system.is_some_and(|v| v != 0) {
                    return Err(Box::new(AuthError::SystemRoleImmutable(role_slug)));
                }
                tx.execute(
                    "DELETE FROM role_permissions WHERE role_slug = ?1 AND record_type = ?2",
                    params![&role_slug, record_type],
                )?;
            }
            for slug in &prune_roles {
                let slug = slug.trim().to_ascii_lowercase();
                let is_system: Option<i64> = tx
                    .query_row(
                        "SELECT is_system FROM roles WHERE slug = ?1",
                        [&slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                let Some(is_system) = is_system else {
                    continue;
                };
                if is_system != 0 {
                    return Err(Box::new(AuthError::SystemRoleImmutable(slug)));
                }
                let assigned: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM users WHERE role = ?1",
                    [&slug],
                    |row| row.get(0),
                )?;
                if assigned > 0 {
                    return Err(Box::new(AuthError::RoleInUse(slug)));
                }
                tx.execute("DELETE FROM role_permissions WHERE role_slug = ?1", [&slug])?;
                tx.execute("DELETE FROM roles WHERE slug = ?1", [&slug])?;
            }
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_translations(
        &self,
        record_id: &str,
    ) -> Result<Vec<RecordTranslation>, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                 FROM record_translations
                 WHERE record_id = ?1
                 ORDER BY locale",
            )?;
            let mut rows = stmt.query([&record_id])?;
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                items.push(translation_from_row(row)?);
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(items)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> Result<Option<RecordTranslation>, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let locale = locale.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let item = conn
                .query_row(
                    "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                     FROM record_translations
                     WHERE record_id = ?1 AND locale = ?2",
                    params![&record_id, &locale],
                    translation_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(item)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn upsert_translation(
        &self,
        record_id: &str,
        locale: &str,
        data: &Value,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
    ) -> Result<RecordTranslation, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let locale = locale.to_string();
        let data_json = serde_json::to_string(data)?;
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // A trashed record is not editable: its translations stay as they were in the trash.
            let exists: bool = transaction
                .query_row(
                    "SELECT 1 FROM records WHERE id = ?1 AND deleted_at IS NULL",
                    [&record_id],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if !exists {
                return Err(format!("Record {record_id} not found").into());
            }
            check_relation_targets(&transaction, references)?;
            transaction.execute(
                "INSERT INTO record_translations (record_id, locale, data, revision, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4)
                 ON CONFLICT(record_id, locale) DO UPDATE SET
                   data = excluded.data,
                   revision = record_translations.revision + 1,
                   updated_at = excluded.updated_at",
                params![&record_id, &locale, &data_json, &now],
            )?;
            if let Some(claims) = &claims {
                write_slug_claims(&transaction, &record_id, "translation", Some(&locale), "draft", claims)?;
            }
            let translation = transaction.query_row(
                "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                 FROM record_translations
                 WHERE record_id = ?1 AND locale = ?2",
                params![&record_id, &locale],
                translation_from_row,
            )?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(translation)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn publish_translation(
        &self,
        record_id: &str,
        locale: &str,
        references: Vec<RelationReference>,
        expected_revision: Option<i64>,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let locale = locale.to_string();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            check_relation_targets(&transaction, references)?;
            let affected = transaction.execute(
                "UPDATE record_translations
                 SET published_revision = revision,
                     published_data = data,
                     updated_at = ?3
                 WHERE record_id = ?1 AND locale = ?2
                   AND (?4 IS NULL OR revision = ?4)
                   AND EXISTS (SELECT 1 FROM records r
                               WHERE r.id = record_translations.record_id AND r.deleted_at IS NULL)",
                params![&record_id, &locale, &now, expected_revision],
            )?;
            if affected > 0 {
                copy_translation_claims(&transaction, &record_id, &locale)?;
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(affected > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn unpublish_translation(
        &self,
        record_id: &str,
        locale: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let locale = locale.to_string();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let affected = transaction.execute(
                "UPDATE record_translations
                 SET published_revision = NULL,
                     published_data = NULL,
                     updated_at = ?3
                 WHERE record_id = ?1 AND locale = ?2 AND published_revision IS NOT NULL
                   AND EXISTS (SELECT 1 FROM records r
                               WHERE r.id = record_translations.record_id AND r.deleted_at IS NULL)",
                params![&record_id, &locale, &now],
            )?;
            if affected > 0 {
                transaction.execute(
                    "DELETE FROM slug_claims
                     WHERE record_id = ?1 AND scope = 'translation' AND locale = ?2 AND source = 'published'",
                    params![&record_id, &locale],
                )?;
                for delivery in &outbox {
                    insert_webhook_delivery(&transaction, delivery)?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(affected > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let locale = locale.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // A trashed record keeps its translations and their claims for a restore.
            let affected = transaction.execute(
                "DELETE FROM record_translations
                 WHERE record_id = ?1 AND locale = ?2
                   AND EXISTS (SELECT 1 FROM records r
                               WHERE r.id = record_translations.record_id AND r.deleted_at IS NULL)",
                params![&record_id, &locale],
            )?;
            if affected > 0 {
                transaction.execute(
                    "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'translation' AND locale = ?2",
                    params![&record_id, &locale],
                )?;
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(affected > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_revisions(
        &self,
        record_id: &str,
    ) -> Result<Vec<RecordRevision>, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT record_id, revision, data, created_at
                 FROM record_revisions
                 WHERE record_id = ?1
                 ORDER BY revision DESC",
            )?;
            let mut rows = stmt.query([&record_id])?;
            let mut revisions = Vec::new();
            while let Some(row) = rows.next()? {
                revisions.push(revision_from_row(row)?);
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(revisions)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_revision(
        &self,
        record_id: &str,
        revision: i64,
    ) -> Result<Option<RecordRevision>, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let item = conn
                .query_row(
                    "SELECT record_id, revision, data, created_at
                     FROM record_revisions
                     WHERE record_id = ?1 AND revision = ?2",
                    params![&record_id, revision],
                    revision_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(item)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn append_audit_event(
        &self,
        event: &AuditEvent,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let event = event.clone();
        let details_json = serde_json::to_string(&event.details)?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO audit_events (id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &event.id,
                    &event.timestamp,
                    &event.actor_id,
                    &event.actor_username,
                    &event.action,
                    &event.resource_type,
                    &event.resource_id,
                    &details_json,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AuditEvent>, Box<dyn Error + Send + Sync>> {
        let limit = i64::try_from(limit).unwrap_or(100);
        let offset = i64::try_from(offset).unwrap_or(0);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details
                 FROM audit_events
                 ORDER BY timestamp DESC, id DESC
                 LIMIT ?1 OFFSET ?2",
            )?;
            let mut rows = stmt.query(params![limit, offset])?;
            let mut events = Vec::new();
            while let Some(row) = rows.next()? {
                let details_str: String = row.get(7)?;
                let details: Value = serde_json::from_str(&details_str).unwrap_or(Value::Null);
                events.push(AuditEvent {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    actor_id: row.get(2)?,
                    actor_username: row.get(3)?,
                    action: row.get(4)?,
                    resource_type: row.get(5)?,
                    resource_id: row.get(6)?,
                    details,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(events)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn upsert_search_document(
        &self,
        id: &str,
        record_type: &str,
        scope: crate::SearchScope,
        locale: &str,
        title: &str,
        body: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let record_type = record_type.to_string();
        let scope = scope.as_str().to_string();
        let locale = locale.to_string();
        let title = title.to_string();
        let body = body.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "DELETE FROM records_fts WHERE record_id = ?1 AND scope = ?2 AND locale = ?3",
                params![&id, &scope, &locale],
            )?;
            conn.execute(
                "INSERT INTO records_fts (record_id, record_type, scope, locale, title, body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![&id, &record_type, &scope, &locale, &title, &body],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_search_document(
        &self,
        id: &str,
        scope: Option<crate::SearchScope>,
        locale: Option<&str>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let scope = scope.map(|s| s.as_str().to_string());
        let locale = locale.map(str::to_string);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            match (scope, locale) {
                (Some(scope), Some(locale)) => {
                    conn.execute(
                        "DELETE FROM records_fts WHERE record_id = ?1 AND scope = ?2 AND locale = ?3",
                        params![&id, &scope, &locale],
                    )?;
                }
                (Some(scope), None) => {
                    conn.execute(
                        "DELETE FROM records_fts WHERE record_id = ?1 AND scope = ?2",
                        params![&id, &scope],
                    )?;
                }
                (None, Some(locale)) => {
                    conn.execute(
                        "DELETE FROM records_fts WHERE record_id = ?1 AND locale = ?2",
                        params![&id, &locale],
                    )?;
                }
                (None, None) => {
                    conn.execute("DELETE FROM records_fts WHERE record_id = ?1", params![&id])?;
                }
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn search_documents(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: crate::SearchScope,
        prefix: bool,
        limit: usize,
    ) -> Result<Vec<crate::SearchHit>, Box<dyn Error + Send + Sync>> {
        let Some(match_expr) = crate::fts5_match_query(query, prefix) else {
            return Ok(Vec::new());
        };
        let record_type = record_type.map(str::to_string);
        let locale = locale.map(str::to_string);
        let scope = scope.as_str().to_string();
        let limit = i64::try_from(limit.clamp(1, 50)).unwrap_or(20);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            // BM25 returns negative values (more negative = better match); negate so higher = better.
            let mut sql = String::from(
                "SELECT record_id, record_type, locale,
                        -bm25(records_fts, 0.0, 0.0, 0.0, 0.0, 4.0, 1.0) AS rank,
                        snippet(records_fts, 5, '', '', '…', 18) AS snippet
                 FROM records_fts
                 WHERE records_fts MATCH ?1 AND scope = ?2",
            );
            let mut bound: Vec<rusqlite::types::Value> = vec![
                rusqlite::types::Value::Text(match_expr),
                rusqlite::types::Value::Text(scope),
            ];
            if let Some(rt) = record_type {
                bound.push(rusqlite::types::Value::Text(rt));
                sql.push_str(&format!(" AND record_type = ?{}", bound.len()));
            }
            if let Some(loc) = locale {
                bound.push(rusqlite::types::Value::Text(loc));
                sql.push_str(&format!(" AND (locale = ?{} OR locale = '')", bound.len()));
            }
            bound.push(rusqlite::types::Value::Integer(limit));
            sql.push_str(&format!(" ORDER BY rank DESC LIMIT ?{}", bound.len()));

            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(bound))?;
            let mut hits = Vec::new();
            while let Some(row) = rows.next()? {
                let loc: String = row.get(2)?;
                let snippet: String = row.get(4)?;
                hits.push(crate::SearchHit {
                    id: row.get(0)?,
                    record_type: row.get(1)?,
                    locale: (!loc.is_empty()).then_some(loc),
                    rank: row.get(3)?,
                    snippet: (!snippet.trim().is_empty()).then_some(snippet),
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(hits)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn create_form_submission(
        &self,
        submission: &crate::FormSubmission,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let submission = submission.clone();
        let data = serde_json::to_string(&submission.data)?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "INSERT INTO form_submissions (id, form_key, data, status, submitted_at, ip_hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &submission.id,
                    &submission.form_key,
                    &data,
                    &submission.status,
                    &submission.submitted_at,
                    &submission.ip_hash,
                ],
            )?;
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery)?;
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<crate::FormSubmission>, Box<dyn Error + Send + Sync>> {
        let form_key = form_key.to_string();
        let status = status.map(str::to_string);
        let limit = i64::try_from(limit).unwrap_or(50);
        let offset = i64::try_from(offset).unwrap_or(0);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut items = Vec::new();
            if let Some(status) = status {
                let mut stmt = conn.prepare(
                    "SELECT id, form_key, data, status, submitted_at, ip_hash
                     FROM form_submissions
                     WHERE form_key = ?1 AND status = ?2
                     ORDER BY submitted_at DESC, id DESC
                     LIMIT ?3 OFFSET ?4",
                )?;
                let mut rows = stmt.query(params![&form_key, &status, limit, offset])?;
                while let Some(row) = rows.next()? {
                    let raw: String = row.get(2)?;
                    let data = serde_json::from_str(&raw).unwrap_or(Value::Null);
                    items.push(crate::FormSubmission {
                        id: row.get(0)?,
                        form_key: row.get(1)?,
                        data,
                        status: row.get(3)?,
                        submitted_at: row.get(4)?,
                        ip_hash: row.get(5)?,
                    });
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, form_key, data, status, submitted_at, ip_hash
                     FROM form_submissions
                     WHERE form_key = ?1
                     ORDER BY submitted_at DESC, id DESC
                     LIMIT ?2 OFFSET ?3",
                )?;
                let mut rows = stmt.query(params![&form_key, limit, offset])?;
                while let Some(row) = rows.next()? {
                    let raw: String = row.get(2)?;
                    let data = serde_json::from_str(&raw).unwrap_or(Value::Null);
                    items.push(crate::FormSubmission {
                        id: row.get(0)?,
                        form_key: row.get(1)?,
                        data,
                        status: row.get(3)?,
                        submitted_at: row.get(4)?,
                        ip_hash: row.get(5)?,
                    });
                }
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(items)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn count_form_submissions(
        &self,
        form_key: &str,
    ) -> Result<(usize, usize), Box<dyn Error + Send + Sync>> {
        let form_key = form_key.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let (total, unread): (i64, i64) = conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN status = 'unread' THEN 1 ELSE 0 END), 0)
                 FROM form_submissions
                 WHERE form_key = ?1",
                params![&form_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>((
                usize::try_from(total).unwrap_or(0),
                usize::try_from(unread).unwrap_or(0),
            ))
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn set_form_submission_status(
        &self,
        form_key: &str,
        id: &str,
        status: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let form_key = form_key.to_string();
        let id = id.to_string();
        let status = status.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let updated = conn.execute(
                "UPDATE form_submissions SET status = ?1 WHERE id = ?2 AND form_key = ?3",
                params![&status, &id, &form_key],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(updated > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn delete_form_submission(
        &self,
        form_key: &str,
        id: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let form_key = form_key.to_string();
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "DELETE FROM webhook_deliveries WHERE subject = ?1",
                params![&id],
            )?;
            let deleted = transaction.execute(
                "DELETE FROM form_submissions WHERE id = ?1 AND form_key = ?2",
                params![&id, &form_key],
            )?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn purge_webhook_deliveries(
        &self,
        updated_before: i64,
    ) -> Result<usize, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let deleted = conn.execute(
                "DELETE FROM webhook_deliveries
                 WHERE status IN ('delivered', 'failed') AND updated_at < ?1",
                params![updated_before],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_applied_migrations(
        &self,
    ) -> Result<Vec<AppliedMigration>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT id, checksum, applied_at FROM schema_migrations ORDER BY id ASC",
            )?;
            let mut rows = stmt.query([])?;
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                items.push(AppliedMigration {
                    id: row.get(0)?,
                    checksum: row.get(1)?,
                    applied_at: row.get(2)?,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(items)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn record_migration(
        &self,
        migration: &AppliedMigration,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let migration = migration.clone();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO schema_migrations (id, checksum, applied_at) VALUES (?1, ?2, ?3)",
                params![&migration.id, &migration.checksum, &migration.applied_at],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn rewrite_record_snapshots(
        &self,
        id: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
        draft_references: &[RelationReference],
        published_references: &[RelationReference],
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let draft_json = serde_json::to_string(draft)?;
        let published_json = published.map(serde_json::to_string).transpose()?;
        let now = Self::now()?;
        let draft_references = draft_references.to_vec();
        let published_references = published_references.to_vec();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let written = rewrite_record_in(
                &transaction,
                &id,
                expected_revision,
                None,
                (draft_json.as_str(), draft_references.as_slice()),
                published_json
                    .as_deref()
                    .map(|json| (json, published_references.as_slice())),
                &now,
            )?;
            if written {
                transaction.commit()?;
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(written)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn rewrite_translation_snapshots(
        &self,
        record_id: &str,
        locale: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let record_id = record_id.to_string();
        let locale = locale.to_string();
        let draft_json = serde_json::to_string(draft)?;
        let published_json = published.map(serde_json::to_string).transpose()?;
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let written = rewrite_translation_in(
                &transaction,
                &record_id,
                &locale,
                expected_revision,
                None,
                &draft_json,
                published_json.as_deref(),
                &now,
                true,
            )?;
            if written {
                transaction.commit()?;
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(written)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn apply_migration(
        &self,
        migration: &AppliedMigration,
        rewrites: &[MigrationRewrite],
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let migration = migration.clone();
        let rewrites = rewrites.to_vec();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut bumped_records: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut pending_claims: Vec<(
                String,
                &'static str,
                Option<String>,
                Vec<SlugClaim>,
                Vec<SlugClaim>,
            )> = Vec::new();
            for rewrite in &rewrites {
                let written = match rewrite {
                    MigrationRewrite::TypeCount {
                        record_type,
                        expected,
                    } => {
                        let count: i64 = transaction.query_row(
                            "SELECT COUNT(*) FROM records WHERE type = ?1",
                            params![record_type],
                            |row| row.get(0),
                        )?;
                        count == *expected
                    }
                    MigrationRewrite::Translation {
                        record_id,
                        locale,
                        expected_revision,
                        expected_published,
                        draft,
                        published,
                        draft_claims,
                        published_claims,
                    } => {
                        let bump_record = bumped_records.insert(record_id.clone());
                        let ok = rewrite_translation_in(
                            &transaction,
                            record_id,
                            locale,
                            *expected_revision,
                            Some(*expected_published),
                            &serde_json::to_string(draft)?,
                            published
                                .as_ref()
                                .map(serde_json::to_string)
                                .transpose()?
                                .as_deref(),
                            &now,
                            bump_record,
                        )?;
                        if ok {
                            pending_claims.push((
                                record_id.clone(),
                                "translation",
                                Some(locale.clone()),
                                draft_claims.clone(),
                                published_claims.clone(),
                            ));
                        }
                        ok
                    }
                    MigrationRewrite::Record {
                        id,
                        expected_revision,
                        expected_published,
                        draft,
                        published,
                        draft_references,
                        published_references,
                        draft_claims,
                        published_claims,
                    } => {
                        let ok = rewrite_record_in(
                            &transaction,
                            id,
                            *expected_revision,
                            Some(*expected_published),
                            (
                                serde_json::to_string(draft)?.as_str(),
                                draft_references.as_slice(),
                            ),
                            published
                                .as_ref()
                                .map(serde_json::to_string)
                                .transpose()?
                                .as_deref()
                                .map(|json| (json, published_references.as_slice())),
                            &now,
                        )?;
                        if ok {
                            bumped_records.insert(id.clone());
                            pending_claims.push((
                                id.clone(),
                                "record",
                                None,
                                draft_claims.clone(),
                                published_claims.clone(),
                            ));
                        }
                        ok
                    }
                    MigrationRewrite::ReplaceSearch { record_id, entries } => {
                        transaction.execute(
                            "DELETE FROM records_fts WHERE record_id = ?1",
                            params![record_id],
                        )?;
                        for entry in entries {
                            transaction.execute(
                                "INSERT INTO records_fts (record_id, record_type, scope, locale, title, body)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                                params![
                                    &entry.record_id,
                                    &entry.record_type,
                                    entry.scope.as_str(),
                                    &entry.locale,
                                    &entry.title,
                                    &entry.body,
                                ],
                            )?;
                        }
                        true
                    }
                };
                if !written {
                    // Dropping the transaction rolls back the rewrites already made.
                    return Ok::<_, Box<dyn Error + Send + Sync>>(false);
                }
            }
            for (record_id, scope, locale, draft_claims, published_claims) in &pending_claims {
                write_slug_claims(
                    &transaction,
                    record_id,
                    scope,
                    locale.as_deref(),
                    "draft",
                    draft_claims,
                )?;
                write_slug_claims(
                    &transaction,
                    record_id,
                    scope,
                    locale.as_deref(),
                    "published",
                    published_claims,
                )?;
            }
            transaction.execute(
                "INSERT INTO schema_migrations (id, checksum, applied_at) VALUES (?1, ?2, ?3)",
                params![&migration.id, &migration.checksum, &migration.applied_at],
            )?;
            transaction.commit()?;
            Ok(true)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn acquire_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let owner = owner.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT value FROM schema_metadata WHERE key = 'migration_lock'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(raw) = existing {
                if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                    let held_until = parsed
                        .get("expires_at")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let holder = parsed.get("owner").and_then(Value::as_str).unwrap_or("");
                    if held_until > now && holder != owner {
                        return Ok::<_, Box<dyn Error + Send + Sync>>(false);
                    }
                }
            }
            let payload = serde_json::json!({
                "owner": owner,
                "expires_at": expires_at,
            })
            .to_string();
            transaction.execute(
                "INSERT INTO schema_metadata (key, value) VALUES ('migration_lock', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![&payload],
            )?;
            transaction.commit()?;
            Ok(true)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn release_migration_lock(
        &self,
        owner: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let owner = owner.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT value FROM schema_metadata WHERE key = 'migration_lock'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(raw) = existing {
                let matches = serde_json::from_str::<Value>(&raw)
                    .ok()
                    .and_then(|v| v.get("owner").and_then(Value::as_str).map(|h| h == owner))
                    .unwrap_or(false);
                if matches {
                    transaction.execute(
                        "DELETE FROM schema_metadata WHERE key = 'migration_lock'",
                        [],
                    )?;
                }
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn apply_content_bundle(
        &self,
        records: &[crate::ImportBundleRecord],
        prune_ids: &[String],
    ) -> Result<crate::ImportBundleOutcome, Box<dyn Error + Send + Sync>> {
        let records = records.to_vec();
        let prune_ids = prune_ids.to_vec();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut outcome = crate::ImportBundleOutcome::default();
            let mut all_references: Vec<RelationReference> = Vec::new();
            let mut pending_claims: Vec<(
                String,
                &'static str,
                Option<String>,
                Vec<SlugClaim>,
                Vec<SlugClaim>,
            )> = Vec::new();

            for item in &records {
                let existing: Option<(String, i64, Option<String>, Option<String>)> = tx
                    .query_row(
                        "SELECT type, revision, first_published_at, deleted_at FROM records WHERE id = ?1",
                        params![&item.id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )
                    .optional()?;
                let (record_id, base_revision, existing_first_pub) = match existing {
                    Some((_, _, _, Some(_))) => {
                        return Err(format!(
                            "import record id '{}' is held by a trashed record; restore or purge it first",
                            item.id
                        )
                        .into());
                    }
                    Some((existing_type, rev, first_pub, None)) => {
                        if existing_type != item.record_type {
                            return Err(format!(
                                "record '{}' is a '{}' here but the import declares '{}'",
                                item.id, existing_type, item.record_type
                            )
                            .into());
                        }
                        (item.id.clone(), Some(rev), first_pub)
                    }
                    None => {
                        if item.singleton {
                            let existing_singleton: Option<(String, i64, Option<String>)> = tx
                                .query_row(
                                    "SELECT id, revision, first_published_at FROM records
                                     WHERE type = ?1 AND deleted_at IS NULL LIMIT 1",
                                    params![&item.record_type],
                                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                                )
                                .optional()?;
                            if let Some((sid, srev, sfirst)) = existing_singleton {
                                (sid, Some(srev), sfirst)
                            } else {
                                (item.id.clone(), None, None)
                            }
                        } else {
                            (item.id.clone(), None, None)
                        }
                    }
                };

                let draft_json = serde_json::to_string(&item.draft_data)?;
                let distinct_pub_json = if item.published {
                    item.published_data
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?
                } else {
                    None
                };

                let (final_rev, pub_rev): (i64, Option<i64>) = match (base_revision, item.published, &distinct_pub_json) {
                    (None, true, Some(_)) => (2, Some(1)),
                    (None, true, None) => (1, Some(1)),
                    (None, false, _) => (1, None),
                    (Some(rev), true, Some(_)) => (rev + 2, Some(rev + 1)),
                    (Some(rev), true, None) => (rev + 1, Some(rev + 1)),
                    (Some(rev), false, _) => (rev + 1, None),
                };
                let first_pub = if item.published {
                    Some(existing_first_pub.unwrap_or_else(|| now.clone()))
                } else {
                    existing_first_pub
                };
                let last_pub = if item.published { Some(now.clone()) } else { None };

                if base_revision.is_none() {
                    tx.execute(
                        "INSERT INTO records
                            (id, type, data, created_at, updated_at, locale, base_id, revision, published_revision, first_published_at, last_published_at, created_by)
                         VALUES (?1, ?2, ?3, ?4, ?4, ?5, NULL, ?6, ?7, ?8, ?9, NULL)",
                        params![
                            &record_id,
                            &item.record_type,
                            &draft_json,
                            &now,
                            &item.locale,
                            final_rev,
                            pub_rev,
                            &first_pub,
                            &last_pub,
                        ],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE records
                         SET data = ?1, updated_at = ?2, locale = COALESCE(?3, locale),
                             revision = ?4, published_revision = ?5,
                             first_published_at = COALESCE(?6, first_published_at),
                             last_published_at = CASE WHEN ?7 IS NOT NULL THEN ?7 ELSE last_published_at END
                         WHERE id = ?8",
                        params![
                            &draft_json,
                            &now,
                            &item.locale,
                            final_rev,
                            pub_rev,
                            &first_pub,
                            &last_pub,
                            &record_id,
                        ],
                    )?;
                }

                if let (Some(p_rev), Some(p_json)) = (pub_rev, &distinct_pub_json) {
                    tx.execute(
                        "INSERT INTO record_revisions (record_id, revision, data, created_at)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![&record_id, p_rev, p_json, &now],
                    )?;
                    write_revision_references(&tx, &record_id, p_rev, &item.published_references)?;
                    all_references.extend(item.published_references.iter().cloned());
                }
                tx.execute(
                    "INSERT INTO record_revisions (record_id, revision, data, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![&record_id, final_rev, &draft_json, &now],
                )?;
                write_revision_references(&tx, &record_id, final_rev, &item.draft_references)?;
                all_references.extend(item.draft_references.iter().cloned());

                // Clear record-scoped claims now; new claims are written after all records & prunes.
                tx.execute(
                    "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'record'",
                    params![&record_id],
                )?;
                pending_claims.push((
                    record_id.clone(),
                    "record",
                    None,
                    item.draft_claims.clone(),
                    if item.published {
                        item.published_claims.clone()
                    } else {
                        Vec::new()
                    },
                ));

                for tr in &item.translations {
                    let tr_draft_json = serde_json::to_string(&tr.draft_data)?;
                    let tr_pub_json = if tr.published {
                        Some(match &tr.published_data {
                            Some(val) => serde_json::to_string(val)?,
                            None => tr_draft_json.clone(),
                        })
                    } else {
                        None
                    };
                    let existing_tr_rev: Option<i64> = tx
                        .query_row(
                            "SELECT revision FROM record_translations WHERE record_id = ?1 AND locale = ?2",
                            params![&record_id, &tr.locale],
                            |row| row.get(0),
                        )
                        .optional()?;
                    let next_tr_rev = existing_tr_rev.map_or(1, |r| r + 1);
                    let tr_pub_rev = tr.published.then_some(next_tr_rev);
                    tx.execute(
                        "INSERT INTO record_translations
                            (record_id, locale, data, revision, published_revision, published_data, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT(record_id, locale) DO UPDATE SET
                            data = excluded.data,
                            revision = excluded.revision,
                            published_revision = excluded.published_revision,
                            published_data = excluded.published_data,
                            updated_at = excluded.updated_at",
                        params![
                            &record_id,
                            &tr.locale,
                            &tr_draft_json,
                            next_tr_rev,
                            tr_pub_rev,
                            &tr_pub_json,
                            &now,
                        ],
                    )?;
                    tx.execute(
                        "DELETE FROM slug_claims WHERE record_id = ?1 AND scope = 'translation' AND locale = ?2",
                        params![&record_id, &tr.locale],
                    )?;
                    pending_claims.push((
                        record_id.clone(),
                        "translation",
                        Some(tr.locale.clone()),
                        tr.draft_claims.clone(),
                        if tr.published {
                            tr.published_claims.clone()
                        } else {
                            Vec::new()
                        },
                    ));
                    outcome.translations_written += 1;
                }

                outcome.records_written += 1;
                if item.published {
                    outcome.records_published += 1;
                }
            }

            for prune_id in &prune_ids {
                let changed = tx.execute(
                    &format!(
                        "UPDATE records SET deleted_at = ?2, deleted_by = NULL, published_revision = NULL, {}
                         WHERE id = ?1 AND deleted_at IS NULL",
                        schedule::CLEAR
                    ),
                    params![prune_id, &now],
                )?;
                if changed > 0 {
                    tx.execute(
                        "UPDATE record_translations SET published_revision = NULL, published_data = NULL
                         WHERE record_id = ?1",
                        params![prune_id],
                    )?;
                    tx.execute("DELETE FROM record_reviews WHERE record_id = ?1", params![prune_id])?;
                    tx.execute(
                        "DELETE FROM slug_claims WHERE record_id = ?1 AND (scope = 'record' OR source = 'published')",
                        params![prune_id],
                    )?;
                    outcome.records_pruned += 1;
                }
            }

            // Check every relation target after all records exist and pruned records are trashed.
            check_relation_targets(&tx, all_references)?;

            // Write every slug claim atomically; any conflict rolls back the whole bundle.
            for (record_id, scope, locale, draft_claims, published_claims) in &pending_claims {
                write_slug_claims(&tx, record_id, scope, locale.as_deref(), "draft", draft_claims)?;
                write_slug_claims(
                    &tx,
                    record_id,
                    scope,
                    locale.as_deref(),
                    "published",
                    published_claims,
                )?;
            }

            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(outcome)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_record_types(&self) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT type FROM records WHERE deleted_at IS NULL ORDER BY type",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_slug_claims(
        &self,
    ) -> Result<Vec<crate::StoredSlugClaim>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT record_type, scope, locale, field, value, source, record_id
                 FROM slug_claims
                 ORDER BY record_type, scope, locale, field, value, source, record_id",
            )?;
            let raw_rows: Vec<(String, String, String, String, String, String, String)> = stmt
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut claims = Vec::with_capacity(raw_rows.len());
            for (record_type, scope_str, locale, field, value, source_str, record_id) in raw_rows {
                let scope = crate::ClaimScope::parse(&scope_str)
                    .ok_or_else(|| format!("unknown slug claim scope '{scope_str}'"))?;
                let source = crate::ClaimSource::parse(&source_str)
                    .ok_or_else(|| format!("unknown slug claim source '{source_str}'"))?;
                claims.push(crate::StoredSlugClaim {
                    record_type,
                    scope,
                    locale,
                    field,
                    value,
                    source,
                    record_id,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(claims)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_search_index_entries(
        &self,
    ) -> Result<Vec<crate::StoredSearchEntry>, Box<dyn Error + Send + Sync>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT record_id, record_type, scope, locale, title, body
                 FROM records_fts
                 ORDER BY record_id, scope, locale",
            )?;
            let raw_rows: Vec<(String, String, String, String, String, String)> = stmt
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut entries = Vec::with_capacity(raw_rows.len());
            for (record_id, record_type, scope_str, locale, title, body) in raw_rows {
                let scope = crate::SearchScope::parse(&scope_str)
                    .ok_or_else(|| format!("unknown search index scope '{scope_str}'"))?;
                entries.push(crate::StoredSearchEntry {
                    record_id,
                    record_type,
                    scope,
                    locale,
                    title,
                    body,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(entries)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_idempotency_key(
        &self,
        scope_key: &str,
    ) -> Result<Option<crate::IdempotencyRecord>, Box<dyn Error + Send + Sync>> {
        let scope_key = scope_key.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let record = conn
                .query_row(
                    "SELECT scope_key, request_hash, status_code, response_body, created_at
                     FROM idempotency_keys WHERE scope_key = ?1",
                    params![&scope_key],
                    |row| {
                        let status: i64 = row.get(2)?;
                        Ok(crate::IdempotencyRecord {
                            scope_key: row.get(0)?,
                            request_hash: row.get(1)?,
                            status_code: u16::try_from(status).unwrap_or(200),
                            response_body: row.get(3)?,
                            created_at: row.get(4)?,
                        })
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(record)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn store_idempotency_key(
        &self,
        record: &crate::IdempotencyRecord,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let record = record.clone();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(scope_key) DO NOTHING",
                params![
                    &record.scope_key,
                    &record.request_hash,
                    i64::from(record.status_code),
                    &record.response_body,
                    &record.created_at,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn claim_idempotency_key(
        &self,
        scope_key: &str,
        request_hash: &str,
        now_unix: i64,
    ) -> Result<IdempotencyClaim, Box<dyn Error + Send + Sync>> {
        let scope_key = scope_key.to_string();
        let request_hash = request_hash.to_string();
        let now_str = now_unix.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let inserted = tx.execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at)
                 VALUES (?1, ?2, 0, '', ?3)
                 ON CONFLICT(scope_key) DO NOTHING",
                params![&scope_key, &request_hash, &now_str],
            )?;
            if inserted == 1 {
                tx.commit()?;
                return Ok::<_, Box<dyn Error + Send + Sync>>(IdempotencyClaim::Acquired);
            }
            let existing: crate::IdempotencyRecord = tx.query_row(
                "SELECT scope_key, request_hash, status_code, response_body, created_at
                 FROM idempotency_keys WHERE scope_key = ?1",
                params![&scope_key],
                |row| {
                    let status: i64 = row.get(2)?;
                    Ok(crate::IdempotencyRecord {
                        scope_key: row.get(0)?,
                        request_hash: row.get(1)?,
                        status_code: u16::try_from(status).unwrap_or(0),
                        response_body: row.get(3)?,
                        created_at: row.get(4)?,
                    })
                },
            )?;
            if existing.request_hash != request_hash {
                return Ok(IdempotencyClaim::Conflict);
            }
            if existing.status_code == 0 {
                let stale = existing
                    .created_at
                    .parse::<i64>()
                    .is_ok_and(|ts| now_unix.saturating_sub(ts) > IDEMPOTENCY_IN_PROGRESS_TTL_SECS);
                if stale {
                    tx.execute(
                        "UPDATE idempotency_keys SET created_at = ?2 WHERE scope_key = ?1 AND status_code = 0",
                        params![&scope_key, &now_str],
                    )?;
                    tx.commit()?;
                    return Ok(IdempotencyClaim::Acquired);
                }
                return Ok(IdempotencyClaim::InProgress);
            }
            Ok(IdempotencyClaim::Replay(existing))
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn release_idempotency_key(
        &self,
        scope_key: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let scope_key = scope_key.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "DELETE FROM idempotency_keys WHERE scope_key = ?1 AND status_code = 0",
                params![&scope_key],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        status_code: u16,
        response_body: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let scope_key = scope_key.to_string();
        let response_body = response_body.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "UPDATE idempotency_keys SET status_code = ?2, response_body = ?3 WHERE scope_key = ?1",
                params![&scope_key, i64::from(status_code), &response_body],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn published_manifest_snapshot(
        &self,
        record_types: &[String],
    ) -> Result<PublishedManifestSnapshot, Box<dyn Error + Send + Sync>> {
        if record_types.is_empty() {
            return Ok(PublishedManifestSnapshot {
                records: Vec::new(),
                translations: HashMap::new(),
            });
        }
        let record_types = record_types.to_vec();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let placeholders: Vec<String> = (1..=record_types.len())
                .map(|idx| format!("?{idx}"))
                .collect();
            let in_clause = placeholders.join(", ");
            let sql_params: Vec<&dyn rusqlite::ToSql> = record_types
                .iter()
                .map(|t| t as &dyn rusqlite::ToSql)
                .collect();

            let record_sql = format!(
                "SELECT r.id, r.type, r.data, r.created_at, r.updated_at, r.locale, r.base_id,
                        r.revision, r.created_by,
                        r.published_revision, r.first_published_at, r.last_published_at,
                        r.schedule_version, r.publish_at, r.unpublish_at, r.scheduled_revision,
                        r.schedule_error,
                        v.data, v.created_at
                 FROM records r
                 LEFT JOIN record_revisions v
                   ON v.record_id = r.id AND v.revision = r.published_revision
                 WHERE r.deleted_at IS NULL
                   AND r.type IN ({in_clause})
                   AND (
                       r.published_revision IS NOT NULL
                       OR EXISTS (
                           SELECT 1 FROM record_translations t
                           WHERE t.record_id = r.id AND t.published_data IS NOT NULL
                       )
                   )
                 ORDER BY r.type, r.id"
            );
            let mut records = Vec::new();
            {
                let mut stmt = tx.prepare(&record_sql)?;
                let mut rows = stmt.query(sql_params.as_slice())?;
                while let Some(row) = rows.next()? {
                    let draft = record_from_row(row)?;
                    let published_revision: Option<i64> = row.get(9)?;
                    let first_published_at: Option<String> = row.get(10)?;
                    let last_published_at: Option<String> = row.get(11)?;
                    let publication = Publication::new(
                        draft.revision,
                        published_revision,
                        first_published_at,
                        last_published_at,
                        Schedule {
                            version: row.get(12)?,
                            publish_at: row.get(13)?,
                            unpublish_at: row.get(14)?,
                            revision: row.get(15)?,
                            error: row.get(16)?,
                        },
                    );
                    let pub_data_str: Option<String> = row.get(17)?;
                    let pub_created_at: Option<String> = row.get(18)?;
                    let published = match (published_revision, pub_data_str, pub_created_at) {
                        (Some(pub_rev), Some(data_str), Some(updated_at)) => {
                            let data: Value = serde_json::from_str(&data_str)?;
                            Some(Record {
                                id: draft.id.clone(),
                                record_type: draft.record_type.clone(),
                                data,
                                created_at: draft.created_at.clone(),
                                updated_at,
                                locale: draft.locale.clone(),
                                base_id: draft.base_id.clone(),
                                revision: pub_rev,
                                created_by: draft.created_by.clone(),
                            })
                        }
                        _ => None,
                    };
                    records.push(PublishedManifestRow {
                        draft,
                        published,
                        publication,
                    });
                }
            }

            let trans_sql = format!(
                "SELECT t.record_id, t.locale, t.data, t.revision, t.published_revision,
                        t.published_data, t.updated_at
                 FROM record_translations t
                 JOIN records r ON r.id = t.record_id
                 WHERE r.deleted_at IS NULL AND r.type IN ({in_clause})
                 ORDER BY t.record_id, t.locale"
            );
            let mut translations: HashMap<String, Vec<RecordTranslation>> = HashMap::new();
            {
                let mut stmt = tx.prepare(&trans_sql)?;
                let mut rows = stmt.query(sql_params.as_slice())?;
                while let Some(row) = rows.next()? {
                    let translation = translation_from_row(row)?;
                    translations
                        .entry(translation.record_id.clone())
                        .or_default()
                        .push(translation);
                }
            }

            Ok::<_, Box<dyn Error + Send + Sync>>(PublishedManifestSnapshot {
                records,
                translations,
            })
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }
}

/// Completes a claimed idempotency key inside the caller's open SQLite transaction so
/// record creation/publication and replay persistence commit or roll back together.
fn complete_idempotency_in(
    tx: &rusqlite::Transaction<'_>,
    idem: &IdempotencyComplete,
    created_id: Option<&str>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let body = if idem.response_body.is_empty() {
        if let Some(id) = created_id {
            serde_json::json!({ IDEMPOTENCY_CREATED_ID_SENTINEL: id }).to_string()
        } else {
            String::new()
        }
    } else {
        idem.response_body.clone()
    };
    tx.execute(
        "UPDATE idempotency_keys SET status_code = ?2, response_body = ?3 WHERE scope_key = ?1",
        params![&idem.scope_key, i64::from(idem.status_code), &body],
    )?;
    Ok(())
}

fn revision_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordRevision> {
    let data_str: String = row.get(2)?;
    let data: Value = serde_json::from_str(&data_str).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(RecordRevision {
        record_id: row.get(0)?,
        revision: row.get(1)?,
        data,
        created_at: row.get(3)?,
    })
}

fn translation_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordTranslation> {
    let data_str: String = row.get(2)?;
    let data: Value = serde_json::from_str(&data_str).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let published_data_str: Option<String> = row.get(5)?;
    let published_data = match published_data_str {
        Some(text) => Some(serde_json::from_str(&text).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                5,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?),
        None => None,
    };
    Ok(RecordTranslation {
        record_id: row.get(0)?,
        locale: row.get(1)?,
        data,
        revision: row.get(3)?,
        published_revision: row.get(4)?,
        published_data,
        updated_at: row.get(6)?,
    })
}

fn user_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let role_str: String = row.get(3)?;
    let role = Role::parse(&role_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            3,
            rusqlite::types::Type::Text,
            format!("unknown role '{role_str}'").into(),
        )
    })?;
    Ok(User {
        id: row.get(0)?,
        username: row.get(1)?,
        password_hash: row.get(2)?,
        role,
        active: row.get::<_, i64>(4)? != 0,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
        email: row.get(7)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn test_repo() -> SqliteRepository {
        SqliteRepository::connect(":memory:").await.unwrap()
    }

    #[tokio::test]
    async fn corrupt_field_rules_refuse_the_role_instead_of_dropping_them() {
        let repo = test_repo().await;
        let now = SqliteRepository::now().unwrap();
        repo.upsert_role(RoleDefinition {
            slug: "editor-lite".into(),
            name: "Editor lite".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: now.clone(),
            updated_at: now,
        })
        .await
        .unwrap();
        repo.upsert_role_permission(RolePermission {
            role_slug: "editor-lite".into(),
            record_type: "articles".into(),
            create_scope: AccessScope::All,
            read_scope: AccessScope::All,
            update_scope: AccessScope::All,
            delete_scope: AccessScope::None,
            publish_scope: AccessScope::None,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules: BTreeMap::from([("salary".to_string(), FieldAccess::Hidden)]),
        })
        .await
        .unwrap();
        assert_eq!(
            repo.get_role_permission("editor-lite", "articles")
                .await
                .unwrap()
                .unwrap()
                .field_rules
                .get("salary"),
            Some(&FieldAccess::Hidden)
        );

        // A value that no longer parses must not turn into "no field rules".
        repo.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE role_permissions SET field_rules = '{\"salary\": \"hiden\"}' WHERE role_slug = 'editor-lite'",
                [],
            )
            .unwrap();
        assert!(repo
            .get_role_permission("editor-lite", "articles")
            .await
            .is_err());
        assert!(repo.list_role_permissions("editor-lite").await.is_err());
    }

    #[tokio::test]
    async fn singleton_creation_is_atomic_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-singleton-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let first = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        let second = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        crate::verify_singleton_creation(&first, &second).await;
        drop((first, second));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn parent_updates_cannot_create_cycles_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-hierarchy-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let first = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        let second = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        crate::verify_concurrent_parent_updates(&first, &second).await;
        crate::verify_scheduled_parent_remains_in_the_graph(&first).await;
        drop((first, second));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn references_prevent_concurrent_deletion_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-reference-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let writer = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        let deleter = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        crate::verify_reference_guard_across_connections(&writer, &deleter).await;
        drop(writer);
        drop(deleter);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn test_create_read() {
        let repo = test_repo().await;
        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Test"}),
            locale: None,
            base_id: None,
            created_by: None,
        };

        let record = repo.create(&create).await.unwrap();
        assert_eq!(record.record_type, "articles");
        assert_eq!(record.data["title"], "Test");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.id, record.id);
        assert_eq!(fetched.data["title"], "Test");
    }

    #[tokio::test]
    async fn test_update() {
        let repo = test_repo().await;
        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Original"}),
            locale: None,
            base_id: None,
            created_by: None,
        };

        let record = repo.create(&create).await.unwrap();
        let update = UpdateRecord {
            data: json!({"title": "Updated"}),
        };

        let updated = repo.update(&record.id, &update).await.unwrap();
        assert_eq!(updated.data["title"], "Updated");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Updated");
    }

    #[tokio::test]
    async fn test_delete() {
        let repo = test_repo().await;
        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Delete me"}),
            locale: None,
            base_id: None,
            created_by: None,
        };

        let record = repo.create(&create).await.unwrap();
        assert!(repo.delete(&record.id).await.unwrap());
        assert!(repo.read(&record.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_list() {
        let repo = test_repo().await;

        for i in 0..5 {
            repo.create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": format!("Article {}", i)}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        }

        let records = repo.list("articles", 10, 0).await.unwrap();
        assert_eq!(records.len(), 5);

        let page1 = repo.list("articles", 2, 0).await.unwrap();
        assert_eq!(page1.len(), 2);

        let page2 = repo.list("articles", 2, 2).await.unwrap();
        assert_eq!(page2.len(), 2);
    }

    #[tokio::test]
    async fn test_schema_metadata() {
        let repo = test_repo().await;

        // No metadata initially
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert!(result.is_none());

        // Set metadata
        repo.set_metadata("schema_hash", "abc123").await.unwrap();

        // Get metadata
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("abc123".to_string()));

        // Update metadata
        repo.set_metadata("schema_hash", "def456").await.unwrap();
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("def456".to_string()));

        // Different key
        repo.set_metadata("other_key", "value").await.unwrap();
        let result = repo.get_metadata("other_key").await.unwrap();
        assert_eq!(result, Some("value".to_string()));

        // Original key unchanged
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("def456".to_string()));
    }

    #[tokio::test]
    async fn translation_writes_refuse_trashed_records() {
        crate::verify_translation_writes_refuse_trashed_records(&test_repo().await).await;
    }

    #[tokio::test]
    async fn webhook_retention_and_submission_deletes() {
        crate::verify_webhook_retention_and_submission_deletes(&test_repo().await).await;
    }

    #[tokio::test]
    async fn schema_checkpoint_is_compare_and_set() {
        crate::verify_schema_checkpoint_compare_and_set(&test_repo().await).await;
    }

    #[tokio::test]
    async fn schedules_publish_pinned_revisions_and_expire_once() {
        crate::check_schedule_lifecycle(&test_repo().await).await;
        crate::check_discard_drops_only_the_scheduled_publish(&test_repo().await).await;
        crate::check_scheduled_publish_needs_approval_at_apply(&test_repo().await).await;
        crate::check_publish_needs_approval_at_write(&test_repo().await).await;
        crate::check_request_review_is_conditional(&test_repo().await).await;
        crate::check_trash_clears_review(&test_repo().await).await;
    }

    #[tokio::test]
    async fn publication_lifecycle_tracks_status_and_times() {
        crate::check_publication_lifecycle(&test_repo().await).await;
    }

    #[tokio::test]
    async fn reconnecting_backfills_publication_times_from_the_published_revision() {
        let path = std::env::temp_dir().join(format!(
            "seder-publication-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path = path.to_str().unwrap();
        let repo = SqliteRepository::connect(path).await.unwrap();
        let record = repo
            .create(&CreateRecord {
                record_type: "pages".into(),
                data: serde_json::json!({}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.publish(&record.id).await.unwrap();
        {
            let conn = repo.conn.lock().unwrap();
            conn.execute(
                "UPDATE records SET first_published_at = NULL, last_published_at = NULL",
                [],
            )
            .unwrap();
            conn.execute("UPDATE record_revisions SET created_at = '100'", [])
                .unwrap();
        }
        drop(repo);
        let repo = SqliteRepository::connect(path).await.unwrap();
        let state = repo
            .publication(std::slice::from_ref(&record.id))
            .await
            .unwrap();
        assert_eq!(state[&record.id].first_published_at.as_deref(), Some("100"));
        assert_eq!(state[&record.id].last_published_at.as_deref(), Some("100"));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn published_snapshot_survives_draft_edits_and_repository_restart() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_DB: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "seder-workflow-{}-{}.db",
            std::process::id(),
            NEXT_DB.fetch_add(1, Ordering::Relaxed)
        ));
        let path_string = path.to_string_lossy().into_owned();

        let repo = SqliteRepository::connect(&path_string).await.unwrap();
        let record = repo
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": "Published title"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        assert!(repo.read_published(&record.id).await.unwrap().is_none());
        assert!(repo.publish(&record.id).await.unwrap());

        repo.update(
            &record.id,
            &UpdateRecord {
                data: json!({"title": "Draft title"}),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            repo.read(&record.id).await.unwrap().unwrap().data["title"],
            "Draft title"
        );
        assert_eq!(
            repo.read_published(&record.id).await.unwrap().unwrap().data["title"],
            "Published title"
        );
        drop(repo);

        let reopened = SqliteRepository::connect(&path_string).await.unwrap();
        assert_eq!(
            reopened
                .read_published(&record.id)
                .await
                .unwrap()
                .unwrap()
                .data["title"],
            "Published title"
        );
        let next_record = reopened
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": "After restart"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        assert_ne!(record.id, next_record.id);
        assert!(reopened.publish(&record.id).await.unwrap());
        assert_eq!(
            reopened
                .read_published(&record.id)
                .await
                .unwrap()
                .unwrap()
                .data["title"],
            "Draft title"
        );
        assert!(reopened.unpublish(&record.id).await.unwrap());
        assert!(reopened.read_published(&record.id).await.unwrap().is_none());
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn recent_webhook_review_and_storage_paths_contract() {
        let repo = test_repo().await;
        crate::verify_recent_storage_paths(&repo).await;
    }

    #[tokio::test]
    async fn auth_users_sessions_and_tokens_lifecycle() {
        let repo = test_repo().await;
        crate::verify_auth_lifecycle(&repo).await;
    }

    #[tokio::test]
    async fn translations_lifecycle_and_delete_cascade() {
        let repo = test_repo().await;
        let base = repo
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": "Hello"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();

        let pl = repo
            .upsert_translation(&base.id, "pl", &json!({"title": "Cześć"}), Vec::new(), None)
            .await
            .unwrap();
        assert_eq!(pl.revision, 1);
        assert_eq!(pl.publication_status(), crate::PublicationStatus::Draft);
        assert!(pl.published_data.is_none());

        assert!(repo
            .publish_translation(&base.id, "pl", Vec::new(), None, Vec::new())
            .await
            .unwrap());
        let pl_pub = repo.get_translation(&base.id, "pl").await.unwrap().unwrap();
        assert_eq!(
            pl_pub.publication_status(),
            crate::PublicationStatus::Published
        );
        assert_eq!(pl_pub.published_data.unwrap()["title"], "Cześć");

        let pl_v2 = repo
            .upsert_translation(&base.id, "pl", &json!({"title": "Hej"}), Vec::new(), None)
            .await
            .unwrap();
        assert_eq!(pl_v2.revision, 2);
        assert_eq!(
            pl_v2.publication_status(),
            crate::PublicationStatus::Changed
        );
        assert_eq!(pl_v2.published_data.unwrap()["title"], "Cześć");

        assert!(repo
            .unpublish_translation(&base.id, "pl", Vec::new())
            .await
            .unwrap());
        let pl_unpub = repo.get_translation(&base.id, "pl").await.unwrap().unwrap();
        assert_eq!(
            pl_unpub.publication_status(),
            crate::PublicationStatus::Draft
        );
        assert!(pl_unpub.published_data.is_none());

        assert!(repo.delete(&base.id).await.unwrap());
        assert!(repo.list_translations(&base.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn backup_database_refuses_missing_source_and_live_destination() {
        let dir = std::env::temp_dir().join(format!(
            "seder-backup-guard-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.db");
        let live = dir.join("live.db");
        let dst = dir.join("snapshot.db");
        assert!(super::backup_database(missing.to_str().unwrap(), &dst, false).is_err());
        assert!(!missing.exists());
        assert!(!dst.exists());

        let repo = crate::create_repository(live.to_str().unwrap())
            .await
            .unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Still here"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        drop(repo);
        let live_str = live.to_str().unwrap();
        assert!(super::backup_database(live_str, &live, true).is_err());
        let kept = crate::create_repository(live_str).await.unwrap();
        assert!(kept.read(&created.id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn backup_database_never_targets_the_live_files() {
        let dir = std::env::temp_dir().join(format!(
            "seder-backup-sidecar-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.db");
        let repo = crate::create_repository(live.to_str().unwrap())
            .await
            .unwrap();
        drop(repo);
        let live_str = live.to_str().unwrap();
        let before = std::fs::read(&live).unwrap();
        assert!(super::backup_database(live_str, &dir.join("live.db-wal"), true).is_err());
        assert!(super::backup_database(live_str, &dir.join("live.db"), true).is_err());
        assert_eq!(std::fs::read(&live).unwrap(), before);

        let empty = dir.join("empty.db");
        std::fs::write(&empty, b"").unwrap();
        let target = dir.join("good.db");
        assert!(super::backup_database(empty.to_str().unwrap(), &target, true).is_err());
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn backup_database_creates_consistent_standalone_snapshot() {
        let dir = std::env::temp_dir().join(format!(
            "seder-backup-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("live.db");
        let dst = dir.join("snapshot.db");
        let repo = crate::create_repository(src.to_str().unwrap())
            .await
            .unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Backed up"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();

        let bytes = super::backup_database(src.to_str().unwrap(), &dst, false).unwrap();
        assert!(bytes > 0);
        // Without --force, overwriting fails.
        assert!(super::backup_database(src.to_str().unwrap(), &dst, false).is_err());
        // With --force, overwriting succeeds.
        assert!(super::backup_database(src.to_str().unwrap(), &dst, true).is_ok());

        let restored = crate::create_repository(dst.to_str().unwrap())
            .await
            .unwrap();
        let fetched = restored.read(&created.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Backed up");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn identity_links_keep_the_first_user_and_respect_issuer() {
        let repo = test_repo().await;
        let user = |id: &str, email: Option<&str>| User {
            id: id.into(),
            username: format!("{id}-name"),
            password_hash: "hash".into(),
            role: Role::parse("editor").unwrap(),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
            email: email.map(str::to_string),
        };
        repo.create_user(&user("user-1", Some("editor@example.com")))
            .await
            .unwrap();
        repo.create_user(&user("user-2", None)).await.unwrap();

        assert!(repo
            .get_user_by_identity("https://idp.example", "sub-1")
            .await
            .unwrap()
            .is_none());
        repo.link_identity("https://idp.example", "sub-1", "user-1", "2")
            .await
            .unwrap();
        // A second link for the same identity is ignored, so it cannot move to another account.
        repo.link_identity("https://idp.example", "sub-1", "user-2", "3")
            .await
            .unwrap();
        let linked = repo
            .get_user_by_identity("https://idp.example", "sub-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(linked.id, "user-1");
        assert_eq!(linked.email.as_deref(), Some("editor@example.com"));
        // The same subject from another issuer is a different identity.
        assert!(repo
            .get_user_by_identity("https://other.example", "sub-1")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn email_is_unique_and_can_be_set_or_cleared() {
        let repo = test_repo().await;
        let user = |id: &str, email: Option<&str>| User {
            id: id.into(),
            username: format!("{id}-name"),
            password_hash: "hash".into(),
            role: Role::parse("editor").unwrap(),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
            email: email.map(str::to_string),
        };
        repo.create_user(&user("user-1", Some("a@example.com")))
            .await
            .unwrap();
        repo.create_user(&user("user-2", None)).await.unwrap();

        let taken = repo
            .create_user(&user("user-3", Some("a@example.com")))
            .await
            .unwrap_err();
        assert!(matches!(
            taken.downcast_ref::<AuthError>(),
            Some(AuthError::EmailTaken(_))
        ));
        let taken = repo
            .set_user_email("user-2", Some("a@example.com"), "2")
            .await
            .unwrap_err();
        assert!(matches!(
            taken.downcast_ref::<AuthError>(),
            Some(AuthError::EmailTaken(_))
        ));

        repo.set_user_email("user-2", Some("b@example.com"), "2")
            .await
            .unwrap();
        assert_eq!(
            repo.get_user_by_email("b@example.com")
                .await
                .unwrap()
                .unwrap()
                .id,
            "user-2"
        );
        repo.set_user_email("user-2", None, "3").await.unwrap();
        assert!(repo
            .get_user_by_email("b@example.com")
            .await
            .unwrap()
            .is_none());
    }
}

#[cfg(test)]
mod legacy_schema_tests {
    use super::*;
    use crate::{AccessScope, Repository};

    /// A database created before approval scopes existed must open and keep its grants.
    #[tokio::test]
    async fn role_permissions_gain_approval_scopes_without_losing_grants() {
        let path = std::env::temp_dir().join(format!(
            "seder-legacy-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().into_owned();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE role_permissions (
                    role_slug TEXT NOT NULL,
                    record_type TEXT NOT NULL,
                    create_scope TEXT NOT NULL DEFAULT 'none',
                    read_scope TEXT NOT NULL DEFAULT 'none',
                    update_scope TEXT NOT NULL DEFAULT 'none',
                    delete_scope TEXT NOT NULL DEFAULT 'none',
                    publish_scope TEXT NOT NULL DEFAULT 'none',
                    field_rules TEXT NOT NULL DEFAULT '{}',
                    PRIMARY KEY (role_slug, record_type)
                );
                INSERT INTO role_permissions (role_slug, record_type, read_scope, publish_scope)
                    VALUES ('copywriter', 'articles', 'all', 'own');",
            )
            .unwrap();
        }

        let repo = SqliteRepository::connect(&path_str).await.unwrap();
        let permission = repo
            .get_role_permission("copywriter", "articles")
            .await
            .unwrap()
            .expect("legacy grant survives migration");
        assert_eq!(permission.read_scope, AccessScope::All);
        assert_eq!(permission.publish_scope, AccessScope::Own);
        assert_eq!(permission.approve_scope, AccessScope::None);
        assert_eq!(permission.request_review_scope, AccessScope::None);

        drop(repo);
        let _ = std::fs::remove_file(&path);
    }
}

fn webhook_delivery_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WebhookDelivery> {
    Ok(WebhookDelivery {
        id: row.get(0)?,
        webhook: row.get(1)?,
        url: row.get(2)?,
        event: row.get(3)?,
        body: row.get(4)?,
        signature: row.get(5)?,
        signature_v2: row.get(13)?,
        signed_at: row.get(14)?,
        status: row.get(6)?,
        attempts: row.get(7)?,
        last_error: row.get(8)?,
        next_attempt_at: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        subject: row.get(12)?,
    })
}

#[cfg(test)]
mod migration_rewrite_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn api_tokens_end_with_reset_and_deactivation() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_api_tokens_end_with_reset_and_deactivation(&repo).await;
        crate::verify_reset_link_and_recovery_end_api_tokens(&repo).await;
    }

    #[tokio::test]
    async fn a_change_stores_its_deliveries_with_it_or_not_at_all() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_outbox_commits_with_the_change(&repo).await;
    }

    #[tokio::test]
    async fn a_migration_commits_all_its_rewrites_or_none() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_migration_commits_all_or_none(&repo).await;
    }

    /// A migration rewrite is a new revision, so anything that was approved or scheduled for
    /// the old content stops matching it.
    #[tokio::test]
    async fn rewriting_a_record_moves_it_to_a_new_revision() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Before"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        let before = created.revision;
        assert!(repo
            .rewrite_record_snapshots(
                &created.id,
                before,
                &json!({"title": "After"}),
                None,
                &[],
                &[]
            )
            .await
            .unwrap());
        let after = repo.read(&created.id).await.unwrap().unwrap();
        assert_eq!(after.revision, before + 1, "rewrite must bump the revision");
        assert_eq!(after.data["title"], "After");
        // A second rewrite that still names the old revision is refused.
        assert!(!repo
            .rewrite_record_snapshots(
                &created.id,
                before,
                &json!({"title": "Stale"}),
                None,
                &[],
                &[]
            )
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn migration_rewrite_refuses_to_overwrite_a_newer_revision() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "First"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        // The record moves on to a newer revision after the migration read it.
        let newer = repo
            .update_checked_revision(
                &created.id,
                &UpdateRecord {
                    data: json!({"title": "Newer edit"}),
                },
                Vec::new(),
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert!(!repo
            .rewrite_record_snapshots(
                &created.id,
                created.revision,
                &json!({"title": "Migrated"}),
                None,
                &[],
                &[],
            )
            .await
            .unwrap());
        let current = repo.read(&created.id).await.unwrap().unwrap();
        assert_eq!(current.data, json!({"title": "Newer edit"}));
        assert!(repo
            .rewrite_record_snapshots(
                &created.id,
                newer.revision,
                &json!({"title": "Migrated"}),
                None,
                &[],
                &[],
            )
            .await
            .unwrap());
    }
}

#[cfg(test)]
mod trash_translation_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn restored_record_does_not_bring_back_published_translations() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Base"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.upsert_translation(
            &created.id,
            "pl",
            &json!({"title": "Polski"}),
            Vec::new(),
            None,
        )
        .await
        .unwrap();
        // A stale revision is refused, so a concurrent save cannot be published unchecked.
        assert!(!repo
            .publish_translation(&created.id, "pl", Vec::new(), Some(99), Vec::new())
            .await
            .unwrap());
        assert!(repo
            .publish_translation(&created.id, "pl", Vec::new(), Some(1), Vec::new())
            .await
            .unwrap());
        assert!(repo
            .trash_checked(&created.id, None, None, Vec::new())
            .await
            .unwrap());
        // Trashed records are not published, even by a direct call.
        assert!(!repo
            .publish_translation(&created.id, "pl", Vec::new(), None, Vec::new())
            .await
            .unwrap());
        assert!(repo
            .restore_checked(&created.id, Vec::new(), false, None)
            .await
            .unwrap());

        let translation = repo
            .get_translation(&created.id, "pl")
            .await
            .unwrap()
            .expect("translation kept");
        assert!(translation.published_revision.is_none());
        assert!(translation.published_data.is_none());
    }
}

#[cfg(test)]
mod webhook_claim_tests {
    use super::*;

    #[tokio::test]
    async fn a_delivery_can_be_claimed_by_one_worker_only() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let id = repo
            .enqueue_webhook_delivery(&WebhookDelivery {
                subject: None,
                id: 0,
                webhook: "hook".into(),
                url: "http://127.0.0.1:1/".into(),
                event: "record.published".into(),
                body: "{}".into(),
                signature: None,
                signature_v2: None,
                signed_at: None,
                status: "pending".into(),
                attempts: 0,
                last_error: None,
                next_attempt_at: 100,
                created_at: 100,
                updated_at: 100,
            })
            .await
            .unwrap();
        assert!(repo.claim_webhook_delivery(id, 100, 160).await.unwrap());
        // The second worker still sees the old due time and must not send again.
        assert!(!repo.claim_webhook_delivery(id, 100, 160).await.unwrap());
    }
}

#[cfg(test)]
mod record_ids_mentioning_tests {
    use super::*;

    #[tokio::test]
    async fn slug_prefilter_finds_drafts_published_revisions_and_translations() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_record_ids_mentioning(&repo).await;
    }
}

#[cfg(test)]
mod slug_claims_tests {
    use super::*;

    #[tokio::test]
    async fn slug_claims_refuse_clashes_and_release_on_trash() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_slug_claims(&repo).await;
    }

    #[tokio::test]
    async fn inspection_queries_report_live_types_claims_and_search_entries() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_inspection_queries(&repo).await;
    }

    #[tokio::test]
    async fn migration_lock_and_single_revision_bump_with_claims() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_migration_lock_and_single_bump(&repo).await;
    }

    #[tokio::test]
    async fn roles_bundle_applies_atomically_and_exports_snapshot() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_roles_bundle_atomicity_and_snapshot(&repo).await;
    }

    #[tokio::test]
    async fn content_bundle_applies_atomically_in_one_transaction() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_content_bundle_atomicity(&repo).await;
    }

    #[tokio::test]
    async fn audit_events_commit_and_roll_back_with_mutations() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_audit_commits_with_mutation(&repo).await;
    }

    #[tokio::test]
    async fn idempotency_keys_and_publish_are_idempotent() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_idempotency_keys_and_publish_idempotency(&repo).await;
    }

    #[tokio::test]
    async fn atomic_idempotency_and_concurrency() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_atomic_idempotency_and_concurrency(&repo).await;
    }

    #[tokio::test]
    async fn published_manifest_snapshot_is_consistent() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_published_manifest_snapshot(&repo).await;
    }

    #[tokio::test]
    async fn migration_replaces_search_atomically() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_migration_replaces_search_atomically(&repo).await;
    }

    #[tokio::test]
    async fn readonly_open_does_not_mutate_file_and_rejects_writes() {
        let dir = std::env::temp_dir().join(format!(
            "seder-readonly-test-{}",
            SqliteRepository::generate_id().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.db");
        let path_str = path.to_str().unwrap().to_string();

        // Populate a real database and drop the writer so WAL is cleanly checkpointed.
        {
            let writer = SqliteRepository::connect(&path_str).await.unwrap();
            let rec = writer
                .create(&CreateRecord {
                    record_type: "articles".into(),
                    data: serde_json::json!({"title": "Immutable"}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                })
                .await
                .unwrap();
            writer.publish(&rec.id).await.unwrap();
        }

        // Remove permissions so any accidental write to the database file fails at OS level too.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        let before_bytes = std::fs::read(&path).unwrap();

        let reader = SqliteRepository::connect_readonly(&path_str).await.unwrap();
        let listed = reader.list("articles", 10, 0).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].data["title"], "Immutable");

        let write_attempt = reader
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "Must Fail"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await;
        assert!(
            write_attempt.is_err(),
            "read-only SQLite repository must reject writes"
        );
        drop(reader);

        let after_bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            before_bytes, after_bytes,
            "connect_readonly must not modify database file bytes"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn startup_deduplicates_legacy_slug_claims_and_enforces_unique_constraint() {
        let path = std::env::temp_dir().join(format!(
            "seder-slug-dedup-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_str = path.to_str().unwrap();
        {
            let conn = Connection::open(path_str).unwrap();
            conn.execute_batch(
                "CREATE TABLE records (
                    id TEXT PRIMARY KEY,
                    type TEXT NOT NULL,
                    data TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    locale TEXT,
                    base_id TEXT,
                    revision INTEGER NOT NULL DEFAULT 1,
                    published_revision INTEGER,
                    first_published_at TEXT,
                    last_published_at TEXT,
                    created_by TEXT,
                    deleted_at TEXT,
                    deleted_by TEXT,
                    scheduled_publish_at TEXT,
                    scheduled_unpublish_at TEXT,
                    scheduled_revision INTEGER
                );
                CREATE TABLE slug_claims (
                    record_type TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    field TEXT NOT NULL,
                    value TEXT NOT NULL,
                    source TEXT NOT NULL,
                    record_id TEXT NOT NULL,
                    PRIMARY KEY (record_type, scope, locale, field, value, source, record_id)
                );
                INSERT INTO records (id, type, data, created_at, updated_at) VALUES
                    ('rec-a', 'articles', '{}', '1', '1'),
                    ('rec-b', 'articles', '{}', '1', '1');
                INSERT INTO slug_claims VALUES
                    ('articles', 'record', '', 'slug', 'shared', 'draft', 'rec-a'),
                    ('articles', 'record', '', 'slug', 'shared', 'draft', 'rec-b');",
            )
            .unwrap();
        }
        let repo = SqliteRepository::connect(path_str).await.unwrap();
        let claims = repo.list_slug_claims().await.unwrap();
        assert_eq!(
            claims.len(),
            1,
            "duplicate claim must be deduplicated on connect"
        );
        assert_eq!(claims[0].record_id, "rec-a");

        // Literal UNIQUE constraint refuses a second owner directly at SQL level.
        let direct = Connection::open(path_str).unwrap();
        let err = direct.execute(
            "INSERT INTO slug_claims VALUES ('articles', 'record', '', 'slug', 'shared', 'draft', 'rec-b')",
            [],
        );
        assert!(
            err.is_err(),
            "UNIQUE index on slug_claims must reject duplicate owner"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn concurrent_slug_creates_admit_one_winner_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-slug-race-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let first: Arc<dyn Repository> = Arc::new(
            SqliteRepository::connect(path.to_str().unwrap())
                .await
                .unwrap(),
        );
        let second: Arc<dyn Repository> = Arc::new(
            SqliteRepository::connect(path.to_str().unwrap())
                .await
                .unwrap(),
        );
        crate::verify_concurrent_slug_create(first, second).await;
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn credential_changes_end_login_challenges_and_unused_resets() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_credential_changes_end_login_challenges(&repo).await;
    }

    #[tokio::test]
    async fn unpublish_releases_the_published_slug() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_unpublish_releases_published_slug(&repo).await;
    }

    #[tokio::test]
    async fn translation_slug_claims_follow_draft_published_and_trash() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::verify_translation_slug_claims(&repo).await;
    }
}

#[cfg(test)]
mod foreign_key_tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_bootstrap_succeeds_on_fresh_and_legacy_files() {
        for legacy in [false, true] {
            let path = std::env::temp_dir().join(format!(
                "seder-bootstrap-{}.db",
                SqliteRepository::generate_id().unwrap()
            ));
            let path_text = path.to_str().unwrap().to_string();
            if legacy {
                // A file from before the column additions the bootstrap backfills.
                drop(SqliteRepository::connect(&path_text).await.unwrap());
                let old = Connection::open(&path_text).unwrap();
                old.execute_batch(
                    "DROP INDEX IF EXISTS idx_users_email;
                     ALTER TABLE users DROP COLUMN email;
                     ALTER TABLE role_permissions DROP COLUMN approve_scope;
                     ALTER TABLE role_permissions DROP COLUMN request_review_scope;",
                )
                .unwrap();
                drop(old);
            }
            let connects: Vec<_> = (0..8)
                .map(|_| {
                    let path = path_text.clone();
                    tokio::spawn(async move {
                        SqliteRepository::connect(&path)
                            .await
                            .map(drop)
                            .map_err(|error| error.to_string())
                    })
                })
                .collect();
            for connect in connects {
                connect
                    .await
                    .unwrap()
                    .unwrap_or_else(|error| panic!("legacy={legacy}: {error}"));
            }
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
            }
        }
    }

    #[tokio::test]
    async fn startup_refuses_a_missing_published_revision_and_never_republishes_drafts() {
        let path = std::env::temp_dir().join(format!(
            "seder-revision-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_text = path.to_str().unwrap().to_string();
        let repo = SqliteRepository::connect(&path_text).await.unwrap();
        let live = repo
            .create(&CreateRecord {
                record_type: "pages".into(),
                data: serde_json::json!({"title": "Live"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.publish(&live.id).await.unwrap();
        let withdrawn = repo
            .create(&CreateRecord {
                record_type: "pages".into(),
                data: serde_json::json!({"title": "Withdrawn"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.publish(&withdrawn.id).await.unwrap();
        repo.unpublish(&withdrawn.id).await.unwrap();
        let revision: i64 = {
            let conn = repo.conn.lock().unwrap();
            conn.query_row(
                "SELECT revision FROM records WHERE id = ?1",
                [&withdrawn.id],
                |row| row.get(0),
            )
            .unwrap()
        };
        drop(repo);

        // The withdrawn record's stored revision is deleted. Startup must not bring it back as
        // a published copy of the draft.
        {
            let conn = Connection::open(&path_text).unwrap();
            conn.execute(
                "DELETE FROM record_revisions WHERE record_id = ?1 AND revision = ?2",
                params![&withdrawn.id, revision],
            )
            .unwrap();
        }
        let reopened = SqliteRepository::connect(&path_text).await.unwrap();
        assert!(reopened
            .read_published(&withdrawn.id)
            .await
            .unwrap()
            .is_none());
        drop(reopened);

        // A live record whose published revision row is gone is corruption: start refuses.
        {
            let conn = Connection::open(&path_text).unwrap();
            conn.execute(
                "DELETE FROM record_revisions WHERE record_id = ?1 AND revision = (SELECT published_revision FROM records WHERE id = ?1)",
                params![&live.id],
            )
            .unwrap();
        }
        let refused = SqliteRepository::connect(&path_text).await;
        let error = refused
            .err()
            .expect("start must report the missing published revision");
        assert!(error.to_string().contains("not stored"), "{error}");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
        }
    }

    #[tokio::test]
    async fn content_rows_refuse_a_missing_record_and_startup_removes_leftovers() {
        let path = std::env::temp_dir().join(format!(
            "seder-content-fk-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_text = path.to_str().unwrap().to_string();
        let repo = SqliteRepository::connect(&path_text).await.unwrap();
        {
            let conn = repo.conn.lock().unwrap();
            let refused = conn.execute(
                "INSERT INTO record_translations (record_id, locale, data, revision, updated_at)
                 VALUES ('no-such-record', 'pl', '{}', 1, '1')",
                [],
            );
            assert!(
                refused.is_err(),
                "a translation for a missing record must be refused"
            );
        }
        drop(repo);

        // A legacy file, written before the triggers, holding a leftover translation.
        {
            let legacy = Connection::open(&path_text).unwrap();
            legacy
                .execute_batch(
                    "DROP TRIGGER IF EXISTS record_translations_requires_record_insert;
                     DROP TRIGGER IF EXISTS record_translations_requires_record_update;
                     INSERT INTO record_translations (record_id, locale, data, revision, updated_at)
                     VALUES ('gone', 'pl', '{}', 1, '1');",
                )
                .unwrap();
        }
        let reopened = SqliteRepository::connect(&path_text).await.unwrap();
        {
            let conn = reopened.conn.lock().unwrap();
            let left: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM record_translations WHERE record_id = 'gone'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(left, 0, "startup removes the leftover");
        }
        drop(reopened);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
        }
    }

    #[tokio::test]
    async fn startup_removes_orphaned_sessions_and_enables_wal() {
        let path = std::env::temp_dir().join(format!(
            "seder-startup-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_text = path.to_str().unwrap().to_string();
        drop(SqliteRepository::connect(&path_text).await.unwrap());

        // A legacy file: a session whose user is gone, written with enforcement off.
        {
            let legacy = Connection::open(&path_text).unwrap();
            legacy.pragma_update(None, "foreign_keys", false).unwrap();
            legacy
                .execute(
                    "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
                     VALUES ('orphan', 'gone', 'c', 1, 1)",
                    [],
                )
                .unwrap();
        }

        let repo = SqliteRepository::connect(&path_text).await.unwrap();
        {
            let conn = repo.conn.lock().unwrap();
            let left: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sessions WHERE token_hash = 'orphan'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(left, 0, "startup removes the orphaned session");
            let mode: String = conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
        }
        drop(repo);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
        }
    }

    #[tokio::test]
    async fn foreign_keys_are_enforced_and_cascade_on_user_delete() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let conn = repo.conn.lock().unwrap();
        let enabled: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(enabled, 1);
        let orphan = conn.execute(
            "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
             VALUES ('h', 'missing-user', 'c', 1, 1)",
            [],
        );
        assert!(
            orphan.is_err(),
            "session for a missing user must be refused"
        );
        conn.execute(
            "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at)
             VALUES ('u1', 'u', 'p', 'admin', 1, '1', '1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
             VALUES ('h', 'u1', 'c', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM users WHERE id = 'u1'", [])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0, "deleting the user removes its sessions");
    }
}

#[cfg(all(test, unix))]
mod backup_permission_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn backup_is_owner_only() {
        let dir = std::env::temp_dir().join(format!("seder-backup-perm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("live.db");
        let repo = SqliteRepository::connect(source.to_str().unwrap())
            .await
            .unwrap();
        drop(repo);
        let destination = dir.join("backup.db");
        backup_database(source.to_str().unwrap(), &destination, false).unwrap();
        let mode = std::fs::metadata(&destination)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "backup must not be readable by others");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// JSON path of one top-level key, quoted so any key name is read as one label.
fn sqlite_path(field: &str) -> Result<rusqlite::types::Value, Box<dyn Error + Send + Sync>> {
    if field.contains(['"', '\\']) {
        return Err(format!("field name {field:?} cannot be used in a query").into());
    }
    Ok(rusqlite::types::Value::Text(format!("$.\"{field}\"")))
}

/// A scalar as SQLite holds it in JSON: booleans are 1 and 0, numbers keep their kind.
fn sqlite_scalar(value: &Value) -> Result<rusqlite::types::Value, Box<dyn Error + Send + Sync>> {
    use rusqlite::types::Value as Sql;
    Ok(match value {
        Value::Bool(flag) => Sql::Integer(i64::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => Sql::Integer(integer),
            None => Sql::Real(number.as_f64().ok_or("number cannot be used in a query")?),
        },
        Value::String(text) => Sql::Text(text.clone()),
        other => return Err(format!("{other} cannot be compared in a query").into()),
    })
}

#[cfg(test)]
mod restore_tests {
    use super::{backup_database, restore_database};
    use rusqlite::Connection;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "seder-restore-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn database_with(path: &Path, value: &str) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS t (x TEXT);")
            .unwrap();
        conn.execute("DELETE FROM t", []).unwrap();
        conn.execute("INSERT INTO t (x) VALUES (?1)", [value])
            .unwrap();
    }

    fn value_in(path: &Path) -> String {
        Connection::open(path)
            .unwrap()
            .query_row("SELECT x FROM t", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_backup_restores_to_a_new_database() {
        let dir = scratch("round");
        let live = dir.join("live.db");
        database_with(&live, "kept");
        let backup = dir.join("backup.db");
        backup_database(live.to_str().unwrap(), &backup, false).unwrap();

        let target = dir.join("restored.db");
        restore_database(&backup, target.to_str().unwrap(), false).unwrap();
        assert_eq!(value_in(&target), "kept");
    }

    #[test]
    fn a_damaged_backup_is_refused_and_nothing_is_written() {
        let dir = scratch("damaged");
        let backup = dir.join("backup.db");
        std::fs::write(
            &backup,
            b"this is not a database, just bytes padding it out",
        )
        .unwrap();
        let target = dir.join("target.db");

        assert!(restore_database(&backup, target.to_str().unwrap(), false).is_err());
        assert!(
            !target.exists(),
            "a refused restore must not create the target"
        );
    }

    #[test]
    fn an_existing_database_is_replaced_only_with_force() {
        let dir = scratch("force");
        let backup = dir.join("backup.db");
        database_with(&backup, "from-backup");
        let target = dir.join("target.db");
        database_with(&target, "current");

        let refused = restore_database(&backup, target.to_str().unwrap(), false).unwrap_err();
        assert!(refused.to_string().contains("--force"), "{refused}");
        assert_eq!(
            value_in(&target),
            "current",
            "a refused restore changed the target"
        );

        restore_database(&backup, target.to_str().unwrap(), true).unwrap();
        assert_eq!(value_in(&target), "from-backup");
    }

    #[test]
    fn a_stale_wal_of_the_old_database_is_removed_before_the_swap() {
        let dir = scratch("wal");
        let backup = dir.join("backup.db");
        database_with(&backup, "restored");
        let target = dir.join("target.db");
        database_with(&target, "old");
        let wal = dir.join("target.db-wal");
        std::fs::write(&wal, b"stale write-ahead log").unwrap();

        restore_database(&backup, target.to_str().unwrap(), true).unwrap();
        assert!(!wal.exists(), "the old database's WAL survived the restore");
        assert_eq!(value_in(&target), "restored");
    }
}
