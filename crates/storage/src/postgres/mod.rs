//! PostgreSQL storage backend, connection pool, TLS configuration and schema bootstrap.

use crate::{
    hierarchy, inspect_active_references, schedule, AccessScope, ApiToken, AppliedMigration,
    AuditEvent, AuthError, ClaimScope, ClaimSource, DuePublication, FieldAccess, InvalidReference,
    PasswordReset, Publication, Record, RecordRevision, RecordTranslation, ReferenceInspector,
    RelationReference, ReviewState, ReviewStatus, RevisionConflict, Role, RoleDefinition,
    RolePermission, Schedule, ScheduleChange, Session, SingletonExists, SlugClaim, SlugConflict,
    TrashedRecord, User,
};

use crate::{
    IdempotencyClaim, IdempotencyComplete, MigrationRewrite, PublishedManifestRow,
    PublishedManifestSnapshot, TotpRecord, WebhookDelivery, IDEMPOTENCY_CREATED_ID_SENTINEL,
    IDEMPOTENCY_IN_PROGRESS_TTL_SECS, IDEMPOTENCY_PENDING_PUBLISH_SENTINEL,
};

use crate::{PublishedSelect, RevisionRow};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tokio_postgres::config::SslMode;
use tokio_postgres::{Client, IsolationLevel, NoTls, Transaction};

mod content;
mod identity;
mod migrations;
mod roles;
mod search;
mod sources;
#[cfg(test)]
mod tests;
mod tls;
mod webhooks_forms;

/// PostgreSQL-backed implementation of Seder's storage repository traits.
pub struct PostgresRepository {
    pub(super) pool: Pool,
}

/// Validated connection pool and timeout settings for PostgreSQL (`seder-l58.12`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    /// Number of pooled PostgreSQL connections.
    pub size: usize,
    /// TCP/TLS connection timeout in milliseconds.
    pub connect_timeout_ms: u64,
    /// Per-session PostgreSQL `lock_timeout` in milliseconds.
    pub lock_timeout_ms: u64,
    /// Per-session PostgreSQL `statement_timeout` in milliseconds (`0` disables timeout).
    pub statement_timeout_ms: u64,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            size: 4,
            connect_timeout_ms: 10_000,
            lock_timeout_ms: 10_000,
            statement_timeout_ms: 30_000,
        }
    }
}

pub(super) fn parse_env_usize(
    name: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    match std::env::var(name) {
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(format!("{name} could not be read: {error}")),
        Ok(raw) => raw
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|v| (min..=max).contains(v))
            .ok_or_else(|| {
                format!("{name} must be an integer between {min} and {max}, got '{raw}'")
            }),
    }
}

pub(super) fn parse_env_u64(name: &str, default: u64, min: u64, max: u64) -> Result<u64, String> {
    match std::env::var(name) {
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(format!("{name} could not be read: {error}")),
        Ok(raw) => raw
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|v| (min..=max).contains(v))
            .ok_or_else(|| {
                format!("{name} must be an integer between {min} and {max}, got '{raw}'")
            }),
    }
}

impl PoolConfig {
    /// Reads and validates PostgreSQL pool settings from environment variables.
    ///
    /// # Errors
    ///
    /// Returns an error message if any `SEDER_POSTGRES_*` environment variable is unreadable
    /// or outside its permitted integer range.
    pub fn from_env() -> Result<Self, String> {
        let defaults = Self::default();
        Ok(Self {
            size: parse_env_usize("SEDER_POSTGRES_POOL_SIZE", defaults.size, 1, 128)?,
            connect_timeout_ms: parse_env_u64(
                "SEDER_POSTGRES_CONNECT_TIMEOUT_MS",
                defaults.connect_timeout_ms,
                100,
                120_000,
            )?,
            lock_timeout_ms: parse_env_u64(
                "SEDER_POSTGRES_LOCK_TIMEOUT_MS",
                defaults.lock_timeout_ms,
                50,
                600_000,
            )?,
            statement_timeout_ms: parse_env_u64(
                "SEDER_POSTGRES_STATEMENT_TIMEOUT_MS",
                defaults.statement_timeout_ms,
                0,
                3_600_000,
            )?,
        })
    }

    /// Reads PostgreSQL pool settings for maintenance CLI commands (`migrate`, `verify`,
    /// `content export|import`, `roles export|import`, `reindex-search`).
    ///
    /// Disables `statement_timeout` (`0`) by default so large offline migrations or
    /// verifications are not aborted by the 30-second HTTP request timeout, while still
    /// honouring an explicit `SEDER_POSTGRES_STATEMENT_TIMEOUT_MS` override.
    ///
    /// # Errors
    ///
    /// Returns an error message if any `SEDER_POSTGRES_*` environment variable is invalid.
    pub fn for_maintenance_from_env() -> Result<Self, String> {
        let mut config = Self::from_env()?;
        if std::env::var("SEDER_POSTGRES_STATEMENT_TIMEOUT_MS").is_err() {
            config.statement_timeout_ms = 0;
        }
        Ok(config)
    }
}

/// Validates PostgreSQL pool and TLS environment variables at startup without connecting.
///
/// # Errors
///
/// Returns an error message if pool limits or `SEDER_POSTGRES_CA_CERT` cannot be parsed.
pub fn validate_pool_env() -> Result<(), String> {
    PoolConfig::from_env()?;
    tls::client_config_from_env().map_err(|error| error.to_string())?;
    Ok(())
}

/// Creates an isolated PostgreSQL schema for integration tests and returns a `postgresql://`
/// URI scoped to that schema via `options=-c%20search_path%3D<schema_name>`.
///
/// # Errors
///
/// Returns a [`crate::StorageError`] if `schema_name` is invalid, connecting fails, or
/// `CREATE SCHEMA` fails.
pub async fn create_isolated_schema(
    connection_string: &str,
    schema_name: &str,
) -> crate::StorageResult<String> {
    if schema_name.is_empty()
        || !schema_name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(crate::StorageError::from(format!(
            "invalid PostgreSQL schema name '{schema_name}'"
        )));
    }
    let client = open_connection(connection_string, PoolConfig::default(), false).await?;
    client
        .batch_execute(&format!("CREATE SCHEMA IF NOT EXISTS {schema_name}"))
        .await?;
    let sep = if connection_string.contains('?') {
        '&'
    } else {
        '?'
    };
    Ok(format!(
        "{connection_string}{sep}options=-c%20search_path%3D{schema_name}"
    ))
}

/// Idle interval after which a pooled PostgreSQL connection is probed with an empty query
/// before reuse so half-open firewall/load-balancer drops are replaced transparently.
const IDLE_PING_INTERVAL: Duration = Duration::from_secs(30);
const IDLE_PING_TIMEOUT: Duration = Duration::from_secs(2);
const TCP_KEEPALIVES_IDLE: Duration = Duration::from_secs(30);

pub(super) async fn open_connection(
    connection_string: &str,
    config: PoolConfig,
    readonly: bool,
) -> Result<Client, Box<dyn Error + Send + Sync>> {
    let mut pg_config: tokio_postgres::Config = connection_string.parse()?;
    let timeout = Duration::from_millis(config.connect_timeout_ms);
    pg_config.connect_timeout(timeout);
    pg_config.keepalives(true);
    pg_config.keepalives_idle(TCP_KEEPALIVES_IDLE);

    let client = if pg_config.get_ssl_mode() == SslMode::Disable {
        let (client, connection) = tokio::time::timeout(timeout, pg_config.connect(NoTls))
            .await
            .map_err(|_| {
                format!(
                    "timed out connecting to PostgreSQL after {}ms",
                    config.connect_timeout_ms
                )
            })??;
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                eprintln!("PostgreSQL connection error: {e}");
            }
        });
        client
    } else {
        let tls = tls::RustlsMakeTlsConnect::from_env()?;
        let (client, connection) = tokio::time::timeout(timeout, pg_config.connect(tls))
            .await
            .map_err(|_| {
                format!(
                    "timed out connecting to PostgreSQL after {}ms",
                    config.connect_timeout_ms
                )
            })??;
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                eprintln!("PostgreSQL connection error: {e}");
            }
        });
        client
    };
    let readonly_clause = if readonly {
        " SET default_transaction_read_only = on;"
    } else {
        ""
    };
    client
        .batch_execute(&format!(
            "SET lock_timeout = '{}ms'; SET statement_timeout = '{}ms';{readonly_clause}",
            config.lock_timeout_ms, config.statement_timeout_ms
        ))
        .await?;
    Ok(client)
}

pub(super) struct PooledClient {
    client: Client,
    last_used: Instant,
}

impl PooledClient {
    pub(super) fn new(client: Client) -> Self {
        Self {
            client,
            last_used: Instant::now(),
        }
    }
}

pub(super) struct PoolGuard<'a>(tokio::sync::MutexGuard<'a, PooledClient>);

impl Deref for PoolGuard<'_> {
    type Target = Client;

    fn deref(&self) -> &Self::Target {
        &self.0.client
    }
}

impl DerefMut for PoolGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0.client
    }
}

/// A fixed-size health-checked set of connections (`seder-l58.12`, `seder-l58.13`, `seder-rmc.1`).
/// A request takes the first free connection, starting from a rotating index.
/// Closed connections and stale idle connections that fail a lightweight ping are
/// transparently replaced before use.
pub(super) struct Pool {
    connection_string: String,
    config: PoolConfig,
    readonly: bool,
    clients: Vec<Mutex<PooledClient>>,
    next: std::sync::atomic::AtomicUsize,
}

impl Pool {
    pub(super) async fn get(&self) -> Result<PoolGuard<'_>, Box<dyn Error + Send + Sync>> {
        let len = self.clients.len();
        let start = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % len;
        let mut guard = None;
        for offset in 0..len {
            if let Ok(found) = self.clients[(start + offset) % len].try_lock() {
                guard = Some(found);
                break;
            }
        }
        let mut guard = match guard {
            Some(found) => found,
            None => self.clients[start].lock().await,
        };
        let needs_replace = if guard.client.is_closed() {
            true
        } else if guard.last_used.elapsed() >= IDLE_PING_INTERVAL {
            !matches!(
                tokio::time::timeout(IDLE_PING_TIMEOUT, guard.client.simple_query("")).await,
                Ok(Ok(_))
            )
        } else {
            false
        };
        if needs_replace {
            let fresh =
                open_connection(&self.connection_string, self.config, self.readonly).await?;
            guard.client = fresh;
        }
        guard.last_used = Instant::now();
        Ok(PoolGuard(guard))
    }
}

/// Replaces one source's slug claims for a record inside the caller's transaction.
/// The table lock serialises claim writers so the existence check cannot race.
/// Stores one webhook delivery inside the caller's transaction, so it commits or rolls
/// back with the change that caused it.
pub(super) async fn insert_webhook_delivery(
    transaction: &Transaction<'_>,
    delivery: &WebhookDelivery,
) -> crate::StorageResult<()> {
    transaction
        .execute(
            "INSERT INTO webhook_deliveries
                (webhook, url, event, body, signature, status, attempts, last_error,
                 next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            &[
                &delivery.webhook,
                &delivery.url,
                &delivery.event,
                &delivery.body,
                &delivery.signature,
                &delivery.status,
                &delivery.attempts,
                &delivery.last_error,
                &delivery.next_attempt_at,
                &delivery.created_at,
                &delivery.updated_at,
                &delivery.subject,
                &delivery.signature_v2,
                &delivery.signed_at,
            ],
        )
        .await?;
    Ok(())
}

/// Stores one audit event inside the caller's transaction so an audit insert failure
/// rolls back the mutation that produced it.
pub(super) async fn insert_audit_event(
    transaction: &Transaction<'_>,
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
    transaction
        .execute(
            "INSERT INTO audit_events (id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &event.id,
                &event.timestamp,
                &event.actor_id,
                &event.actor_username,
                &event.action,
                &event.resource_type,
                &resource_id,
                &details_json,
            ],
        )
        .await?;
    Ok(())
}

pub(super) async fn write_slug_claims(
    transaction: &Transaction<'_>,
    record_id: &str,
    scope: &str,
    locale: Option<&str>,
    source: &str,
    claims: &[SlugClaim],
) -> crate::StorageResult<()> {
    let record_type: String = transaction
        .query_one("SELECT type FROM records WHERE id = $1", &[&record_id])
        .await?
        .get(0);
    transaction
        .execute(
            "DELETE FROM slug_claims
             WHERE record_id = $1 AND scope = $2 AND source = $3 AND ($4::TEXT IS NULL OR locale = $4)",
            &[&record_id, &scope, &source, &locale],
        )
        .await?;
    for claim in claims {
        transaction
            .execute(
                "INSERT INTO slug_claim_owners (record_type, scope, locale, field, value, record_id)
                 VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
                &[
                    &record_type,
                    &scope,
                    &claim.locale,
                    &claim.field,
                    &claim.value,
                    &record_id,
                ],
            )
            .await?;
        let owner: String = transaction
            .query_one(
                "SELECT record_id FROM slug_claim_owners
                 WHERE record_type = $1 AND scope = $2 AND locale = $3 AND field = $4 AND value = $5",
                &[
                    &record_type,
                    &scope,
                    &claim.locale,
                    &claim.field,
                    &claim.value,
                ],
            )
            .await?
            .get(0);
        if owner != record_id {
            return Err(crate::StorageError::from(SlugConflict {
                field: claim.field.clone(),
                value: claim.value.clone(),
            }));
        }
        transaction
            .execute(
                "INSERT INTO slug_claims (record_type, scope, locale, field, value, source, record_id)
                 VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
                &[&record_type, &scope, &claim.locale, &claim.field, &claim.value, &source, &record_id],
            )
            .await?;
    }
    Ok(())
}

/// Publishing a translation copies its draft claims to the published source.
pub(super) async fn copy_translation_claims(
    transaction: &Transaction<'_>,
    record_id: &str,
    locale: &str,
) -> crate::StorageResult<()> {
    transaction
        .execute(
            "DELETE FROM slug_claims
             WHERE record_id = $1 AND scope = 'translation' AND locale = $2 AND source = 'published'",
            &[&record_id, &locale],
        )
        .await?;
    transaction
        .execute(
            "INSERT INTO slug_claims (record_type, scope, locale, field, value, source, record_id)
             SELECT record_type, scope, locale, field, value, 'published', record_id FROM slug_claims
             WHERE record_id = $1 AND scope = 'translation' AND locale = $2 AND source = 'draft'",
            &[&record_id, &locale],
        )
        .await?;
    Ok(())
}

pub(super) async fn check_relation_targets(
    transaction: &Transaction<'_>,
    references: Vec<RelationReference>,
) -> crate::StorageResult<()> {
    // Lock before reading the targets. Filtered writes must also exclude
    // concurrent target edits until the source write is committed.
    let lock = if references
        .iter()
        .any(|reference| !reference.filter.is_empty())
    {
        "LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE"
    } else {
        "LOCK TABLE records IN ROW EXCLUSIVE MODE"
    };
    transaction.execute(lock, &[]).await?;
    for reference in references {
        let target = transaction
            .query_opt(
                "SELECT type, data FROM records WHERE id = $1 AND deleted_at IS NULL",
                &[&reference.target_id],
            )
            .await?;
        let Some(target) = target.filter(|row| row.get::<_, &str>(0) == reference.target_type)
        else {
            return Err(crate::StorageError::from(InvalidReference(reference)));
        };
        if !reference.filter.is_empty()
            && !reference.matches_filter(&serde_json::from_str(target.get::<_, &str>(1))?)
        {
            return Err(crate::StorageError::from(InvalidReference(reference)));
        }
    }
    Ok(())
}

const TRASH_SELECT: &str = "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by, deleted_at, deleted_by FROM records";

pub(super) fn trashed_from_row(
    row: &tokio_postgres::Row,
) -> Result<TrashedRecord, serde_json::Error> {
    let data: String = row.get(2);
    Ok(TrashedRecord {
        record: Record {
            id: row.get(0),
            record_type: row.get(1),
            data: serde_json::from_str(&data)?,
            created_at: row.get(3),
            updated_at: row.get(4),
            locale: row.get(5),
            base_id: row.get(6),
            revision: row.get(7),
            created_by: row.get(8),
        },
        deleted_at: row.get(9),
        deleted_by: row.get(10),
    })
}

pub(super) fn parent_graph(
    rows: Vec<tokio_postgres::Row>,
    field: &str,
) -> Result<HashMap<String, Vec<String>>, serde_json::Error> {
    let mut graph = HashMap::new();
    for row in rows {
        hierarchy::add_edges(
            &mut graph,
            row.get(0),
            [row.get(1), row.get(2), row.get(3)],
            field,
        )?;
    }
    Ok(graph)
}

pub(super) async fn check_inbound_references(
    transaction: &Transaction<'_>,
    id: &str,
    inspector: &ReferenceInspector,
) -> crate::StorageResult<()> {
    let Some(target) = transaction
        .query_opt("SELECT type FROM records WHERE id = $1", &[&id])
        .await?
    else {
        return Ok(());
    };
    let target_type: String = target.get(0);
    let mut cursor: Option<String> = None;
    loop {
        let records = transaction
            .query(
                "SELECT r.id, r.type, r.data, v.data
             FROM records r LEFT JOIN record_revisions v
               ON v.record_id = r.id AND v.revision = r.published_revision
             WHERE r.id <> $1 AND r.deleted_at IS NULL AND ($2::TEXT IS NULL OR r.id > $2)
             ORDER BY r.id LIMIT 100",
                &[&id, &cursor],
            )
            .await?;
        for row in &records {
            inspect_active_references(
                inspector,
                &target_type,
                row.get(0),
                row.get(1),
                row.get(2),
                row.get(3),
            )?;
        }
        let Some(last) = records.last() else {
            break;
        };
        cursor = Some(last.get(0));
    }
    let t_rows = transaction
        .query(
            "SELECT t.record_id, r.type, t.data, t.published_data
             FROM record_translations t
             JOIN records r ON r.id = t.record_id
             WHERE t.record_id <> $1 AND r.deleted_at IS NULL
             ORDER BY t.record_id, t.locale",
            &[&id],
        )
        .await?;
    for row in t_rows {
        let draft: String = row.get(2);
        let published: Option<String> = row.get(3);
        inspect_active_references(
            inspector,
            &target_type,
            &row.get::<_, String>(0),
            &row.get::<_, String>(1),
            &draft,
            published.as_deref(),
        )?;
    }
    Ok(())
}

/// Advisory lock key serialising schema initialisation ("seder" in ASCII).
/// Namespace key for per-schema startup bootstrap advisory locks (`pg_advisory_lock(int4, int4)`).
const INIT_LOCK_NS: i32 = 0x7365_6465;

impl PostgresRepository {
    /// Connects to PostgreSQL using pool settings from [`PoolConfig::from_env`] and ensures
    /// schema tables, indexes and startup backfills are initialised.
    ///
    /// # Errors
    ///
    /// Returns a [`crate::StorageError`] if pool configuration is invalid, connecting fails,
    /// or schema initialisation fails.
    pub async fn connect(connection_string: &str) -> crate::StorageResult<Self> {
        let config = PoolConfig::from_env()?;
        Self::connect_with_config(connection_string, config).await
    }

    /// Connects to PostgreSQL with an explicit [`PoolConfig`] and runs idempotent schema
    /// initialisation under a per-schema advisory lock.
    ///
    /// # Errors
    ///
    /// Returns a [`crate::StorageError`] if opening pooled connections or running startup DDL fails.
    #[expect(
        clippy::too_many_lines,
        reason = "runs idempotent PostgreSQL DDL and startup backfills under one advisory lock"
    )]
    pub async fn connect_with_config(
        connection_string: &str,
        config: PoolConfig,
    ) -> crate::StorageResult<Self> {
        let client = open_connection(connection_string, config, false).await?;
        let mut extra = Vec::with_capacity(config.size.saturating_sub(1));
        for _ in 1..config.size {
            let more = open_connection(connection_string, config, false).await?;
            extra.push(Mutex::new(PooledClient::new(more)));
        }

        // Concurrent first opens race on the catalogue (`CREATE TABLE IF NOT
        // EXISTS` is not atomic), so one connection initialises at a time.
        // The session lock is released below, or with the connection on error.
        client
            .execute(
                "SELECT pg_advisory_lock($1, hashtext(current_schema()))",
                &[&INIT_LOCK_NS],
            )
            .await?;

        client
            .execute(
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
                &[],
            )
            .await?;

        // ponytail: ALTER TABLE for existing DBs - safe to run, errors ignored
        let _ = client
            .execute(
                "ALTER TABLE webhook_deliveries ADD COLUMN IF NOT EXISTS subject TEXT",
                &[],
            )
            .await;
        let _ = client
            .execute(
                "ALTER TABLE webhook_deliveries ADD COLUMN IF NOT EXISTS signature_v2 TEXT",
                &[],
            )
            .await;
        let _ = client
            .execute(
                "ALTER TABLE webhook_deliveries ADD COLUMN IF NOT EXISTS signed_at BIGINT",
                &[],
            )
            .await;
        let _ = client
            .execute(
                "ALTER TABLE role_permissions ADD COLUMN IF NOT EXISTS approve_scope TEXT NOT NULL DEFAULT 'none'",
                &[],
            )
            .await;
        let _ = client
            .execute(
                "ALTER TABLE role_permissions ADD COLUMN IF NOT EXISTS request_review_scope TEXT NOT NULL DEFAULT 'none'",
                &[],
            )
            .await;
        let _ = client
            .execute(
                "ALTER TABLE records ADD COLUMN IF NOT EXISTS locale TEXT",
                &[],
            )
            .await;
        let _ = client
            .execute(
                "ALTER TABLE records ADD COLUMN IF NOT EXISTS base_id TEXT",
                &[],
            )
            .await;

        // In the collation every listing orders by, so a page of a type is read without
        // sorting the whole type.
        client
            .batch_execute(
                "CREATE INDEX IF NOT EXISTS idx_records_type_id ON records(type, id COLLATE \"C\");
                 DROP INDEX IF EXISTS idx_records_type;",
            )
            .await?;

        client
            .execute(
                "ALTER TABLE records ADD COLUMN IF NOT EXISTS revision BIGINT NOT NULL DEFAULT 1",
                &[],
            )
            .await?;
        client
            .execute(
                "ALTER TABLE records ADD COLUMN IF NOT EXISTS published_revision BIGINT",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE TABLE IF NOT EXISTS record_revisions (
                    record_id TEXT NOT NULL,
                    revision BIGINT NOT NULL,
                    data TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    PRIMARY KEY (record_id, revision)
                )",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE TABLE IF NOT EXISTS record_reviews (
                    record_id TEXT PRIMARY KEY,
                    revision BIGINT NOT NULL,
                    status TEXT NOT NULL,
                    requested_by TEXT,
                    decided_by TEXT,
                    note TEXT,
                    updated_at TEXT NOT NULL
                )",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE TABLE IF NOT EXISTS record_revision_references (
                    record_id TEXT NOT NULL,
                    revision BIGINT NOT NULL,
                    path TEXT NOT NULL,
                    target_type TEXT NOT NULL,
                    target_id TEXT NOT NULL
                )",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE INDEX IF NOT EXISTS record_revision_references_target
                    ON record_revision_references (target_type, target_id, record_id, revision)",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE INDEX IF NOT EXISTS record_revision_references_revision
                    ON record_revision_references (record_id, revision)",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE TABLE IF NOT EXISTS slug_claims (
                    record_type TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    field TEXT NOT NULL,
                    value TEXT NOT NULL,
                    source TEXT NOT NULL,
                    record_id TEXT NOT NULL,
                    PRIMARY KEY (record_type, scope, locale, field, value, source, record_id)
                )",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_slug_claims_record ON slug_claims(record_id)",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE TABLE IF NOT EXISTS slug_claim_owners (
                    record_type TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    field TEXT NOT NULL,
                    value TEXT NOT NULL,
                    record_id TEXT NOT NULL,
                    PRIMARY KEY (record_type, scope, locale, field, value)
                )",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_slug_claim_owners_record
                    ON slug_claim_owners(record_id)",
                &[],
            )
            .await?;
        // Deduplicate any legacy cross-record slug_claims before enforcing the unique index.
        // Prefer keeping a live `published` claim over a `draft` claim so an unpublished draft
        // with a lexicographically smaller ID never evicts a published URL.
        let dup_rows = client
            .query(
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
                &[],
            )
            .await?;
        for row in &dup_rows {
            let rt: String = row.get(0);
            let sc: String = row.get(1);
            let loc: String = row.get(2);
            let fld: String = row.get(3);
            let val: String = row.get(4);
            let rid: String = row.get(5);
            eprintln!(
                "Deduplicated legacy slug_claim on {rt}.{fld}='{val}' ({sc}, locale='{loc}'): dropped record '{rid}'"
            );
            client
                .execute(
                    "DELETE FROM slug_claims
                     WHERE record_type = $1 AND scope = $2 AND locale = $3
                       AND field = $4 AND value = $5 AND record_id = $6",
                    &[&rt, &sc, &loc, &fld, &val, &rid],
                )
                .await?;
        }
        client
            .execute(
                "CREATE UNIQUE INDEX IF NOT EXISTS idx_slug_claims_unique_source
                    ON slug_claims (record_type, scope, locale, field, value, source)",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_slug_claims_lookup
                    ON slug_claims (record_type, field, value, source)",
                &[],
            )
            .await?;
        client
            .execute(
                "INSERT INTO slug_claim_owners (record_type, scope, locale, field, value, record_id)
                 SELECT DISTINCT ON (record_type, scope, locale, field, value)
                    record_type, scope, locale, field, value, record_id
                 FROM slug_claims
                 ORDER BY record_type, scope, locale, field, value,
                    CASE WHEN source = 'published' THEN 0 ELSE 1 END, record_id ASC
                 ON CONFLICT DO NOTHING",
                &[],
            )
            .await?;
        client
            .batch_execute(
                "CREATE OR REPLACE FUNCTION seder_cleanup_slug_claim_owner() RETURNS TRIGGER AS $$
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
                    RETURN OLD;
                END;
                $$ LANGUAGE plpgsql;
                DROP TRIGGER IF EXISTS slug_claims_ad_owner ON slug_claims;
                CREATE TRIGGER slug_claims_ad_owner
                AFTER DELETE ON slug_claims
                FOR EACH ROW EXECUTE FUNCTION seder_cleanup_slug_claim_owner();",
            )
            .await?;
        client
            .execute(
                "CREATE TABLE IF NOT EXISTS record_translations (
                    record_id TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    data TEXT NOT NULL,
                    revision BIGINT NOT NULL DEFAULT 1,
                    published_revision BIGINT,
                    published_data TEXT,
                    updated_at TEXT NOT NULL,
                    PRIMARY KEY (record_id, locale)
                )",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_record_translations_locale
                    ON record_translations(locale)",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE TABLE IF NOT EXISTS audit_events (
                    id TEXT PRIMARY KEY,
                    timestamp TEXT NOT NULL,
                    actor_id TEXT,
                    actor_username TEXT NOT NULL,
                    action TEXT NOT NULL,
                    resource_type TEXT NOT NULL,
                    resource_id TEXT NOT NULL,
                    details TEXT NOT NULL
                )",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE TABLE IF NOT EXISTS idempotency_keys (
                    scope_key TEXT PRIMARY KEY,
                    request_hash TEXT NOT NULL,
                    status_code INTEGER NOT NULL,
                    response_body TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    claim_token TEXT NOT NULL DEFAULT ''
                )",
                &[],
            )
            .await?;
        client
            .execute(
                "ALTER TABLE idempotency_keys ADD COLUMN IF NOT EXISTS claim_token TEXT NOT NULL DEFAULT ''",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_idempotency_keys_created_at
                 ON idempotency_keys(created_at)",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_audit_events_timestamp
                    ON audit_events(timestamp DESC, id DESC)",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE TABLE IF NOT EXISTS schema_migrations (
                    id TEXT PRIMARY KEY,
                    checksum TEXT NOT NULL,
                    applied_at TEXT NOT NULL
                )",
                &[],
            )
            .await?;

        // Ensure `records_search` includes the `locale` column in its primary key.
        // Since it is a derived index rebuilt on startup, recreate if upgrading.
        let search_exists: bool = client
            .query_one(
                "SELECT EXISTS(
                    SELECT 1 FROM information_schema.tables
                    WHERE table_schema = current_schema() AND table_name = 'records_search'
                )",
                &[],
            )
            .await?
            .get(0);
        if search_exists {
            let has_locale: bool = client
                .query_one(
                    "SELECT EXISTS(
                        SELECT 1 FROM information_schema.columns
                        WHERE table_schema = current_schema()
                          AND table_name = 'records_search'
                          AND column_name = 'locale'
                    )",
                    &[],
                )
                .await?
                .get(0);
            if !has_locale {
                client
                    .execute("DROP TABLE IF EXISTS records_search", &[])
                    .await?;
            }
        }

        client
            .execute(
                "CREATE TABLE IF NOT EXISTS records_search (
                    record_id TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL DEFAULT '',
                    record_type TEXT NOT NULL,
                    title TEXT NOT NULL,
                    body TEXT NOT NULL,
                    search_vector tsvector NOT NULL,
                    PRIMARY KEY (record_id, scope, locale)
                )",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_records_search_vector
                    ON records_search USING GIN (search_vector)",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE TABLE IF NOT EXISTS form_submissions (
                    id TEXT PRIMARY KEY,
                    form_key TEXT NOT NULL,
                    data TEXT NOT NULL,
                    status TEXT NOT NULL DEFAULT 'unread',
                    submitted_at TEXT NOT NULL,
                    ip_hash TEXT
                )",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_form_submissions_form_status
                    ON form_submissions(form_key, status, submitted_at DESC)",
                &[],
            )
            .await?;

        client
            .execute(
                "ALTER TABLE records ADD COLUMN IF NOT EXISTS created_by TEXT",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE TABLE IF NOT EXISTS roles (
                    slug TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    description TEXT NOT NULL DEFAULT '',
                    is_system BOOLEAN NOT NULL DEFAULT FALSE,
                    is_admin BOOLEAN NOT NULL DEFAULT FALSE,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                )",
                &[],
            )
            .await?;

        client
            .execute(
                "CREATE TABLE IF NOT EXISTS role_permissions (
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
                )",
                &[],
            )
            .await?;

        client
            .execute(
                "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at) VALUES
                    ('admin', 'Administrator', 'Full access to content, schema settings, roles, and user accounts.', TRUE, TRUE, '0', '0'),
                    ('editor', 'Editor', 'Creates, edits, and publishes content records.', TRUE, FALSE, '0', '0'),
                    ('viewer', 'Viewer', 'Read-only access to drafts and the editorial workspace.', TRUE, FALSE, '0', '0')
                 ON CONFLICT (slug) DO NOTHING",
                &[],
            )
            .await?;

        client
            .execute(
                r"
            CREATE TABLE IF NOT EXISTS schema_metadata (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )
            ",
                &[],
            )
            .await?;

        // Once only, as in SQLite: run on every start it would recreate a deleted revision row
        // from the current draft, and that draft would then be served as the published copy.
        let revisions_backfilled = client
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM schema_metadata WHERE key = 'revision_rows_v1')",
                &[],
            )
            .await?
            .get::<_, bool>(0);
        if !revisions_backfilled {
            client
                .execute(
                    "INSERT INTO record_revisions (record_id, revision, data, created_at)
                     SELECT r.id, r.revision, r.data, r.updated_at FROM records r
                     WHERE NOT EXISTS (SELECT 1 FROM record_revisions v WHERE v.record_id = r.id AND v.revision = r.revision)",
                    &[],
                )
                .await?;
            client
                .execute(
                    "INSERT INTO schema_metadata (key, value) VALUES ('revision_rows_v1', 'done')",
                    &[],
                )
                .await?;
        }

        // A record that points at a published revision with no stored row is corrupt. Start
        // stops rather than serve some other revision in its place.
        let missing: i64 = client
            .query_one(
                "SELECT COUNT(*) FROM records r
                 WHERE r.published_revision IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM record_revisions v
                                   WHERE v.record_id = r.id AND v.revision = r.published_revision)",
                &[],
            )
            .await?
            .get(0);
        if missing > 0 {
            return Err(format!(
                "{missing} record(s) point at a published revision that is not stored; restore the database from a backup"
            )
            .into());
        }

        // Content rows must belong to a record. Remove rows left behind before this change,
        // then make the reference a foreign key: a write for a purged record is refused by
        // the database, whichever code path issues it.
        for (table, constraint) in [
            ("record_revisions", "record_revisions_record_fk"),
            ("record_translations", "record_translations_record_fk"),
            ("record_reviews", "record_reviews_record_fk"),
            ("slug_claims", "slug_claims_record_fk"),
        ] {
            client
                .execute(
                    &format!(
                        "DELETE FROM {table} t WHERE NOT EXISTS (SELECT 1 FROM records r WHERE r.id = t.record_id)"
                    ),
                    &[],
                )
                .await?;
            client
                .execute(
                    &format!(
                        "DO $$ BEGIN
                           IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '{constraint}' AND conrelid = to_regclass('{table}')) THEN
                             ALTER TABLE {table} ADD CONSTRAINT {constraint}
                               FOREIGN KEY (record_id) REFERENCES records(id) ON DELETE CASCADE;
                           END IF;
                         END $$"
                    ),
                    &[],
                )
                .await?;
        }
        // Former slugs (ADR 0105). Triggers see every way a published claim ends or starts.
        // Created after the deduplication above, which must not add to the history.
        client
            .batch_execute(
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
                 CREATE OR REPLACE FUNCTION seder_remember_former_slug() RETURNS TRIGGER AS $$
                 BEGIN
                    INSERT INTO former_slugs (record_type, scope, locale, field, value, record_id)
                    SELECT OLD.record_type, OLD.scope, OLD.locale, OLD.field, OLD.value, OLD.record_id
                    WHERE EXISTS (SELECT 1 FROM records WHERE id = OLD.record_id)
                    ON CONFLICT (record_type, scope, locale, field, value)
                    DO UPDATE SET record_id = EXCLUDED.record_id;
                    RETURN NULL;
                 END;
                 $$ LANGUAGE plpgsql;
                 CREATE OR REPLACE FUNCTION seder_forget_live_slug() RETURNS TRIGGER AS $$
                 BEGIN
                    DELETE FROM former_slugs
                    WHERE record_type = NEW.record_type AND scope = NEW.scope AND locale = NEW.locale
                      AND field = NEW.field AND value = NEW.value;
                    RETURN NULL;
                 END;
                 $$ LANGUAGE plpgsql;
                 DROP TRIGGER IF EXISTS slug_claims_ad_former ON slug_claims;
                 CREATE TRIGGER slug_claims_ad_former
                 AFTER DELETE ON slug_claims
                 FOR EACH ROW WHEN (OLD.source = 'published')
                 EXECUTE FUNCTION seder_remember_former_slug();
                 DROP TRIGGER IF EXISTS slug_claims_ai_former ON slug_claims;
                 CREATE TRIGGER slug_claims_ai_former
                 AFTER INSERT ON slug_claims
                 FOR EACH ROW WHEN (NEW.source = 'published')
                 EXECUTE FUNCTION seder_forget_live_slug();",
            )
            .await?;
        let migration = client
            .query_opt(
                "SELECT value FROM schema_metadata WHERE key = 'publication_migration_v1'",
                &[],
            )
            .await?;
        if migration.is_none() {
            client
                .execute(
                    "UPDATE records SET published_revision = revision WHERE published_revision IS NULL",
                    &[],
                )
                .await?;
            client
                .execute(
                    "INSERT INTO schema_metadata (key, value) VALUES ('publication_migration_v1', 'done')",
                    &[],
                )
                .await?;
        }

        for column in [
            "first_published_at",
            "last_published_at",
            "deleted_at",
            "deleted_by",
        ] {
            client
                .execute(
                    &format!("ALTER TABLE records ADD COLUMN IF NOT EXISTS {column} TEXT"),
                    &[],
                )
                .await?;
        }
        for (column, declaration) in schedule::COLUMNS {
            client
                .execute(
                    &format!("ALTER TABLE records ADD COLUMN IF NOT EXISTS {column} {declaration}"),
                    &[],
                )
                .await?;
        }
        // Upgrade legacy 32-bit INTEGER revision columns to BIGINT idempotently (`seder-l58.11`).
        for (table, column) in [
            ("records", "revision"),
            ("records", "published_revision"),
            ("records", "scheduled_revision"),
            ("record_revisions", "revision"),
            ("record_reviews", "revision"),
            ("record_revision_references", "revision"),
        ] {
            let is_integer: bool = client
                .query_one(
                    "SELECT EXISTS(
                        SELECT 1 FROM information_schema.columns
                        WHERE table_schema = current_schema()
                          AND table_name = $1
                          AND column_name = $2
                          AND data_type = 'integer'
                    )",
                    &[&table, &column],
                )
                .await?
                .get(0);
            if is_integer {
                client
                    .execute(
                        &format!("ALTER TABLE {table} ALTER COLUMN {column} TYPE BIGINT"),
                        &[],
                    )
                    .await?;
            }
        }
        client.batch_execute(schedule::INDEXES).await?;
        client.batch_execute(sources::TABLES).await?;
        // Records published before these columns existed take the time their
        // published revision was saved; the exact publication time is unknown.
        client
            .execute(
                "UPDATE records r SET first_published_at = v.created_at, last_published_at = v.created_at
                 FROM record_revisions v
                 WHERE v.record_id = r.id AND v.revision = r.published_revision
                   AND r.first_published_at IS NULL",
                &[],
            )
            .await?;
        client
            .batch_execute(
                "CREATE TABLE IF NOT EXISTS users (
                    id TEXT PRIMARY KEY,
                    username TEXT NOT NULL UNIQUE,
                    password_hash TEXT NOT NULL,
                    role TEXT NOT NULL,
                    active BOOLEAN NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS sessions (
                    token_hash TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    csrf_token TEXT NOT NULL,
                    expires_at BIGINT NOT NULL,
                    created_at BIGINT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);
                CREATE TABLE IF NOT EXISTS password_resets (
                    token_hash TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    expires_at BIGINT NOT NULL,
                    used_at BIGINT,
                    created_at BIGINT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_password_resets_user_id ON password_resets(user_id);
                CREATE TABLE IF NOT EXISTS user_totp (
                    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                    secret TEXT NOT NULL,
                    confirmed BOOLEAN NOT NULL DEFAULT FALSE,
                    last_step BIGINT NOT NULL DEFAULT -1,
                    created_at BIGINT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS totp_recovery_codes (
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    code_hash TEXT NOT NULL,
                    used_at BIGINT,
                    PRIMARY KEY (user_id, code_hash)
                );
                CREATE TABLE IF NOT EXISTS login_challenges (
                    token_hash TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    expires_at BIGINT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS webhook_deliveries (
                    id BIGSERIAL PRIMARY KEY,
                    webhook TEXT NOT NULL,
                    url TEXT NOT NULL,
                    event TEXT NOT NULL,
                    body TEXT NOT NULL,
                    signature TEXT,
                    status TEXT NOT NULL,
                    attempts BIGINT NOT NULL DEFAULT 0,
                    last_error TEXT,
                    next_attempt_at BIGINT NOT NULL,
                    created_at BIGINT NOT NULL,
                    updated_at BIGINT NOT NULL,
                    subject TEXT,
                    signature_v2 TEXT,
                    signed_at BIGINT
                );
                CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_subject
                    ON webhook_deliveries(subject);
                CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_due
                    ON webhook_deliveries(status, next_attempt_at);
                ALTER TABLE users ADD COLUMN IF NOT EXISTS email TEXT;
                CREATE UNIQUE INDEX IF NOT EXISTS idx_users_email ON users(email) WHERE email IS NOT NULL;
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
                    expires_at BIGINT
                );
                ALTER TABLE api_tokens ADD COLUMN IF NOT EXISTS role TEXT;
                ALTER TABLE api_tokens ADD COLUMN IF NOT EXISTS expires_at BIGINT;
                CREATE INDEX IF NOT EXISTS idx_api_tokens_user_id ON api_tokens(user_id);",
            )
            .await?;
        client
            .execute(
                "SELECT pg_advisory_unlock($1, hashtext(current_schema()))",
                &[&INIT_LOCK_NS],
            )
            .await?;

        let mut clients = vec![Mutex::new(PooledClient::new(client))];
        clients.extend(extra);
        Ok(Self {
            pool: Pool {
                connection_string: connection_string.to_string(),
                config,
                readonly: false,
                clients,
                next: std::sync::atomic::AtomicUsize::new(0),
            },
        })
    }

    /// Opens PostgreSQL connections with `default_transaction_read_only = on` without
    /// acquiring the initialisation advisory lock or executing DDL/backfill statements.
    ///
    /// # Errors
    ///
    /// Returns a [`crate::StorageError`] if pool configuration is invalid or connecting fails.
    pub async fn connect_readonly(connection_string: &str) -> crate::StorageResult<Self> {
        let config = PoolConfig::from_env()?;
        Self::connect_readonly_with_config(connection_string, config).await
    }

    /// Opens read-only PostgreSQL connections with an explicit [`PoolConfig`] without
    /// executing DDL or startup backfills.
    ///
    /// # Errors
    ///
    /// Returns a [`crate::StorageError`] if opening pooled read-only connections fails.
    pub async fn connect_readonly_with_config(
        connection_string: &str,
        config: PoolConfig,
    ) -> crate::StorageResult<Self> {
        let mut clients = Vec::with_capacity(config.size);
        for _ in 0..config.size {
            let client = open_connection(connection_string, config, true).await?;
            clients.push(Mutex::new(PooledClient::new(client)));
        }
        Ok(Self {
            pool: Pool {
                connection_string: connection_string.to_string(),
                config,
                readonly: true,
                clients,
                next: std::sync::atomic::AtomicUsize::new(0),
            },
        })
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

/// Writes a record snapshot inside an open transaction. `Ok(false)` when the record is no
/// longer at `expected_revision`; nothing is written then.
/// Stores the relation references of one revision, in the transaction that writes the revision.
pub(super) async fn write_revision_references(
    transaction: &Transaction<'_>,
    record_id: &str,
    revision: i64,
    references: &[RelationReference],
) -> crate::StorageResult<()> {
    for reference in references {
        transaction
            .execute(
                "INSERT INTO record_revision_references (record_id, revision, path, target_type, target_id)
                 VALUES ($1, $2, $3, $4, $5)",
                &[&record_id, &revision, &reference.path, &reference.target_type, &reference.target_id],
            )
            .await?;
    }
    Ok(())
}

#[expect(
    clippy::option_option,
    reason = "distinguishes unchecked (None) from expected-unpublished (Some(None)) and expected-revision (Some(Some(rev)))"
)]
pub(super) async fn rewrite_record_in(
    transaction: &Transaction<'_>,
    id: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft: (&str, &[RelationReference]),
    published: Option<(&str, &[RelationReference])>,
    now: &str,
) -> crate::StorageResult<bool> {
    let (draft_json, draft_references) = draft;
    let row = transaction
        .query_one(
            "SELECT revision, published_revision FROM records WHERE id = $1 FOR UPDATE",
            &[&id],
        )
        .await?;
    let revision: i64 = row.get(0);
    let published_revision: Option<i64> = row.get(1);
    if revision != expected_revision {
        // A newer edit landed after the migration read the record; leave it alone.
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
    transaction
        .execute(
            "UPDATE records SET data = $1, updated_at = $2, revision = $3 WHERE id = $4",
            &[&draft_json, &now, &next, &id],
        )
        .await?;
    transaction
        .execute(
            "UPDATE records SET scheduled_revision = $1 WHERE id = $2 AND scheduled_revision = $3",
            &[&next, &id, &revision],
        )
        .await?;
    transaction
        .execute(
            "INSERT INTO record_revisions (record_id, revision, data, created_at)
             VALUES ($1, $2, $3, $4)",
            &[&id, &next, &draft_json, &now],
        )
        .await?;
    write_revision_references(transaction, id, next, draft_references).await?;
    // Clear record-scoped claims; `apply_migration` writes the migrated claims in the same transaction.
    transaction
        .execute(
            "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'record'",
            &[&id],
        )
        .await?;
    if let (Some(pub_rev), Some((pub_json, published_references))) = (published_revision, published)
    {
        transaction
            .execute(
                "UPDATE record_revisions SET data = $1 WHERE record_id = $2 AND revision = $3",
                &[&pub_json, &id, &pub_rev],
            )
            .await?;
        transaction
            .execute(
                "DELETE FROM record_revision_references WHERE record_id = $1 AND revision = $2",
                &[&id, &pub_rev],
            )
            .await?;
        write_revision_references(transaction, id, pub_rev, published_references).await?;
    }
    Ok(true)
}

/// Writes a translation snapshot inside an open transaction and bumps the record revision,
/// since translation edits bump it too. `Ok(false)` when the translation is not at
/// `expected_revision`; nothing is written then.
#[expect(
    clippy::too_many_arguments,
    clippy::option_option,
    reason = "mirrors the SQLite implementation; adds revision bump and tri-state published expectation"
)]
pub(super) async fn rewrite_translation_in(
    transaction: &Transaction<'_>,
    record_id: &str,
    locale: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft_json: &str,
    published_json: Option<&str>,
    now: &str,
    bump_record: bool,
) -> crate::StorageResult<bool> {
    let published_now: Option<Option<i64>> = transaction
        .query_opt(
            "SELECT published_revision FROM record_translations WHERE record_id = $1 AND locale = $2 FOR UPDATE",
            &[&record_id, &locale],
        )
        .await?
        .map(|row| row.get(0));
    if expected_published.is_some_and(|expected| published_now != Some(expected)) {
        // Published or withdrawn since the migration read it.
        return Ok(false);
    }
    let changed = transaction
        .execute(
            "UPDATE record_translations
             SET data = $1, published_data = COALESCE($2, published_data), updated_at = $3
             WHERE record_id = $4 AND locale = $5 AND revision = $6",
            &[
                &draft_json,
                &published_json,
                &now,
                &record_id,
                &locale,
                &expected_revision,
            ],
        )
        .await?;
    if changed == 0 {
        return Ok(false);
    }
    if bump_record {
        // Approval covers the record's revision, which translation edits bump once per migration.
        transaction
            .execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at)
                 SELECT id, revision + 1, data, $2 FROM records WHERE id = $1",
                &[&record_id, &now],
            )
            .await?;
        transaction
            .execute(
                "UPDATE records
                 SET scheduled_revision = CASE WHEN scheduled_revision = revision THEN revision + 1 ELSE scheduled_revision END,
                     revision = revision + 1
                 WHERE id = $1",
                &[&record_id],
            )
            .await?;
    }
    // Clear translation-scoped claims for this locale; `apply_migration` writes the migrated ones.
    transaction
        .execute(
            "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'translation' AND locale = $2",
            &[&record_id, &locale],
        )
        .await?;
    Ok(true)
}

/// Refuses an assignment to a role that is missing. The shared row lock makes a concurrent
/// role delete wait for the assignment to commit; the delete then refuses because a user holds
/// the role. Either order leaves no user pointing at a deleted role.
pub(super) async fn require_assignable_role(
    tx: &tokio_postgres::Transaction<'_>,
    slug: &str,
) -> crate::StorageResult<()> {
    if tx
        .query_opt("SELECT slug FROM roles WHERE slug = $1 FOR SHARE", &[&slug])
        .await?
        .is_none()
    {
        return Err(crate::StorageError::from(AuthError::UnknownRole(
            slug.to_string(),
        )));
    }
    Ok(())
}

/// Completes a claimed idempotency key inside the caller's open PostgreSQL transaction so
/// record creation/publication and replay persistence commit or roll back together.
///
/// Enforces ownership via `claim_token` and `status_code = 0`: if the claim expired and was
/// reclaimed by another worker, returns [`crate::StorageError::IdempotencyFenced`] so the
/// surrounding SQL transaction rolls back cleanly.
pub(super) async fn complete_idempotency_in(
    tx: &Transaction<'_>,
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
    let status = i32::from(idem.status_code);
    let updated = tx
        .execute(
            "UPDATE idempotency_keys
             SET status_code = $2, response_body = $3
             WHERE scope_key = $1 AND status_code = 0 AND claim_token = $4",
            &[&idem.scope_key, &status, &body, &idem.claim_token],
        )
        .await?;
    if updated == 0 {
        return Err(crate::StorageError::IdempotencyFenced);
    }
    Ok(())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a function item with owned Iterator/Option::map adapters"
)]
pub(super) fn revision_from_pg_row(
    row: tokio_postgres::Row,
) -> crate::StorageResult<RecordRevision> {
    let data_str: String = row.get(2);
    let data: Value = serde_json::from_str(&data_str)?;
    Ok(RecordRevision {
        record_id: row.get(0),
        revision: row.get(1),
        data,
        created_at: row.get(3),
    })
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a function item with owned Iterator/Option::map adapters"
)]
pub(super) fn translation_from_pg_row(
    row: tokio_postgres::Row,
) -> crate::StorageResult<RecordTranslation> {
    let data_str: String = row.get(2);
    let data: Value = serde_json::from_str(&data_str)?;
    let published_data_str: Option<String> = row.get(5);
    let published_data = published_data_str
        .map(|text| serde_json::from_str(&text))
        .transpose()?;
    Ok(RecordTranslation {
        record_id: row.get(0),
        locale: row.get(1),
        data,
        revision: row.get(3),
        published_revision: row.get(4),
        published_data,
        updated_at: row.get(6),
    })
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a function item with owned Iterator/Option::map adapters"
)]
pub(super) fn user_from_pg_row(row: tokio_postgres::Row) -> crate::StorageResult<User> {
    let role_str: String = row.get(3);
    let role = Role::parse(&role_str).ok_or_else(|| format!("unknown role '{role_str}'"))?;
    Ok(User {
        id: row.get(0),
        username: row.get(1),
        password_hash: row.get(2),
        role,
        active: row.get(4),
        created_at: row.get(5),
        updated_at: row.get(6),
        email: row.get(7),
    })
}

/// Reads an API token whose columns start at `first`.
pub(super) fn api_token_from_pg_row(
    row: &tokio_postgres::Row,
    first: usize,
) -> crate::StorageResult<ApiToken> {
    let role: Option<String> = row.get(first + 6);
    // An unreadable limit must not turn into a token without one.
    let role = role
        .map(|raw| Role::parse(&raw).ok_or_else(|| format!("unknown token role '{raw}'")))
        .transpose()?;
    Ok(ApiToken {
        id: row.get(first),
        user_id: row.get(first + 1),
        name: row.get(first + 2),
        token_hash: row.get(first + 3),
        created_at: row.get(first + 4),
        revoked_at: row.get(first + 5),
        role,
        expires_at: row.get(first + 7),
    })
}

pub(super) fn webhook_delivery_from_row(row: &tokio_postgres::Row) -> WebhookDelivery {
    WebhookDelivery {
        id: row.get(0),
        webhook: row.get(1),
        url: row.get(2),
        event: row.get(3),
        body: row.get(4),
        signature: row.get(5),
        signature_v2: row.get(13),
        signed_at: row.get(14),
        status: row.get(6),
        attempts: row.get(7),
        last_error: row.get(8),
        next_attempt_at: row.get(9),
        created_at: row.get(10),
        updated_at: row.get(11),
        subject: row.get(12),
    }
}

/// One scalar as the JSON text a `jsonb` comparison reads.
pub(super) fn pg_json(value: &serde_json::Value) -> Result<String, Box<dyn Error + Send + Sync>> {
    match value {
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            Err(format!("{value} cannot be compared in a query").into())
        }
        scalar => Ok(scalar.to_string()),
    }
}
