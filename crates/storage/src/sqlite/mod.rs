//! SQLite storage backend, schema bootstrap, and online backup/restore.

use crate::{
    hierarchy, inspect_active_references, schedule, AccessScope, ApiToken, AppliedMigration,
    AuditEvent, AuthError, DuePublication, FieldAccess, InvalidReference, PasswordReset,
    Publication, Record, RecordRevision, RecordTranslation, ReferenceInspector, RelationReference,
    ReviewState, ReviewStatus, RevisionConflict, Role, RoleDefinition, RolePermission, Schedule,
    ScheduleChange, Session, SingletonExists, TrashedRecord, User,
};

use crate::{
    ClaimScope, ClaimSource, IdempotencyClaim, IdempotencyComplete, MigrationRewrite,
    PublishedManifestRow, PublishedManifestSnapshot, SlugClaim, SlugConflict, TotpRecord,
    WebhookDelivery, IDEMPOTENCY_CREATED_ID_SENTINEL, IDEMPOTENCY_IN_PROGRESS_TTL_SECS,
    IDEMPOTENCY_PENDING_PUBLISH_SENTINEL,
};

use crate::{PublishedSelect, RevisionRow};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::sync::{Arc, Mutex};

mod content;
mod identity;
mod migrations;
mod roles;
mod search;
mod sources;
#[cfg(test)]
mod tests;
mod webhooks_forms;

/// SQLite-backed implementation of Seder's storage repository traits.
pub struct SqliteRepository {
    pub(super) conn: Arc<Mutex<Connection>>,
}

/// Creates a consistent online SQLite snapshot using `VACUUM INTO` (WAL-safe).
///
/// The snapshot is written to a sibling `.partial` file, checked with `integrity_check`,
/// fsynced and renamed over `destination`, so a failed run never replaces an existing backup.
///
/// # Errors
///
/// Returns an error if `database_url` is not a file-backed SQLite database, `destination`
/// points at the live database or already exists without `force`, or `VACUUM INTO`/sync fails.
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
///
/// # Errors
///
/// Returns an error if `database_url` is not a file-backed SQLite database, `backup` fails
/// SQLite `PRAGMA integrity_check`, the destination exists without `force`, or file replacement fails.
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
pub(super) fn sync_directory(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

pub(super) fn write_verified_snapshot(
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

pub(super) fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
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

pub(super) fn trashed_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrashedRecord> {
    Ok(TrashedRecord {
        record: record_from_row(row)?,
        deleted_at: row.get(9)?,
        deleted_by: row.get(10)?,
    })
}

pub(super) fn ensure_record_column(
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

pub(super) fn ensure_webhook_subject_column(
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

pub(super) fn ensure_role_permission_column(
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

pub(super) fn ensure_user_column(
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

fn ensure_api_token_column(
    connection: &Connection,
    column: &str,
    declaration: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut statement = connection.prepare("PRAGMA table_info(api_tokens)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == column) {
        connection.execute(
            &format!("ALTER TABLE api_tokens ADD COLUMN {declaration}"),
            [],
        )?;
    }
    Ok(())
}

pub(super) fn ensure_idempotency_column(
    connection: &Connection,
    column: &str,
    declaration: &str,
) -> crate::StorageResult<()> {
    let mut statement = connection.prepare("PRAGMA table_info(idempotency_keys)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == column) {
        connection.execute(
            &format!("ALTER TABLE idempotency_keys ADD COLUMN {declaration}"),
            [],
        )?;
    }
    Ok(())
}

/// Publishing a translation copies its draft claims to the published source. Storage
/// copies rather than asking the application, because the draft already passed the
/// clash check against every source.
pub(super) fn copy_translation_claims(
    conn: &Connection,
    record_id: &str,
    locale: &str,
) -> crate::StorageResult<()> {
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
pub(super) fn insert_webhook_delivery(
    transaction: &rusqlite::Transaction<'_>,
    delivery: &WebhookDelivery,
) -> crate::StorageResult<()> {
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
pub(super) fn insert_audit_event(
    transaction: &rusqlite::Transaction<'_>,
    event: &AuditEvent,
    fallback_resource_id: Option<&str>,
    resolved_revision: Option<i64>,
) -> crate::StorageResult<()> {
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

pub(super) fn write_slug_claims(
    conn: &Connection,
    record_id: &str,
    scope: &str,
    locale: Option<&str>,
    source: &str,
    claims: &[SlugClaim],
) -> crate::StorageResult<()> {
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
            return Err(crate::StorageError::from(SlugConflict {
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

pub(super) fn check_relation_targets(
    connection: &Connection,
    references: Vec<RelationReference>,
) -> crate::StorageResult<()> {
    let mut statement = connection
        .prepare("SELECT type, data FROM records WHERE id = ?1 AND deleted_at IS NULL")?;
    for reference in references {
        let target: Option<(String, String)> = statement
            .query_row([&reference.target_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((_, data)) = target.filter(|(kind, _)| kind == &reference.target_type) else {
            return Err(crate::StorageError::from(InvalidReference(reference)));
        };
        if !reference.filter.is_empty() && !reference.matches_filter(&serde_json::from_str(&data)?)
        {
            return Err(crate::StorageError::from(InvalidReference(reference)));
        }
    }
    Ok(())
}

pub(super) fn parent_graph(
    connection: &Connection,
    vocabulary: &str,
    field: &str,
) -> crate::StorageResult<HashMap<String, Vec<String>>> {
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

pub(super) fn check_inbound_references(
    connection: &Connection,
    id: &str,
    inspector: &ReferenceInspector,
) -> crate::StorageResult<()> {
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
    /// Opens a SQLite database at `path`, enables foreign keys and WAL mode, and runs
    /// idempotent schema initialisation and startup backfills inside one immediate transaction.
    ///
    /// # Errors
    ///
    /// Returns a [`crate::StorageError`] if SQLite cannot open `path`, refuses WAL mode, or
    /// fails any bootstrap DDL or integrity backfill step.
    #[expect(
        clippy::too_many_lines,
        reason = "runs initial SQLite DDL and startup backfills inside one immediate transaction"
    )]
    pub async fn connect(path: &str) -> crate::StorageResult<Self> {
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
                                    Some(
                                        rusqlite::ErrorCode::DatabaseBusy
                                            | rusqlite::ErrorCode::DatabaseLocked
                                    )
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
                r"
                CREATE TABLE IF NOT EXISTS records (
                    id TEXT PRIMARY KEY,
                    type TEXT NOT NULL,
                    data TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    locale TEXT,
                    base_id TEXT
                )
                ",
                [],
            )?;

            ensure_record_column(&conn, "locale", "locale TEXT")?;
            ensure_record_column(&conn, "base_id", "base_id TEXT")?;
            ensure_record_column(&conn, "created_by", "created_by TEXT")?;

            // In id order, so a page of a type is read without sorting the whole type.
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_records_type_id ON records(type, id);
                 DROP INDEX IF EXISTS idx_records_type;",
            )?;

            conn.execute(
                r"
                CREATE TABLE IF NOT EXISTS schema_metadata (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                )
                ",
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
                    created_at TEXT NOT NULL,
                    claim_token TEXT NOT NULL DEFAULT ''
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

            // Ensure `records_fts` includes `locale` and folded search columns (`seder-4os.6`).
            // Since `records_fts` is a derived index rebuilt on startup, recreate if upgrading.
            {
                let mut stmt = conn.prepare("PRAGMA table_info(records_fts)")?;
                let cols: Vec<String> = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<Result<Vec<_>, _>>()?;
                if !cols.is_empty()
                    && (!cols.iter().any(|c| c == "locale")
                        || !cols.iter().any(|c| c == "title_folded")
                        || search::has_foreign_search_rows(&conn)?)
                {
                    conn.execute("DROP TABLE IF EXISTS records_fts", [])?;
                }
                conn.execute(
                    "CREATE VIRTUAL TABLE IF NOT EXISTS records_fts USING fts5(
                        record_id UNINDEXED,
                        record_type UNINDEXED,
                        scope UNINDEXED,
                        locale UNINDEXED,
                        title UNINDEXED,
                        body UNINDEXED,
                        title_folded,
                        body_folded,
                        tokenize='unicode61 remove_diacritics 0'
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
            ensure_idempotency_column(&conn, "claim_token", "claim_token TEXT NOT NULL DEFAULT ''")?;
            for (column, declaration) in schedule::COLUMNS {
                ensure_record_column(&conn, column, &format!("{column} {declaration}"))?;
            }
            conn.execute_batch(schedule::INDEXES)?;
            conn.execute_batch(sources::TABLES)?;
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
                    revoked_at TEXT,
                    role TEXT,
                    expires_at INTEGER
                );
                CREATE INDEX IF NOT EXISTS idx_api_tokens_user_id ON api_tokens(user_id);",
            )?;
            ensure_user_column(&conn, "email", "email TEXT")?;
            ensure_api_token_column(&conn, "role", "role TEXT")?;
            ensure_api_token_column(&conn, "expires_at", "expires_at INTEGER")?;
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
            // Prefer keeping a live `published` claim over a `draft` claim so an unpublished draft
            // with a lexicographically smaller ID never evicts a published URL.
            let duplicates: Vec<(String, String, String, String, String, String)> = {
                let mut stmt = conn.prepare(
                    "SELECT c.record_type, c.scope, c.locale, c.field, c.value, c.record_id
                     FROM slug_claims c
                     WHERE c.record_id <> (
                         SELECT c2.record_id FROM slug_claims c2
                         WHERE c2.record_type = c.record_type
                           AND c2.scope = c.scope
                           AND c2.locale = c.locale
                           AND c2.field = c.field
                           AND c2.value = c.value
                         ORDER BY CASE WHEN c2.source = 'published' THEN 0 ELSE 1 END, c2.record_id ASC
                         LIMIT 1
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
                 CREATE INDEX IF NOT EXISTS idx_slug_claims_lookup
                    ON slug_claims (record_type, field, value, source);
                 DELETE FROM slug_claim_owners WHERE record_id NOT IN (SELECT id FROM records);
                 INSERT OR IGNORE INTO slug_claim_owners
                    (record_type, scope, locale, field, value, record_id)
                 SELECT record_type, scope, locale, field, value, record_id
                 FROM slug_claims
                 ORDER BY CASE WHEN source = 'published' THEN 0 ELSE 1 END, record_id ASC;",
            )?;
            // Former slugs (ADR 0105). Triggers see every way a published claim ends or starts.
            // Created after the deduplication above, which must not add to the history.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS former_slugs (
                    record_type TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    field TEXT NOT NULL,
                    value TEXT NOT NULL,
                    record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
                    PRIMARY KEY (record_type, scope, locale, field, value)
                 );
                 CREATE INDEX IF NOT EXISTS idx_former_slugs_lookup
                    ON former_slugs (record_type, field, value);
                 CREATE INDEX IF NOT EXISTS idx_former_slugs_record ON former_slugs (record_id);
                 CREATE TRIGGER IF NOT EXISTS slug_claims_ad_former
                 AFTER DELETE ON slug_claims
                 WHEN OLD.source = 'published'
                  AND EXISTS (SELECT 1 FROM records WHERE id = OLD.record_id)
                 BEGIN
                    INSERT INTO former_slugs (record_type, scope, locale, field, value, record_id)
                    VALUES (OLD.record_type, OLD.scope, OLD.locale, OLD.field, OLD.value, OLD.record_id)
                    ON CONFLICT (record_type, scope, locale, field, value)
                    DO UPDATE SET record_id = excluded.record_id;
                 END;
                 CREATE TRIGGER IF NOT EXISTS slug_claims_ai_former
                 AFTER INSERT ON slug_claims
                 WHEN NEW.source = 'published'
                 BEGIN
                    DELETE FROM former_slugs
                    WHERE record_type = NEW.record_type AND scope = NEW.scope AND locale = NEW.locale
                      AND field = NEW.field AND value = NEW.value;
                 END;",
            )?;

            conn.execute_batch("COMMIT")?;

            Ok::<_, Box<dyn Error + Send + Sync>>(Self {
                conn: Arc::new(Mutex::new(conn)),
            })
        })
        .await?
        .map_err(Into::into)
    }

    /// Opens an existing SQLite database file in strict read-only mode without
    /// altering journal mode, creating tables, or executing startup backfills.
    ///
    /// # Errors
    ///
    /// Returns a [`crate::StorageError`] if `path` is `:memory:`, does not exist, or cannot
    /// be opened in SQLite read-only mode.
    pub async fn connect_readonly(path: &str) -> crate::StorageResult<Self> {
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
        .await?
        .map_err(Into::into)
    }

    pub(super) fn generate_id() -> Result<String, getrandom::Error> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes)?;
        let mut id = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            id.push(HEX[usize::from(byte >> 4)] as char);
            id.push(HEX[usize::from(byte & 0x0f)] as char);
        }
        Ok(id)
    }

    pub(super) fn now() -> Result<String, std::time::SystemTimeError> {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs().to_string())
    }
}

/// Stores the relation references of one revision. Written in the same transaction as the
/// revision, so the index never describes a revision that is not stored.
pub(super) fn write_revision_references(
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
#[expect(
    clippy::option_option,
    reason = "distinguishes unchecked (None) from expected-unpublished (Some(None)) and expected-revision (Some(Some(rev)))"
)]
pub(super) fn rewrite_record_in(
    conn: &Connection,
    id: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft: (&str, &[RelationReference]),
    published: Option<(&str, &[RelationReference])>,
    now: &str,
) -> crate::StorageResult<bool> {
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
    clippy::option_option,
    reason = "the migration check adds revision bump and tri-state published expectation to an already wide parameter list"
)]
pub(super) fn rewrite_translation_in(
    conn: &Connection,
    record_id: &str,
    locale: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft_json: &str,
    published_json: Option<&str>,
    now: &str,
    bump_record: bool,
) -> crate::StorageResult<bool> {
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

/// Completes a claimed idempotency key inside the caller's open SQLite transaction so
/// record creation/publication and replay persistence commit or roll back together.
///
/// Enforces ownership via `claim_token` and `status_code = 0`: if the claim expired and was
/// reclaimed by another worker, returns [`crate::StorageError::IdempotencyFenced`] so the
/// surrounding SQL transaction rolls back cleanly.
pub(super) fn complete_idempotency_in(
    tx: &rusqlite::Transaction<'_>,
    idem: &IdempotencyComplete,
    created_id: Option<&str>,
) -> crate::StorageResult<()> {
    let body = if idem.response_body.is_empty() {
        if let Some(id) = created_id {
            if idem.pending_publish {
                serde_json::json!({
                    IDEMPOTENCY_CREATED_ID_SENTINEL: id,
                    IDEMPOTENCY_PENDING_PUBLISH_SENTINEL: true,
                })
                .to_string()
            } else {
                serde_json::json!({ IDEMPOTENCY_CREATED_ID_SENTINEL: id }).to_string()
            }
        } else {
            String::new()
        }
    } else {
        idem.response_body.clone()
    };
    let updated = tx.execute(
        "UPDATE idempotency_keys
         SET status_code = ?2, response_body = ?3
         WHERE scope_key = ?1 AND status_code = 0 AND claim_token = ?4",
        params![
            &idem.scope_key,
            i64::from(idem.status_code),
            &body,
            &idem.claim_token,
        ],
    )?;
    if updated == 0 {
        return Err(crate::StorageError::IdempotencyFenced);
    }
    Ok(())
}

pub(super) fn revision_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordRevision> {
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

pub(super) fn translation_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordTranslation> {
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

pub(super) fn user_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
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

/// Reads an API token whose columns start at `first`.
pub(super) fn api_token_from_row(
    row: &rusqlite::Row<'_>,
    first: usize,
) -> rusqlite::Result<ApiToken> {
    let role: Option<String> = row.get(first + 6)?;
    // An unreadable limit must not turn into a token without one.
    let role = role
        .map(|raw| {
            Role::parse(&raw).ok_or_else(|| {
                rusqlite::Error::FromSqlConversionFailure(
                    first + 6,
                    rusqlite::types::Type::Text,
                    format!("unknown token role '{raw}'").into(),
                )
            })
        })
        .transpose()?;
    Ok(ApiToken {
        id: row.get(first)?,
        user_id: row.get(first + 1)?,
        name: row.get(first + 2)?,
        token_hash: row.get(first + 3)?,
        created_at: row.get(first + 4)?,
        revoked_at: row.get(first + 5)?,
        role,
        expires_at: row.get(first + 7)?,
    })
}

pub(super) fn webhook_delivery_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WebhookDelivery> {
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

/// JSON path of one top-level key, quoted so any key name is read as one label.
pub(super) fn sqlite_path(
    field: &str,
) -> Result<rusqlite::types::Value, Box<dyn Error + Send + Sync>> {
    if field.contains(['"', '\\']) {
        return Err(format!("field name {field:?} cannot be used in a query").into());
    }
    Ok(rusqlite::types::Value::Text(format!("$.\"{field}\"")))
}

/// A scalar as SQLite holds it in JSON: booleans are 1 and 0, numbers keep their kind.
pub(super) fn sqlite_scalar(
    value: &Value,
) -> Result<rusqlite::types::Value, Box<dyn Error + Send + Sync>> {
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
