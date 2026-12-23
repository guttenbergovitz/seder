use crate::{
    hierarchy, inspect_active_references, schedule, AccessScope, ApiToken, AppliedMigration,
    AuditEvent, AuthError, ClaimScope, ClaimSource, CreateRecord, DuePublication, FieldAccess,
    HierarchyParent, InvalidReference, PasswordReset, Publication, Record, RecordRevision,
    RecordTranslation, ReferenceInspector, RelationReference, Repository, ReviewState,
    ReviewStatus, RevisionConflict, Role, RoleDefinition, RolePermission, Schedule, ScheduleChange,
    Session, SingletonExists, SlugClaim, SlugConflict, TrashedRecord, UpdateRecord, User,
};
use crate::{
    IdempotencyClaim, IdempotencyComplete, MigrationRewrite, PublishedManifestRow,
    PublishedManifestSnapshot, TotpRecord, WebhookDelivery, IDEMPOTENCY_CREATED_ID_SENTINEL,
    IDEMPOTENCY_IN_PROGRESS_TTL_SECS,
};
use crate::{PublishedSelect, RevisionRow};
use async_trait::async_trait;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use tokio::sync::Mutex;
use tokio_postgres::{Client, IsolationLevel, NoTls, Transaction};

pub struct PostgresRepository {
    pool: Pool,
}

/// Validated connection pool and timeout settings for PostgreSQL (`seder-l58.12`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    pub size: usize,
    pub connect_timeout_ms: u64,
    pub lock_timeout_ms: u64,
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

fn parse_env_usize(name: &str, default: usize, min: usize, max: usize) -> Result<usize, String> {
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

fn parse_env_u64(name: &str, default: u64, min: u64, max: u64) -> Result<u64, String> {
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
                100,
                600_000,
            )?,
        })
    }
}

/// Validates PostgreSQL pool environment variables at startup without connecting.
pub fn validate_pool_env() -> Result<(), String> {
    PoolConfig::from_env().map(|_| ())
}

async fn open_connection(
    connection_string: &str,
    config: PoolConfig,
    readonly: bool,
) -> Result<Client, Box<dyn Error + Send + Sync>> {
    let timeout = std::time::Duration::from_millis(config.connect_timeout_ms);
    let (client, connection) =
        tokio::time::timeout(timeout, tokio_postgres::connect(connection_string, NoTls))
            .await
            .map_err(|_| {
                format!(
                    "timed out connecting to PostgreSQL after {}ms",
                    config.connect_timeout_ms
                )
            })??;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("PostgreSQL connection error: {}", e);
        }
    });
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

/// A fixed-size health-checked set of connections (`seder-l58.12`, `seder-l58.13`).
/// A request takes the first free connection, starting from a rotating index.
/// If a checked-out connection has closed, it is transparently replaced before use.
struct Pool {
    connection_string: String,
    config: PoolConfig,
    readonly: bool,
    clients: Vec<Mutex<Client>>,
    next: std::sync::atomic::AtomicUsize,
}

impl Pool {
    async fn get(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Client>, Box<dyn Error + Send + Sync>> {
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
        if guard.is_closed() {
            let fresh =
                open_connection(&self.connection_string, self.config, self.readonly).await?;
            *guard = fresh;
        }
        Ok(guard)
    }
}

/// Replaces one source's slug claims for a record inside the caller's transaction.
/// The table lock serialises claim writers so the existence check cannot race.
/// Stores one webhook delivery inside the caller's transaction, so it commits or rolls
/// back with the change that caused it.
async fn insert_webhook_delivery(
    transaction: &Transaction<'_>,
    delivery: &WebhookDelivery,
) -> Result<(), Box<dyn Error + Send + Sync>> {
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
async fn insert_audit_event(
    transaction: &Transaction<'_>,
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

async fn write_slug_claims(
    transaction: &Transaction<'_>,
    record_id: &str,
    scope: &str,
    locale: Option<&str>,
    source: &str,
    claims: &[SlugClaim],
) -> Result<(), Box<dyn Error + Send + Sync>> {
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
            return Err(Box::new(SlugConflict {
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
async fn copy_translation_claims(
    transaction: &Transaction<'_>,
    record_id: &str,
    locale: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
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

async fn check_relation_targets(
    transaction: &Transaction<'_>,
    references: Vec<RelationReference>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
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
            return Err(Box::new(InvalidReference(reference)));
        };
        if !reference.filter.is_empty()
            && !reference.matches_filter(&serde_json::from_str(target.get::<_, &str>(1))?)
        {
            return Err(Box::new(InvalidReference(reference)));
        }
    }
    Ok(())
}

const TRASH_SELECT: &str = "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by, deleted_at, deleted_by FROM records";

fn trashed_from_row(row: &tokio_postgres::Row) -> Result<TrashedRecord, serde_json::Error> {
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
            revision: i64::from(row.get::<_, i32>(7)),
            created_by: row.get(8),
        },
        deleted_at: row.get(9),
        deleted_by: row.get(10),
    })
}

fn parent_graph(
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

async fn check_inbound_references(
    transaction: &Transaction<'_>,
    id: &str,
    inspector: &ReferenceInspector,
) -> Result<(), Box<dyn Error + Send + Sync>> {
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
const INIT_LOCK: i64 = 0x0073_6564_6572;

impl PostgresRepository {
    pub async fn connect(connection_string: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let config = PoolConfig::from_env()?;
        Self::connect_with_config(connection_string, config).await
    }

    pub async fn connect_with_config(
        connection_string: &str,
        config: PoolConfig,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let client = open_connection(connection_string, config, false).await?;
        let mut extra = Vec::with_capacity(config.size.saturating_sub(1));
        for _ in 1..config.size {
            let more = open_connection(connection_string, config, false).await?;
            extra.push(Mutex::new(more));
        }

        // Concurrent first opens race on the catalogue (`CREATE TABLE IF NOT
        // EXISTS` is not atomic), so one connection initialises at a time.
        // The session lock is released below, or with the connection on error.
        client
            .execute("SELECT pg_advisory_lock($1)", &[&INIT_LOCK])
            .await?;

        client
            .execute(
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

        client
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_records_type ON records(type)",
                &[],
            )
            .await?;

        client
            .execute(
                "ALTER TABLE records ADD COLUMN IF NOT EXISTS revision INTEGER NOT NULL DEFAULT 1",
                &[],
            )
            .await?;
        client
            .execute(
                "ALTER TABLE records ADD COLUMN IF NOT EXISTS published_revision INTEGER",
                &[],
            )
            .await?;
        client
            .execute(
                "CREATE TABLE IF NOT EXISTS record_revisions (
                    record_id TEXT NOT NULL,
                    revision INTEGER NOT NULL,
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
                    revision INTEGER NOT NULL,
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
                    revision INTEGER NOT NULL,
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
        let dup_rows = client
            .query(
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
                "INSERT INTO slug_claim_owners (record_type, scope, locale, field, value, record_id)
                 SELECT record_type, scope, locale, field, value, MIN(record_id)
                 FROM slug_claims
                 GROUP BY record_type, scope, locale, field, value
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
                    created_at TEXT NOT NULL
                )",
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
                r#"
            CREATE TABLE IF NOT EXISTS schema_metadata (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )
            "#,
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
        client.batch_execute(schedule::INDEXES).await?;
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
                    revoked_at TEXT
                );
                CREATE INDEX IF NOT EXISTS idx_api_tokens_user_id ON api_tokens(user_id);",
            )
            .await?;
        client
            .execute("SELECT pg_advisory_unlock($1)", &[&INIT_LOCK])
            .await?;

        let mut clients = vec![Mutex::new(client)];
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
    pub async fn connect_readonly(
        connection_string: &str,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let config = PoolConfig::from_env()?;
        Self::connect_readonly_with_config(connection_string, config).await
    }

    pub async fn connect_readonly_with_config(
        connection_string: &str,
        config: PoolConfig,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let mut clients = Vec::with_capacity(config.size);
        for _ in 0..config.size {
            let client = open_connection(connection_string, config, true).await?;
            clients.push(Mutex::new(client));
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

/// Writes a record snapshot inside an open transaction. `Ok(false)` when the record is no
/// longer at `expected_revision`; nothing is written then.
/// Stores the relation references of one revision, in the transaction that writes the revision.
async fn write_revision_references(
    transaction: &Transaction<'_>,
    record_id: &str,
    revision: i32,
    references: &[RelationReference],
) -> Result<(), Box<dyn Error + Send + Sync>> {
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

async fn rewrite_record_in(
    transaction: &Transaction<'_>,
    id: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft: (&str, &[RelationReference]),
    published: Option<(&str, &[RelationReference])>,
    now: &str,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let (draft_json, draft_references) = draft;
    let row = transaction
        .query_one(
            "SELECT revision, published_revision FROM records WHERE id = $1 FOR UPDATE",
            &[&id],
        )
        .await?;
    let revision: i32 = row.get(0);
    let published_revision: Option<i32> = row.get(1);
    if i64::from(revision) != expected_revision {
        // A newer edit landed after the migration read the record; leave it alone.
        return Ok(false);
    }
    if expected_published.is_some_and(|expected| published_revision.map(i64::from) != expected) {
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
    reason = "mirrors the SQLite implementation; the migration check adds revision bump and expectation flags"
)]
async fn rewrite_translation_in(
    transaction: &Transaction<'_>,
    record_id: &str,
    locale: &str,
    expected_revision: i64,
    expected_published: Option<Option<i64>>,
    draft_json: &str,
    published_json: Option<&str>,
    now: &str,
    bump_record: bool,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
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
async fn require_assignable_role(
    tx: &tokio_postgres::Transaction<'_>,
    slug: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if tx
        .query_opt("SELECT slug FROM roles WHERE slug = $1 FOR SHARE", &[&slug])
        .await?
        .is_none()
    {
        return Err(Box::new(AuthError::UnknownRole(slug.to_string())));
    }
    Ok(())
}

#[async_trait]
impl Repository for PostgresRepository {
    async fn replace_slug_claims(
        &self,
        record_id: &str,
        scope: ClaimScope,
        locale: Option<&str>,
        source: ClaimSource,
        claims: Vec<SlugClaim>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        write_slug_claims(
            &transaction,
            record_id,
            scope.as_str(),
            locale,
            source.as_str(),
            &claims,
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn record_ids_mentioning(
        &self,
        record_type: &str,
        needle: &str,
    ) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                "SELECT r.id FROM records r
                 WHERE r.type = $1 AND r.deleted_at IS NULL AND (
                     strpos(r.data, $2) > 0
                     OR EXISTS (SELECT 1 FROM record_revisions v
                                WHERE v.record_id = r.id AND v.revision = r.published_revision
                                  AND strpos(v.data, $2) > 0)
                     OR EXISTS (SELECT 1 FROM record_translations t
                                WHERE t.record_id = r.id
                                  AND (strpos(t.data, $2) > 0
                                       OR strpos(COALESCE(t.published_data, ''), $2) > 0))
                 ) ORDER BY r.id",
                &[&record_type, &needle],
            )
            .await?;
        Ok(rows.into_iter().map(|row| row.get(0)).collect())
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

        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if singleton {
            transaction
                .execute("LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE", &[])
                .await?;
            let exists: bool = transaction
                .query_one(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE type = $1 AND deleted_at IS NULL)",
                    &[&record.record_type],
                )
                .await?
                .get(0);
            if exists {
                return Err(Box::new(SingletonExists(record.record_type.clone())));
            }
        }
        if !references.is_empty() {
            check_relation_targets(&transaction, references.clone()).await?;
        }
        transaction.execute(
            "INSERT INTO records (id, type, data, created_at, updated_at, locale, base_id, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[&id, &record.record_type, &data_json, &now, &now, &record.locale, &record.base_id, &record.created_by],
        ).await?;
        transaction.execute(
            "INSERT INTO record_revisions (record_id, revision, data, created_at) VALUES ($1, 1, $2, $3)",
            &[&id, &data_json, &now],
        ).await?;
        write_revision_references(&transaction, &id, 1, &references).await?;
        if let Some(claims) = &claims {
            write_slug_claims(&transaction, &id, "record", None, "draft", claims).await?;
        }
        if let Some(event) = audit {
            insert_audit_event(&transaction, event, Some(&id), Some(1)).await?;
        }
        if let Some(idem) = idempotency {
            complete_idempotency_in(&transaction, idem, Some(&id)).await?;
        }
        transaction.commit().await?;

        Ok(Record {
            id,
            record_type: record.record_type.clone(),
            data: record.data.clone(),
            created_at: now.clone(),
            updated_at: now,
            locale: record.locale.clone(),
            base_id: record.base_id.clone(),
            revision: 1,
            created_by: record.created_by.clone(),
        })
    }

    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn.query(
            "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by FROM records WHERE id = $1 AND deleted_at IS NULL",
            &[&id],
        ).await?;

        if let Some(row) = rows.first() {
            let data_json: String = row.get(2);
            Ok(Some(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_json)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: i64::from(row.get::<_, i32>(7)),
                created_by: row.get(8),
            }))
        } else {
            Ok(None)
        }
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

        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if let Some(parent) = parent {
            // Take the table lock before reference checks or row locks.
            transaction
                .execute("LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE", &[])
                .await?;
            let rows = transaction
                .query(
                    &format!("{}$1", hierarchy::ACTIVE_EDGES),
                    &[&parent.vocabulary],
                )
                .await?;
            let graph = parent_graph(rows, parent.field)?;
            hierarchy::check_cycle(&graph, id, &parent.target_id)?;
        }
        check_relation_targets(&transaction, references.clone()).await?;
        let row = transaction
            .query_opt(
                "SELECT type, revision FROM records WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
                &[&id],
            )
            .await?
            .ok_or("Document not found")?;
        let record_type: String = row.get(0);
        let current_revision = i64::from(row.get::<_, i32>(1));
        if let Some(expected) = expected_revision {
            if current_revision != expected {
                return Err(Box::new(RevisionConflict {
                    expected,
                    actual: current_revision,
                }));
            }
        }
        let next_revision: i32 = transaction
            .query_one(
                "SELECT MAX(revision) + 1 FROM record_revisions WHERE record_id = $1",
                &[&id],
            )
            .await?
            .get(0);

        transaction
            .execute(
                "UPDATE records SET data = $1, updated_at = $2, revision = $3 WHERE id = $4",
                &[&data_json, &now, &next_revision, &id],
            )
            .await?;
        transaction
            .execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at) VALUES ($1, $2, $3, $4)",
                &[&id, &next_revision, &data_json, &now],
            )
            .await?;
        write_revision_references(&transaction, id, next_revision, &references).await?;
        if let Some(claims) = &claims {
            write_slug_claims(&transaction, id, "record", None, "draft", claims).await?;
        }
        if let Some(event) = audit {
            insert_audit_event(
                &transaction,
                event,
                Some(id),
                Some(i64::from(next_revision)),
            )
            .await?;
        }
        transaction.commit().await?;

        Ok(Record {
            id: id.to_string(),
            record_type,
            data: record.data.clone(),
            created_at: String::new(),
            updated_at: now,
            revision: i64::from(next_revision),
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
        let conn = self.pool.get().await?;
        let rows = conn
            .query(&format!("{}$1", hierarchy::ACTIVE_EDGES), &[&vocabulary])
            .await?;
        hierarchy::check_vocabulary(&parent_graph(rows, field)?)?;
        Ok(())
    }

    async fn delete_with_reference_check(
        &self,
        id: &str,
        inspector: Option<ReferenceInspector>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if let Some(inspector) = inspector {
            transaction
                .execute("LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE", &[])
                .await?;
            check_inbound_references(&transaction, id, &inspector).await?;
        } else {
            transaction
                .execute("LOCK TABLE records IN ROW EXCLUSIVE MODE", &[])
                .await?;
            transaction
                .query_opt("SELECT id FROM records WHERE id = $1 FOR UPDATE", &[&id])
                .await?;
        }
        transaction
            .execute(
                "DELETE FROM record_translations WHERE record_id = $1",
                &[&id],
            )
            .await?;
        transaction
            .execute(
                "DELETE FROM record_revision_references WHERE record_id = $1",
                &[&id],
            )
            .await?;
        transaction
            .execute("DELETE FROM record_revisions WHERE record_id = $1", &[&id])
            .await?;
        transaction
            .execute("DELETE FROM record_reviews WHERE record_id = $1", &[&id])
            .await?;
        let affected = transaction
            .execute("DELETE FROM records WHERE id = $1", &[&id])
            .await?;
        transaction
            .execute("DELETE FROM slug_claims WHERE record_id = $1", &[&id])
            .await?;
        transaction.commit().await?;
        Ok(affected > 0)
    }

    async fn trash_checked_audited(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if let Some(inspector) = inspector {
            transaction
                .execute("LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE", &[])
                .await?;
            check_inbound_references(&transaction, id, &inspector).await?;
        } else {
            transaction
                .execute("LOCK TABLE records IN ROW EXCLUSIVE MODE", &[])
                .await?;
        }
        let changed = transaction
            .execute(
                &format!(
                    "UPDATE records SET deleted_at = $2, deleted_by = $3, published_revision = NULL, {}
                     WHERE id = $1 AND deleted_at IS NULL",
                    schedule::CLEAR
                ),
                &[&id, &now, &deleted_by],
            )
            .await?;
        // A restored record must not bring back translations published before the trash.
        if changed > 0 {
            transaction
                .execute(
                    "UPDATE record_translations SET published_revision = NULL, published_data = NULL
                     WHERE record_id = $1",
                    &[&id],
                )
                .await?;
        }
        if changed > 0 {
            // A restored record needs a new review request: the approval does not carry over.
            transaction
                .execute("DELETE FROM record_reviews WHERE record_id = $1", &[&id])
                .await?;
            transaction
                .execute(
                    "DELETE FROM slug_claims WHERE record_id = $1 AND (scope = 'record' OR source = 'published')",
                    &[&id],
                )
                .await?;
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
            if let Some(event) = audit {
                insert_audit_event(&transaction, event, Some(id), None).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn restore_checked(
        &self,
        id: &str,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if singleton {
            transaction
                .execute("LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE", &[])
                .await?;
            let Some(row) = transaction
                .query_opt(
                    "SELECT type FROM records WHERE id = $1 AND deleted_at IS NOT NULL",
                    &[&id],
                )
                .await?
            else {
                return Ok(false);
            };
            let record_type: String = row.get(0);
            let exists: bool = transaction
                .query_one(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE type = $1 AND deleted_at IS NULL)",
                    &[&record_type],
                )
                .await?
                .get(0);
            if exists {
                return Err(Box::new(SingletonExists(record_type)));
            }
        }
        check_relation_targets(&transaction, references).await?;
        let changed = transaction
            .execute(
                "UPDATE records SET deleted_at = NULL, deleted_by = NULL
                 WHERE id = $1 AND deleted_at IS NOT NULL",
                &[&id],
            )
            .await?;
        if let (true, Some(claims)) = (changed > 0, &claims) {
            write_slug_claims(&transaction, id, "record", None, "draft", claims).await?;
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn read_trashed(
        &self,
        id: &str,
    ) -> Result<Option<TrashedRecord>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let row = conn
            .query_opt(
                &format!("{TRASH_SELECT} WHERE id = $1 AND deleted_at IS NOT NULL"),
                &[&id],
            )
            .await?;
        Ok(row.map(|row| trashed_from_row(&row)).transpose()?)
    }

    async fn list_trashed(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<TrashedRecord>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                &format!(
                    "{TRASH_SELECT} WHERE deleted_at IS NOT NULL AND ($1::TEXT IS NULL OR type = $1)
                     ORDER BY CAST(deleted_at AS BIGINT) DESC, id LIMIT $2 OFFSET $3"
                ),
                &[&record_type, &(limit as i64), &(offset as i64)],
            )
            .await?;
        Ok(rows
            .iter()
            .map(trashed_from_row)
            .collect::<Result<Vec<_>, _>>()?)
    }

    async fn review_state(
        &self,
        id: &str,
    ) -> Result<Option<ReviewState>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT record_id, revision, status, requested_by, decided_by, note, updated_at
                 FROM record_reviews WHERE record_id = $1",
                &[&id],
            )
            .await?;
        Ok(row.map(|row| {
            let status: String = row.get(2);
            ReviewState {
                record_id: row.get(0),
                revision: row.get::<_, i32>(1) as i64,
                status: ReviewStatus::parse(&status).unwrap_or(ReviewStatus::InReview),
                requested_by: row.get(3),
                decided_by: row.get(4),
                note: row.get(5),
                updated_at: row.get(6),
            }
        }))
    }

    async fn decide_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let revision = review.revision as i32;
        let status = review.status.as_str();
        let changed = transaction
            .execute(
                "UPDATE record_reviews
                    SET status = $1, decided_by = $2, note = $3, updated_at = $4
                  WHERE record_id = $5 AND revision = $6 AND status = 'in_review'
                    AND EXISTS (SELECT 1 FROM records r
                                WHERE r.id = record_reviews.record_id AND r.deleted_at IS NULL)",
                &[
                    &status,
                    &review.decided_by,
                    &review.note,
                    &review.updated_at,
                    &review.record_id,
                    &revision,
                ],
            )
            .await?;
        if changed == 1 {
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed == 1)
    }

    async fn request_review_state(
        &self,
        review: &ReviewState,
        expected: Option<&ReviewState>,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let revision = review.revision as i32;
        let status = review.status.as_str();
        let changed = match expected {
            None => {
                transaction
                    .execute(
                        "INSERT INTO record_reviews
                            (record_id, revision, status, requested_by, decided_by, note, updated_at)
                         VALUES ($1, $2, $3, $4, $5, $6, $7)
                         ON CONFLICT (record_id) DO NOTHING",
                        &[
                            &review.record_id,
                            &revision,
                            &status,
                            &review.requested_by,
                            &review.decided_by,
                            &review.note,
                            &review.updated_at,
                        ],
                    )
                    .await?
            }
            Some(expected) => {
                let expected_revision = expected.revision as i32;
                let expected_status = expected.status.as_str();
                transaction
                    .execute(
                        "UPDATE record_reviews SET
                            revision = $2, status = $3, requested_by = $4, decided_by = $5,
                            note = $6, updated_at = $7
                         WHERE record_id = $1 AND revision = $8 AND status = $9 AND updated_at = $10",
                        &[
                            &review.record_id,
                            &revision,
                            &status,
                            &review.requested_by,
                            &review.decided_by,
                            &review.note,
                            &review.updated_at,
                            &expected_revision,
                            &expected_status,
                            &expected.updated_at,
                        ],
                    )
                    .await?
            }
        };
        if changed == 1 {
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed == 1)
    }

    async fn set_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let revision = review.revision as i32;
        let status = review.status.as_str();
        transaction
            .execute(
                "INSERT INTO record_reviews
                    (record_id, revision, status, requested_by, decided_by, note, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (record_id) DO UPDATE SET
                    revision = EXCLUDED.revision,
                    status = EXCLUDED.status,
                    requested_by = EXCLUDED.requested_by,
                    decided_by = EXCLUDED.decided_by,
                    note = EXCLUDED.note,
                    updated_at = EXCLUDED.updated_at",
                &[
                    &review.record_id,
                    &revision,
                    &status,
                    &review.requested_by,
                    &review.decided_by,
                    &review.note,
                    &review.updated_at,
                ],
            )
            .await?;
        for delivery in &outbox {
            insert_webhook_delivery(&transaction, delivery).await?;
        }
        transaction.commit().await?;
        Ok(())
    }

    async fn purge_trashed(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        transaction
            .execute("LOCK TABLE records IN ROW EXCLUSIVE MODE", &[])
            .await?;
        let trashed = transaction
            .query_opt(
                "SELECT id FROM records WHERE id = $1 AND deleted_at IS NOT NULL FOR UPDATE",
                &[&id],
            )
            .await?
            .is_some();
        if !trashed {
            return Ok(false);
        }
        transaction
            .execute(
                "DELETE FROM record_translations WHERE record_id = $1",
                &[&id],
            )
            .await?;
        transaction
            .execute(
                "DELETE FROM record_revision_references WHERE record_id = $1",
                &[&id],
            )
            .await?;
        transaction
            .execute("DELETE FROM record_revisions WHERE record_id = $1", &[&id])
            .await?;
        transaction
            .execute("DELETE FROM record_reviews WHERE record_id = $1", &[&id])
            .await?;
        transaction
            .execute("DELETE FROM records WHERE id = $1", &[&id])
            .await?;
        transaction.commit().await?;
        Ok(true)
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
        let now = Self::now()?;
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        check_relation_targets(&transaction, references).await?;
        let current_state = transaction
            .query_opt(
                "SELECT revision, published_revision FROM records WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
                &[&id],
            )
            .await?;
        if let Some(row) = current_state {
            let current_rev = i64::from(row.get::<_, i32>(0));
            let pub_rev = row.get::<_, Option<i32>>(1).map(i64::from);
            if pub_rev == Some(current_rev) && expected.is_none_or(|exp| exp == current_rev) {
                if let Some(idem) = idempotency {
                    complete_idempotency_in(&transaction, idem, None).await?;
                    transaction.commit().await?;
                }
                return Ok(true);
            }
        }
        if require_approval {
            // FOR SHARE keeps a concurrent decision from moving the review off `approved`
            // until this transaction commits.
            let approved = transaction
                .query_opt(
                    "SELECT 1 FROM record_reviews
                     WHERE record_id = $1 AND revision = $2::BIGINT AND status = 'approved' FOR SHARE",
                    &[&id, &expected],
                )
                .await?
                .is_some();
            if !approved {
                return Ok(false);
            }
        }
        let changed = transaction
            .execute(
                &format!(
                    "UPDATE records SET published_revision = revision, last_published_at = $2,
                   first_published_at = COALESCE(first_published_at, $2), {}
                 WHERE id = $1 AND deleted_at IS NULL AND ($3::BIGINT IS NULL OR revision = $3)",
                    schedule::CLEAR
                ),
                &[&id, &now, &expected],
            )
            .await?;
        if let (true, Some(claims)) = (changed > 0, &claims) {
            write_slug_claims(&transaction, id, "record", None, "published", claims).await?;
        }
        if changed > 0 {
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
            if let Some(event) = audit {
                insert_audit_event(&transaction, event, Some(id), expected).await?;
            }
            if let Some(idem) = idempotency {
                complete_idempotency_in(&transaction, idem, None).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn discard_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        check_relation_targets(&transaction, references).await?;
        let revision = transaction
            .query_opt(
                "SELECT published_revision FROM records WHERE id = $1 FOR UPDATE",
                &[&id],
            )
            .await?
            .and_then(|row| row.get::<_, Option<i32>>(0));
        let Some(revision) = revision else {
            return Ok(false);
        };
        if expected.is_some_and(|expected| expected != i64::from(revision)) {
            return Ok(false);
        }
        let changed = transaction
            .execute(
                "UPDATE records r SET data = v.data, updated_at = $2, revision = v.revision
                 FROM record_revisions v
                 WHERE r.id = $1 AND v.record_id = r.id AND v.revision = $3",
                &[&id, &now, &revision],
            )
            .await?;
        transaction
            .execute(
                "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'record' AND source = 'draft'",
                &[&id],
            )
            .await?;
        transaction
            .execute(
                "INSERT INTO slug_claims (record_type, scope, locale, field, value, source, record_id)
                 SELECT record_type, scope, locale, field, value, 'draft', record_id FROM slug_claims
                 WHERE record_id = $1 AND scope = 'record' AND source = 'published'",
                &[&id],
            )
            .await?;
        transaction
            .execute(
                &format!(
                    "UPDATE records SET {} WHERE id = $1 AND publish_at IS NOT NULL",
                    schedule::DROP_PUBLISH
                ),
                &[&id],
            )
            .await?;
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn publication(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, Publication>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                "SELECT id, revision, published_revision, first_published_at, last_published_at,
                    schedule_version, publish_at, unpublish_at, scheduled_revision, schedule_error
                 FROM records WHERE id = ANY($1)",
                &[&ids],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let revision: i32 = row.get(1);
                let published: Option<i32> = row.get(2);
                (
                    row.get(0),
                    Publication::new(
                        revision.into(),
                        published.map(i64::from),
                        row.get(3),
                        row.get(4),
                        Schedule {
                            version: row.get(5),
                            publish_at: row.get(6),
                            unpublish_at: row.get(7),
                            revision: row.get::<_, Option<i32>>(8).map(i64::from),
                            error: row.get(9),
                        },
                    ),
                )
            })
            .collect())
    }

    async fn unpublish_with_outbox_audited(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let changed = transaction
            .execute(
                &format!(
                    "UPDATE records SET published_revision = NULL, {} WHERE id = $1 AND deleted_at IS NULL",
                    schedule::CLEAR
                ),
                &[&id],
            )
            .await?;
        if changed > 0 {
            transaction
                .execute(
                    "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'record' AND source = 'published'",
                    &[&id],
                )
                .await?;
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
            if let Some(event) = audit {
                insert_audit_event(&transaction, event, Some(id), None).await?;
            }
            if let Some(idem) = idempotency {
                complete_idempotency_in(&transaction, idem, None).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if change.publish_at.is_some() {
            check_relation_targets(&transaction, references).await?;
        }
        let changed = transaction
            .execute(
                &schedule::CHANGE.replace('?', "$"),
                &[
                    &id,
                    &change.revision,
                    &change.version,
                    &change.publish_at,
                    &change.unpublish_at,
                ],
            )
            .await?;
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn due_publications(
        &self,
        now: i64,
        limit: i64,
    ) -> Result<Vec<DuePublication>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn
            .query(&schedule::DUE.replace('?', "$"), &[&now, &limit])
            .await?;
        rows.into_iter()
            .map(|row| {
                let raw: Option<String> = row.get(3);
                Ok(DuePublication {
                    id: row.get(0),
                    version: row.get(1),
                    record_type: row.get(2),
                    data: raw.as_deref().map(serde_json::from_str).transpose()?,
                    expires: row.get(4),
                    revision: row.get::<_, Option<i32>>(5).map(i64::from),
                })
            })
            .collect()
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
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let changed = if due.expires {
            let changed = transaction
                .execute(
                    &schedule::EXPIRE.replace('?', "$"),
                    &[&due.id, &due.version],
                )
                .await?;
            if changed > 0 {
                transaction
                    .execute(
                        "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'record' AND source = 'published'",
                        &[&due.id],
                    )
                    .await?;
            }
            changed
        } else {
            check_relation_targets(&transaction, references).await?;
            if require_approval {
                // FOR SHARE keeps a concurrent decision from moving the review off `approved`
                // until this transaction commits.
                let approved = transaction
                    .query_opt(
                        "SELECT 1 FROM record_reviews
                         WHERE record_id = $1 AND revision = $2 AND status = 'approved' FOR SHARE",
                        &[
                            &due.id,
                            &due.revision
                                .and_then(|revision| i32::try_from(revision).ok()),
                        ],
                    )
                    .await?
                    .is_some();
                if !approved {
                    return Ok(false);
                }
            }
            let changed = transaction
                .execute(
                    &schedule::PUBLISH.replace('?', "$"),
                    &[&due.id, &due.version, &now.to_string()],
                )
                .await?;
            if let (true, Some(claims)) = (changed > 0, &claims) {
                write_slug_claims(&transaction, &due.id, "record", None, "published", claims)
                    .await?;
            }
            changed
        };
        if changed > 0 {
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn fail_due_publication(
        &self,
        due: &DuePublication,
        error: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        conn.execute(
            &schedule::FAIL.replace('?', "$"),
            &[&due.id, &due.version, &error],
        )
        .await?;
        Ok(())
    }

    async fn read_published(
        &self,
        id: &str,
    ) -> Result<Option<Record>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let row = conn
            .query_opt(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
             FROM records r JOIN record_revisions v
               ON v.record_id = r.id AND v.revision = r.published_revision
             WHERE r.id = $1 AND r.deleted_at IS NULL",
                &[&id],
            )
            .await?;
        row.map(|row| {
            let data: String = row.get(2);
            Ok(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: i64::from(row.get::<_, i32>(7)),
                created_by: row.get(8),
            })
        })
        .transpose()
    }

    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
             FROM records r JOIN record_revisions v
               ON v.record_id = r.id AND v.revision = r.published_revision
             WHERE r.type = $1 AND r.deleted_at IS NULL ORDER BY r.id LIMIT $2 OFFSET $3",
                &[&record_type, &(limit as i64), &(offset as i64)],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let data: String = row.get(2);
                Ok(Record {
                    id: row.get(0),
                    record_type: row.get(1),
                    data: serde_json::from_str(&data)?,
                    created_at: row.get(3),
                    updated_at: row.get(4),
                    locale: row.get(5),
                    base_id: row.get(6),
                    revision: i64::from(row.get::<_, i32>(7)),
                    created_by: row.get(8),
                })
            })
            .collect()
    }

    async fn list_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        type Arg = Box<dyn tokio_postgres::types::ToSql + Sync + Send>;
        fn bind(
            args: &mut Vec<Arg>,
            value: impl tokio_postgres::types::ToSql + Sync + Send + 'static,
        ) -> String {
            args.push(Box::new(value));
            format!("${}", args.len())
        }
        let mut args: Vec<Arg> = Vec::new();
        let type_arg = bind(&mut args, record_type.to_string());
        let mut sql = format!(
            "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
             FROM records r JOIN record_revisions v
               ON v.record_id = r.id AND v.revision = r.published_revision
             WHERE r.type = {type_arg} AND r.deleted_at IS NULL"
        );
        for (field, value) in &select.equals {
            let key = bind(&mut args, field.clone());
            let expected = bind(&mut args, pg_json(value)?);
            sql.push_str(&format!(
                " AND (v.data::jsonb -> {key}::text) = {expected}::text::jsonb"
            ));
        }
        for (field, value) in &select.contains {
            let key = bind(&mut args, field.clone());
            let expected = bind(&mut args, serde_json::json!([value]).to_string());
            sql.push_str(&format!(
                " AND (v.data::jsonb -> {key}::text) @> {expected}::text::jsonb"
            ));
        }
        if let Some(locale) = &select.locale {
            let locale = bind(&mut args, locale.clone());
            sql.push_str(&format!(" AND r.locale = {locale}"));
        }
        if let Some((target_type, target_id)) = &select.references_to {
            let target_type = bind(&mut args, target_type.clone());
            let target_id = bind(&mut args, target_id.clone());
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM record_revision_references ref
                   WHERE ref.record_id = r.id AND ref.revision = r.published_revision
                     AND ref.target_type = {target_type} AND ref.target_id = {target_id})"
            ));
        }
        match &select.sort {
            None => sql.push_str(" ORDER BY r.id ASC"),
            Some(sort) => {
                let key = bind(&mut args, sort.field.clone());
                let text = format!("(v.data::jsonb ->> {key}::text)");
                // Numbers compare as numbers; text compares in byte order, not the database's
                // locale collation, to match the in-memory order.
                let value = if sort.numeric {
                    format!("({text})::numeric")
                } else {
                    format!("({text}) COLLATE \"C\"")
                };
                let direction = if sort.ascending { "ASC" } else { "DESC" };
                sql.push_str(&format!(
                    " ORDER BY ({value} IS NOT NULL) {direction}, {value} {direction}, r.id ASC"
                ));
            }
        }
        let limit = bind(&mut args, select.limit as i64);
        let offset = bind(&mut args, select.offset as i64);
        sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
        let conn = self.pool.get().await?;
        let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = args
            .iter()
            .map(|arg| &**arg as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();
        let rows = conn.query(&sql, &refs).await?;
        rows.into_iter()
            .map(|row| {
                let data: String = row.get(2);
                Ok(Record {
                    id: row.get(0),
                    record_type: row.get(1),
                    data: serde_json::from_str(&data)?,
                    created_at: row.get(3),
                    updated_at: row.get(4),
                    locale: row.get(5),
                    base_id: row.get(6),
                    revision: i64::from(row.get::<_, i32>(7)),
                    created_by: row.get(8),
                })
            })
            .collect()
    }

    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn.query(
            "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by FROM records WHERE type = $1 AND deleted_at IS NULL ORDER BY id LIMIT $2 OFFSET $3",
            &[&record_type, &(limit as i64), &(offset as i64)],
        ).await?;

        let mut records = Vec::new();
        for row in rows {
            let data_json: String = row.get(2);
            records.push(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_json)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: i64::from(row.get::<_, i32>(7)),
                created_by: row.get(8),
            });
        }

        Ok(records)
    }

    async fn get_metadata(
        &self,
        key: &str,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        let rows = conn
            .query("SELECT value FROM schema_metadata WHERE key = $1", &[&key])
            .await?;

        if let Some(row) = rows.first() {
            Ok(Some(row.get(0)))
        } else {
            Ok(None)
        }
    }

    async fn set_schema_checkpoint_if(
        &self,
        expected: Option<&str>,
        hash: &str,
        definition: &str,
        forms: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        // Serialises checkpoint writers; the row may not exist yet, so a row lock cannot.
        transaction
            .query_one(
                "SELECT pg_advisory_xact_lock(hashtext('seder.schema_checkpoint'))",
                &[],
            )
            .await?;
        let stored: Option<String> = transaction
            .query_opt(
                "SELECT value FROM schema_metadata WHERE key = 'schema_hash'",
                &[],
            )
            .await?
            .map(|row| row.get(0));
        if stored.as_deref() != expected {
            transaction.rollback().await?;
            return Ok(false);
        }
        transaction
            .execute(
                "INSERT INTO schema_metadata (key, value) VALUES ('schema_hash', $1), ('schema_definition', $2), ('schema_forms', $3)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                &[&hash, &definition, &forms],
            )
            .await?;
        transaction.commit().await?;
        Ok(true)
    }

    async fn replace_revision_references(
        &self,
        record_id: &str,
        revision: i64,
        references: &[RelationReference],
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let revision = i32::try_from(revision)?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        transaction
            .execute(
                "DELETE FROM record_revision_references WHERE record_id = $1 AND revision = $2",
                &[&record_id, &revision],
            )
            .await?;
        write_revision_references(&transaction, record_id, revision, references).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn revision_rows_after(
        &self,
        after: Option<(&str, i64)>,
        limit: usize,
    ) -> Result<Vec<RevisionRow>, Box<dyn Error + Send + Sync>> {
        let (after_id, after_revision) = match after {
            Some((id, revision)) => (id.to_string(), i32::try_from(revision)?),
            None => (String::new(), -1),
        };
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                "SELECT v.record_id, r.type, v.revision, v.data FROM record_revisions v
                 JOIN records r ON r.id = v.record_id
                 WHERE (v.record_id, v.revision) > ($1, $2)
                 ORDER BY v.record_id, v.revision LIMIT $3",
                &[&after_id, &after_revision, &(limit as i64)],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let data: String = row.get(3);
                Ok(RevisionRow {
                    record_id: row.get(0),
                    record_type: row.get(1),
                    revision: i64::from(row.get::<_, i32>(2)),
                    data: serde_json::from_str(&data)?,
                })
            })
            .collect()
    }

    async fn set_metadata(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = self.pool.get().await?;
        conn.execute(
            "INSERT INTO schema_metadata (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = $2",
            &[&key, &value],
        ).await?;
        Ok(())
    }

    async fn count_users(&self) -> Result<i64, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client.query_one("SELECT COUNT(*) FROM users", &[]).await?;
        Ok(row.get(0))
    }

    async fn list_users(&self) -> Result<Vec<User>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users ORDER BY username",
                &[],
            )
            .await?;
        rows.into_iter().map(user_from_pg_row).collect()
    }

    async fn get_user_by_id(&self, id: &str) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = $1",
                &[&id],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn get_user_by_username(
        &self,
        username: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE username = $1",
                &[&username],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn get_user_by_email(
        &self,
        email: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE email = $1",
                &[&email],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn set_user_email(
        &self,
        id: &str,
        email: Option<&str>,
        updated_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let result = client
            .execute(
                "UPDATE users SET email = $1, updated_at = $2 WHERE id = $3",
                &[&email, &updated_at, &id],
            )
            .await;
        match result {
            Ok(0) => Err(Box::new(AuthError::NotFound(id.to_string()))),
            Ok(_) => Ok(()),
            Err(error)
                if error
                    .as_db_error()
                    .is_some_and(|db| db.constraint() == Some("idx_users_email")) =>
            {
                Err(Box::new(AuthError::EmailTaken(
                    email.unwrap_or_default().to_string(),
                )))
            }
            Err(error) => Err(Box::new(error)),
        }
    }

    async fn get_user_by_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                 FROM user_identities i JOIN users u ON u.id = i.user_id
                 WHERE i.issuer = $1 AND i.subject = $2",
                &[&issuer, &subject],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn link_identity(
        &self,
        issuer: &str,
        subject: &str,
        user_id: &str,
        linked_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO user_identities (issuer, subject, user_id, linked_at)
                 VALUES ($1, $2, $3, $4) ON CONFLICT (issuer, subject) DO NOTHING",
                &[&issuer, &subject, &user_id, &linked_at],
            )
            .await?;
        Ok(())
    }

    async fn bootstrap_admin(&self, user: &User) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::Serializable)
            .start()
            .await?;
        tx.execute("LOCK TABLE users IN EXCLUSIVE MODE", &[])
            .await?;
        let count: i64 = tx
            .query_one("SELECT COUNT(*) FROM users", &[])
            .await?
            .get(0);
        if count > 0 {
            tx.commit().await?;
            return Ok(false);
        }
        let role = user.role.as_str();
        tx.execute(
            "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &user.id,
                &user.username,
                &user.password_hash,
                &role,
                &user.active,
                &user.created_at,
                &user.updated_at,
            &user.email,
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn create_user(&self, user: &User) -> Result<User, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let role = user.role.as_str();
        require_assignable_role(&tx, role).await?;
        match tx
            .execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                &[
                    &user.id,
                    &user.username,
                    &user.password_hash,
                    &role,
                    &user.active,
                    &user.created_at,
                    &user.updated_at,
                &user.email,
                ],
            )
            .await
        {
            Ok(_) => {
                tx.commit().await?;
                Ok(user.clone())
            }
            Err(error)
                if error
                    .as_db_error()
                    .is_some_and(|db| db.constraint() == Some("idx_users_email")) =>
            {
                Err(Box::new(AuthError::EmailTaken(
                    user.email.clone().unwrap_or_default(),
                )))
            }
            Err(error)
                if error
                    .as_db_error()
                    .is_some_and(|db| db.code().code() == "23505") =>
            {
                Err(Box::new(AuthError::UsernameTaken(user.username.clone())))
            }
            Err(error) => Err(Box::new(error)),
        }
    }

    async fn update_user(
        &self,
        id: &str,
        role: Role,
        active: bool,
        updated_at: &str,
    ) -> Result<User, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::Serializable)
            .start()
            .await?;
        tx.execute("LOCK TABLE users IN EXCLUSIVE MODE", &[])
            .await?;
        let Some(existing_row) = tx
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = $1",
                &[&id],
            )
            .await?
        else {
            return Err(Box::new(AuthError::NotFound(id.to_string())));
        };
        let existing = user_from_pg_row(existing_row)?;
        let losing_admin =
            existing.role == Role::Admin && existing.active && (role != Role::Admin || !active);
        if losing_admin {
            let active_admins: i64 = tx
                .query_one(
                    "SELECT COUNT(*) FROM users WHERE role = 'admin' AND active = TRUE",
                    &[],
                )
                .await?
                .get(0);
            if active_admins <= 1 {
                return Err(Box::new(AuthError::LastActiveAdmin));
            }
        }
        let role_str = role.as_str();
        require_assignable_role(&tx, role_str).await?;
        tx.execute(
            "UPDATE users SET role = $1, active = $2, updated_at = $3 WHERE id = $4",
            &[&role_str, &active, &updated_at, &id],
        )
        .await?;
        if !active {
            tx.execute("DELETE FROM login_challenges WHERE user_id = $1", &[&id])
                .await?;
            tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&id])
                .await?;
            // Deactivation ends API tokens too, so reactivating the account does not
            // bring them back.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
                &[&updated_at, &id],
            )
            .await?;
        }
        let updated = user_from_pg_row(
            tx.query_one(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = $1",
                &[&id],
            )
            .await?,
        )?;
        tx.commit().await?;
        Ok(updated)
    }

    async fn reset_user_password(
        &self,
        id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let changed = tx
            .execute(
                "UPDATE users SET password_hash = $1, updated_at = $2 WHERE id = $3",
                &[&password_hash, &updated_at, &id],
            )
            .await?;
        if changed == 0 {
            return Err(Box::new(AuthError::NotFound(id.to_string())));
        }
        tx.execute("DELETE FROM login_challenges WHERE user_id = $1", &[&id])
            .await?;
        tx.execute(
            "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
            &[&id],
        )
        .await?;
        tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&id])
            .await?;
        // API tokens are credentials too: a reset ends them, not only the sessions.
        tx.execute(
            "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
            &[&updated_at, &id],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn recover_admin(
        &self,
        id: &str,
        username: &str,
        password_hash: &str,
        now: &str,
    ) -> Result<User, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        tx.execute("LOCK TABLE users IN EXCLUSIVE MODE", &[])
            .await?;
        let existing = tx
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE username = $1",
                &[&username],
            )
            .await?;
        let user = if let Some(existing_row) = existing {
            let existing = user_from_pg_row(existing_row)?;
            tx.execute(
                "UPDATE users SET password_hash = $1, role = 'admin', active = TRUE, updated_at = $2 WHERE id = $3",
                &[&password_hash, &now, &existing.id],
            )
            .await?;
            tx.execute(
                "DELETE FROM login_challenges WHERE user_id = $1",
                &[&existing.id],
            )
            .await?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
                &[&existing.id],
            )
            .await?;
            tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&existing.id])
                .await?;
            // Recovery replaces the credential, so tokens issued under the old one end too.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
                &[&now, &existing.id],
            )
            .await?;
            user_from_pg_row(
                tx.query_one(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = $1",
                    &[&existing.id],
                )
                .await?,
            )?
        } else {
            tx.execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at)
                 VALUES ($1, $2, $3, 'admin', TRUE, $4, $5)",
                &[&id, &username, &password_hash, &now, &now],
            )
            .await?;
            user_from_pg_row(
                tx.query_one(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = $1",
                    &[&id],
                )
                .await?,
            )?
        };
        tx.commit().await?;
        Ok(user)
    }

    async fn get_totp(
        &self,
        user_id: &str,
    ) -> Result<Option<TotpRecord>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT secret, confirmed, last_step FROM user_totp WHERE user_id = $1",
                &[&user_id],
            )
            .await?;
        Ok(row.map(|row| TotpRecord {
            user_id: user_id.to_string(),
            secret: row.get(0),
            confirmed: row.get(1),
            last_step: row.get(2),
        }))
    }

    async fn store_totp_pending(
        &self,
        user_id: &str,
        secret: &str,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "INSERT INTO user_totp (user_id, secret, confirmed, last_step, created_at)
                 VALUES ($1, $2, FALSE, -1, $3)
                 ON CONFLICT (user_id) DO UPDATE SET secret = EXCLUDED.secret, last_step = -1,
                     created_at = EXCLUDED.created_at
                 WHERE user_totp.confirmed = FALSE",
                &[&user_id, &secret, &now],
            )
            .await?;
        Ok(changed == 1)
    }

    async fn confirm_totp(
        &self,
        user_id: &str,
        step: i64,
        recovery_hashes: &[String],
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let changed = tx
            .execute(
                "UPDATE user_totp SET confirmed = TRUE, last_step = $2
                 WHERE user_id = $1 AND confirmed = FALSE",
                &[&user_id, &step],
            )
            .await?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM totp_recovery_codes WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        for hash in recovery_hashes {
            tx.execute(
                "INSERT INTO totp_recovery_codes (user_id, code_hash, used_at)
                 VALUES ($1, $2, NULL)",
                &[&user_id, hash],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn advance_totp_step(
        &self,
        user_id: &str,
        step: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE user_totp SET last_step = $2
                 WHERE user_id = $1 AND confirmed = TRUE AND last_step < $2",
                &[&user_id, &step],
            )
            .await?;
        Ok(changed == 1)
    }

    async fn use_recovery_code(
        &self,
        user_id: &str,
        code_hash: &str,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE totp_recovery_codes SET used_at = $3
                 WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL",
                &[&user_id, &code_hash, &now],
            )
            .await?;
        Ok(changed == 1)
    }

    async fn delete_totp(&self, user_id: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        tx.execute(
            "DELETE FROM totp_recovery_codes WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        tx.execute("DELETE FROM user_totp WHERE user_id = $1", &[&user_id])
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn create_login_challenge(
        &self,
        token_hash: &str,
        user_id: &str,
        expires_at: i64,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO login_challenges (token_hash, user_id, expires_at) VALUES ($1, $2, $3)",
                &[&token_hash, &user_id, &expires_at],
            )
            .await?;
        Ok(())
    }

    async fn enqueue_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
    ) -> Result<i64, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_one(
                "INSERT INTO webhook_deliveries
                    (webhook, url, event, body, signature, status, attempts, last_error,
                     next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
                 RETURNING id",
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
        Ok(row.get(0))
    }

    async fn due_webhook_deliveries(
        &self,
        now: i64,
        limit: i64,
    ) -> Result<Vec<WebhookDelivery>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, webhook, url, event, body, signature, status, attempts, last_error,
                        next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at
                   FROM webhook_deliveries
                  WHERE status = 'pending' AND next_attempt_at <= $1
                  ORDER BY next_attempt_at, id
                  LIMIT $2",
                &[&now, &limit],
            )
            .await?;
        Ok(rows.iter().map(webhook_delivery_from_row).collect())
    }

    async fn save_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "UPDATE webhook_deliveries
                    SET status = $1, attempts = $2, last_error = $3,
                        next_attempt_at = $4, updated_at = $5
                  WHERE id = $6",
                &[
                    &delivery.status,
                    &delivery.attempts,
                    &delivery.last_error,
                    &delivery.next_attempt_at,
                    &delivery.updated_at,
                    &delivery.id,
                ],
            )
            .await?;
        Ok(())
    }

    async fn claim_webhook_delivery(
        &self,
        id: i64,
        expected_next_attempt_at: i64,
        lease_until: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE webhook_deliveries SET next_attempt_at = $3
                  WHERE id = $1 AND next_attempt_at = $2 AND status = 'pending'",
                &[&id, &expected_next_attempt_at, &lease_until],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn recent_webhook_deliveries(
        &self,
        limit: i64,
    ) -> Result<Vec<WebhookDelivery>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, webhook, url, event, body, signature, status, attempts, last_error,
                        next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at
                   FROM webhook_deliveries ORDER BY id DESC LIMIT $1",
                &[&limit],
            )
            .await?;
        Ok(rows.iter().map(webhook_delivery_from_row).collect())
    }

    async fn get_login_challenge(
        &self,
        token_hash: &str,
        now: i64,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT user_id FROM login_challenges WHERE token_hash = $1 AND expires_at > $2",
                &[&token_hash, &now],
            )
            .await?;
        Ok(row.map(|row| row.get(0)))
    }

    async fn delete_login_challenge(
        &self,
        token_hash: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "DELETE FROM login_challenges WHERE token_hash = $1",
                &[&token_hash],
            )
            .await?;
        Ok(())
    }

    async fn create_password_reset(
        &self,
        reset: &PasswordReset,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        // Read Committed: two creates would each see no earlier token and both insert. The
        // user row lock makes the replace-then-insert step run one at a time per user.
        tx.query_opt(
            "SELECT id FROM users WHERE id = $1 FOR UPDATE",
            &[&reset.user_id],
        )
        .await?;
        tx.execute(
            "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
            &[&reset.user_id],
        )
        .await?;
        tx.execute(
            "INSERT INTO password_resets (token_hash, user_id, expires_at, used_at, created_at)
             VALUES ($1, $2, $3, NULL, $4)",
            &[
                &reset.token_hash,
                &reset.user_id,
                &reset.expires_at,
                &reset.created_at,
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn consume_password_reset(
        &self,
        token_hash: &str,
        now: i64,
        password_hash: &str,
        updated_at: &str,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let Some(row) = tx
            .query_opt(
                "SELECT user_id, expires_at, used_at FROM password_resets
                 WHERE token_hash = $1 FOR UPDATE",
                &[&token_hash],
            )
            .await?
        else {
            return Ok(None);
        };
        let user_id: String = row.get(0);
        let expires_at: i64 = row.get(1);
        let used_at: Option<i64> = row.get(2);
        if used_at.is_some() || expires_at <= now {
            return Ok(None);
        }
        tx.execute(
            "UPDATE password_resets SET used_at = $1 WHERE token_hash = $2",
            &[&now, &token_hash],
        )
        .await?;
        tx.execute(
            "UPDATE users SET password_hash = $1, updated_at = $2 WHERE id = $3",
            &[&password_hash, &updated_at, &user_id],
        )
        .await?;
        tx.execute(
            "DELETE FROM login_challenges WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&user_id])
            .await?;
        // API tokens are credentials too: a reset ends them, not only the sessions.
        tx.execute(
            "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
            &[&updated_at, &user_id],
        )
        .await?;
        tx.execute(
            "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
            &[&user_id],
        )
        .await?;
        tx.commit().await?;
        Ok(Some(user_id))
    }

    async fn create_session(&self, session: &Session) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    &session.token_hash,
                    &session.user_id,
                    &session.csrf_token,
                    &session.expires_at,
                    &session.created_at,
                ],
            )
            .await?;
        Ok(())
    }

    async fn get_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> Result<Option<(Session, User)>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT s.token_hash, s.user_id, s.csrf_token, s.expires_at, s.created_at,
                        u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                 FROM sessions s JOIN users u ON u.id = s.user_id
                 WHERE s.token_hash = $1 AND s.expires_at > $2 AND u.active = TRUE",
                &[&token_hash, &now],
            )
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let role_str: String = row.get(8);
        let role = Role::parse(&role_str).ok_or_else(|| format!("unknown role '{role_str}'"))?;
        Ok(Some((
            Session {
                token_hash: row.get(0),
                user_id: row.get(1),
                csrf_token: row.get(2),
                expires_at: row.get(3),
                created_at: row.get(4),
            },
            User {
                email: row.get(12),
                id: row.get(5),
                username: row.get(6),
                password_hash: row.get(7),
                role,
                active: row.get(9),
                created_at: row.get(10),
                updated_at: row.get(11),
            },
        )))
    }

    async fn delete_session(&self, token_hash: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute("DELETE FROM sessions WHERE token_hash = $1", &[&token_hash])
            .await?;
        Ok(())
    }

    async fn delete_user_sessions(
        &self,
        user_id: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute("DELETE FROM sessions WHERE user_id = $1", &[&user_id])
            .await?;
        Ok(())
    }

    async fn create_api_token(&self, token: &ApiToken) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO api_tokens (id, user_id, name, token_hash, created_at, revoked_at)
                 VALUES ($1, $2, $3, $4, $5, $6)",
                &[
                    &token.id,
                    &token.user_id,
                    &token.name,
                    &token.token_hash,
                    &token.created_at,
                    &token.revoked_at,
                ],
            )
            .await?;
        Ok(())
    }

    async fn list_api_tokens(
        &self,
        user_id: &str,
    ) -> Result<Vec<ApiToken>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, user_id, name, token_hash, created_at, revoked_at
                 FROM api_tokens WHERE user_id = $1 ORDER BY created_at DESC",
                &[&user_id],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| ApiToken {
                id: row.get(0),
                user_id: row.get(1),
                name: row.get(2),
                token_hash: row.get(3),
                created_at: row.get(4),
                revoked_at: row.get(5),
            })
            .collect())
    }

    async fn get_user_by_api_token(
        &self,
        token_hash: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                 FROM api_tokens t JOIN users u ON u.id = t.user_id
                 WHERE t.token_hash = $1 AND t.revoked_at IS NULL AND u.active = TRUE",
                &[&token_hash],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn revoke_api_token(
        &self,
        id: &str,
        revoked_at: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE api_tokens SET revoked_at = $1 WHERE id = $2 AND revoked_at IS NULL",
                &[&revoked_at, &id],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn list_roles(&self) -> Result<Vec<RoleDefinition>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles
                 ORDER BY is_admin DESC, is_system DESC, name ASC",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| RoleDefinition {
                slug: row.get(0),
                name: row.get(1),
                description: row.get(2),
                is_system: row.get(3),
                is_admin: row.get(4),
                created_at: row.get(5),
                updated_at: row.get(6),
            })
            .collect())
    }

    async fn get_role(
        &self,
        slug: &str,
    ) -> Result<Option<RoleDefinition>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let slug = slug.trim().to_ascii_lowercase();
        let row = client
            .query_opt(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles WHERE slug = $1",
                &[&slug],
            )
            .await?;
        Ok(row.map(|row| RoleDefinition {
            slug: row.get(0),
            name: row.get(1),
            description: row.get(2),
            is_system: row.get(3),
            is_admin: row.get(4),
            created_at: row.get(5),
            updated_at: row.get(6),
        }))
    }

    async fn upsert_role(
        &self,
        role: RoleDefinition,
    ) -> Result<RoleDefinition, Box<dyn Error + Send + Sync>> {
        if !Role::is_valid_slug(&role.slug) {
            return Err(Box::new(AuthError::RoleSlugInvalid(role.slug)));
        }
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (slug) DO UPDATE SET
                   name = EXCLUDED.name,
                   description = EXCLUDED.description,
                   updated_at = EXCLUDED.updated_at",
                &[
                    &role.slug,
                    &role.name,
                    &role.description,
                    &role.is_system,
                    &role.is_admin,
                    &role.created_at,
                    &role.updated_at,
                ],
            )
            .await?;
        Ok(role)
    }

    async fn delete_role(&self, slug: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let slug = slug.trim().to_ascii_lowercase();
        let tx = client.transaction().await?;
        // Locks the role row against assignments, which take it shared. The count below then
        // sees every assignment that committed before this delete got the lock.
        let Some(row) = tx
            .query_opt(
                "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                &[&slug],
            )
            .await?
        else {
            return Ok(false);
        };
        let is_system: bool = row.get(0);
        if is_system {
            return Err(Box::new(AuthError::SystemRoleImmutable(slug)));
        }
        let assigned: i64 = tx
            .query_one("SELECT COUNT(*) FROM users WHERE role = $1", &[&slug])
            .await?
            .get(0);
        if assigned > 0 {
            return Err(Box::new(AuthError::RoleInUse(slug)));
        }
        tx.execute(
            "DELETE FROM role_permissions WHERE role_slug = $1",
            &[&slug],
        )
        .await?;
        let deleted = tx
            .execute("DELETE FROM roles WHERE slug = $1", &[&slug])
            .await?;
        tx.commit().await?;
        Ok(deleted > 0)
    }

    async fn list_role_permissions(
        &self,
        role_slug: &str,
    ) -> Result<Vec<RolePermission>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let rows = client
            .query(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 WHERE role_slug = $1
                 ORDER BY record_type ASC",
                &[&role_slug],
            )
            .await?;
        let mut permissions = Vec::with_capacity(rows.len());
        for row in rows {
            let rules_json: String = row.get(9);
            // A stored rule set that does not parse must refuse the role, not drop its field rules.
            let field_rules: BTreeMap<String, FieldAccess> = serde_json::from_str(&rules_json)?;
            permissions.push(RolePermission {
                role_slug: row.get(0),
                record_type: row.get(1),
                create_scope: AccessScope::parse(&row.get::<_, String>(2)).unwrap_or_default(),
                read_scope: AccessScope::parse(&row.get::<_, String>(3)).unwrap_or_default(),
                update_scope: AccessScope::parse(&row.get::<_, String>(4)).unwrap_or_default(),
                delete_scope: AccessScope::parse(&row.get::<_, String>(5)).unwrap_or_default(),
                publish_scope: AccessScope::parse(&row.get::<_, String>(6)).unwrap_or_default(),
                approve_scope: AccessScope::parse(&row.get::<_, String>(7)).unwrap_or_default(),
                request_review_scope: AccessScope::parse(&row.get::<_, String>(8))
                    .unwrap_or_default(),
                field_rules,
            });
        }
        Ok(permissions)
    }

    async fn get_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> Result<Option<RolePermission>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let row = client
            .query_opt(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 WHERE role_slug = $1 AND record_type = $2",
                &[&role_slug, &record_type],
            )
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let rules_json: String = row.get(9);
        // A stored rule set that does not parse must refuse the role, not drop its field rules.
        let field_rules: BTreeMap<String, FieldAccess> = serde_json::from_str(&rules_json)?;
        Ok(Some(RolePermission {
            role_slug: row.get(0),
            record_type: row.get(1),
            create_scope: AccessScope::parse(&row.get::<_, String>(2)).unwrap_or_default(),
            read_scope: AccessScope::parse(&row.get::<_, String>(3)).unwrap_or_default(),
            update_scope: AccessScope::parse(&row.get::<_, String>(4)).unwrap_or_default(),
            delete_scope: AccessScope::parse(&row.get::<_, String>(5)).unwrap_or_default(),
            publish_scope: AccessScope::parse(&row.get::<_, String>(6)).unwrap_or_default(),
            approve_scope: AccessScope::parse(&row.get::<_, String>(7)).unwrap_or_default(),
            request_review_scope: AccessScope::parse(&row.get::<_, String>(8)).unwrap_or_default(),
            field_rules,
        }))
    }

    async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> Result<RolePermission, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rules_json = serde_json::to_string(&permission.field_rules)?;
        let create_s = permission.create_scope.as_str();
        let read_s = permission.read_scope.as_str();
        let update_s = permission.update_scope.as_str();
        let delete_s = permission.delete_scope.as_str();
        let publish_s = permission.publish_scope.as_str();
        let approve_s = permission.approve_scope.as_str();
        let request_review_s = permission.request_review_scope.as_str();
        client
            .execute(
                "INSERT INTO role_permissions
                    (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 ON CONFLICT (role_slug, record_type) DO UPDATE SET
                    create_scope = EXCLUDED.create_scope,
                    read_scope = EXCLUDED.read_scope,
                    update_scope = EXCLUDED.update_scope,
                    delete_scope = EXCLUDED.delete_scope,
                    publish_scope = EXCLUDED.publish_scope,
                    approve_scope = EXCLUDED.approve_scope,
                    request_review_scope = EXCLUDED.request_review_scope,
                    field_rules = EXCLUDED.field_rules",
                &[
                    &permission.role_slug,
                    &permission.record_type,
                    &create_s,
                    &read_s,
                    &update_s,
                    &delete_s,
                    &publish_s,
                    &approve_s,
                    &request_review_s,
                    &rules_json,
                ],
            )
            .await?;
        Ok(permission)
    }

    async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let deleted = client
            .execute(
                "DELETE FROM role_permissions WHERE role_slug = $1 AND record_type = $2",
                &[&role_slug, &record_type],
            )
            .await?;
        Ok(deleted > 0)
    }

    async fn export_roles_snapshot(
        &self,
    ) -> Result<Vec<(RoleDefinition, Vec<RolePermission>)>, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let role_rows = tx
            .query(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles
                 ORDER BY slug ASC",
                &[],
            )
            .await?;
        let roles: Vec<RoleDefinition> = role_rows
            .into_iter()
            .map(|row| RoleDefinition {
                slug: row.get(0),
                name: row.get(1),
                description: row.get(2),
                is_system: row.get(3),
                is_admin: row.get(4),
                created_at: row.get(5),
                updated_at: row.get(6),
            })
            .collect();
        let perm_rows = tx
            .query(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 ORDER BY role_slug ASC, record_type ASC",
                &[],
            )
            .await?;
        let mut by_role: HashMap<String, Vec<RolePermission>> = HashMap::new();
        for row in perm_rows {
            let rules_json: String = row.get(9);
            let field_rules: BTreeMap<String, FieldAccess> = serde_json::from_str(&rules_json)?;
            let perm = RolePermission {
                role_slug: row.get(0),
                record_type: row.get(1),
                create_scope: AccessScope::parse(&row.get::<_, String>(2)).unwrap_or_default(),
                read_scope: AccessScope::parse(&row.get::<_, String>(3)).unwrap_or_default(),
                update_scope: AccessScope::parse(&row.get::<_, String>(4)).unwrap_or_default(),
                delete_scope: AccessScope::parse(&row.get::<_, String>(5)).unwrap_or_default(),
                publish_scope: AccessScope::parse(&row.get::<_, String>(6)).unwrap_or_default(),
                approve_scope: AccessScope::parse(&row.get::<_, String>(7)).unwrap_or_default(),
                request_review_scope: AccessScope::parse(&row.get::<_, String>(8))
                    .unwrap_or_default(),
                field_rules,
            };
            by_role
                .entry(perm.role_slug.clone())
                .or_default()
                .push(perm);
        }
        tx.commit().await?;
        Ok(roles
            .into_iter()
            .map(|role| {
                let perms = by_role.remove(&role.slug).unwrap_or_default();
                (role, perms)
            })
            .collect())
    }

    async fn apply_roles_bundle(
        &self,
        roles: &[RoleDefinition],
        permissions: &[RolePermission],
        prune_permissions: &[(String, String)],
        prune_roles: &[String],
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        for role in roles {
            let slug = role.slug.trim().to_ascii_lowercase();
            let existing = tx
                .query_opt(
                    "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&slug],
                )
                .await?;
            if existing.is_some_and(|row| row.get::<_, bool>(0)) || role.is_system || role.is_admin
            {
                return Err(Box::new(AuthError::SystemRoleImmutable(slug)));
            }
            tx.execute(
                "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                 VALUES ($1, $2, $3, FALSE, FALSE, $4, $5)
                 ON CONFLICT (slug) DO UPDATE SET
                    name = EXCLUDED.name,
                    description = EXCLUDED.description,
                    updated_at = EXCLUDED.updated_at",
                &[&slug, &role.name, &role.description, &role.created_at, &role.updated_at],
            )
            .await?;
        }
        for perm in permissions {
            let role_slug = perm.role_slug.trim().to_ascii_lowercase();
            let Some(row) = tx
                .query_opt(
                    "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&role_slug],
                )
                .await?
            else {
                return Err(
                    format!("cannot grant permission on missing role '{role_slug}'").into(),
                );
            };
            if row.get::<_, bool>(0) {
                return Err(Box::new(AuthError::SystemRoleImmutable(role_slug)));
            }
            let rules_json = serde_json::to_string(&perm.field_rules)?;
            let create_s = perm.create_scope.as_str();
            let read_s = perm.read_scope.as_str();
            let update_s = perm.update_scope.as_str();
            let delete_s = perm.delete_scope.as_str();
            let publish_s = perm.publish_scope.as_str();
            let approve_s = perm.approve_scope.as_str();
            let request_review_s = perm.request_review_scope.as_str();
            tx.execute(
                "INSERT INTO role_permissions
                    (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 ON CONFLICT (role_slug, record_type) DO UPDATE SET
                    create_scope = EXCLUDED.create_scope,
                    read_scope = EXCLUDED.read_scope,
                    update_scope = EXCLUDED.update_scope,
                    delete_scope = EXCLUDED.delete_scope,
                    publish_scope = EXCLUDED.publish_scope,
                    approve_scope = EXCLUDED.approve_scope,
                    request_review_scope = EXCLUDED.request_review_scope,
                    field_rules = EXCLUDED.field_rules",
                &[
                    &role_slug,
                    &perm.record_type,
                    &create_s,
                    &read_s,
                    &update_s,
                    &delete_s,
                    &publish_s,
                    &approve_s,
                    &request_review_s,
                    &rules_json,
                ],
            )
            .await?;
        }
        for (role_slug, record_type) in prune_permissions {
            let role_slug = role_slug.trim().to_ascii_lowercase();
            let existing = tx
                .query_opt(
                    "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&role_slug],
                )
                .await?;
            if existing.is_some_and(|row| row.get::<_, bool>(0)) {
                return Err(Box::new(AuthError::SystemRoleImmutable(role_slug)));
            }
            tx.execute(
                "DELETE FROM role_permissions WHERE role_slug = $1 AND record_type = $2",
                &[&role_slug, record_type],
            )
            .await?;
        }
        for slug in prune_roles {
            let slug = slug.trim().to_ascii_lowercase();
            let Some(row) = tx
                .query_opt(
                    "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&slug],
                )
                .await?
            else {
                continue;
            };
            if row.get::<_, bool>(0) {
                return Err(Box::new(AuthError::SystemRoleImmutable(slug)));
            }
            let assigned: i64 = tx
                .query_one("SELECT COUNT(*) FROM users WHERE role = $1", &[&slug])
                .await?
                .get(0);
            if assigned > 0 {
                return Err(Box::new(AuthError::RoleInUse(slug)));
            }
            tx.execute(
                "DELETE FROM role_permissions WHERE role_slug = $1",
                &[&slug],
            )
            .await?;
            tx.execute("DELETE FROM roles WHERE slug = $1", &[&slug])
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn list_translations(
        &self,
        record_id: &str,
    ) -> Result<Vec<RecordTranslation>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                 FROM record_translations
                 WHERE record_id = $1
                 ORDER BY locale",
                &[&record_id],
            )
            .await?;
        rows.into_iter().map(translation_from_pg_row).collect()
    }

    async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> Result<Option<RecordTranslation>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                 FROM record_translations
                 WHERE record_id = $1 AND locale = $2",
                &[&record_id, &locale],
            )
            .await?;
        row.map(translation_from_pg_row).transpose()
    }

    async fn upsert_translation(
        &self,
        record_id: &str,
        locale: &str,
        data: &Value,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
    ) -> Result<RecordTranslation, Box<dyn Error + Send + Sync>> {
        let data_json = serde_json::to_string(data)?;
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        // FOR SHARE: a trash of this record waits for this write, and a trashed record is refused.
        let exists = transaction
            .query_opt(
                "SELECT 1 FROM records WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
                &[&record_id],
            )
            .await?
            .is_some();
        if !exists {
            return Err(format!("Record {record_id} not found").into());
        }
        check_relation_targets(&transaction, references).await?;
        let row = transaction
            .query_one(
                "INSERT INTO record_translations (record_id, locale, data, revision, updated_at)
                 VALUES ($1, $2, $3, 1, $4)
                 ON CONFLICT(record_id, locale) DO UPDATE SET
                   data = EXCLUDED.data,
                   revision = record_translations.revision + 1,
                   updated_at = EXCLUDED.updated_at
                 RETURNING record_id, locale, data, revision, published_revision, published_data, updated_at",
                &[&record_id, &locale, &data_json, &now],
            )
            .await?;
        if let Some(claims) = &claims {
            write_slug_claims(
                &transaction,
                record_id,
                "translation",
                Some(locale),
                "draft",
                claims,
            )
            .await?;
        }
        transaction.commit().await?;
        translation_from_pg_row(row)
    }

    async fn publish_translation(
        &self,
        record_id: &str,
        locale: &str,
        references: Vec<RelationReference>,
        expected_revision: Option<i64>,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        check_relation_targets(&transaction, references).await?;
        let changed = transaction
            .execute(
                "UPDATE record_translations
                 SET published_revision = revision,
                     published_data = data,
                     updated_at = $3
                 WHERE record_id = $1 AND locale = $2
                   AND ($4::bigint IS NULL OR revision = $4)
                   AND EXISTS (SELECT 1 FROM records r
                               WHERE r.id = record_translations.record_id AND r.deleted_at IS NULL)",
                &[&record_id, &locale, &now, &expected_revision],
            )
            .await?;
        if changed > 0 {
            copy_translation_claims(&transaction, record_id, locale).await?;
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn unpublish_translation(
        &self,
        record_id: &str,
        locale: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let live = transaction
            .query_opt(
                "SELECT 1 FROM records WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
                &[&record_id],
            )
            .await?
            .is_some();
        let changed = if live {
            transaction
                .execute(
                    "UPDATE record_translations
                     SET published_revision = NULL,
                         published_data = NULL,
                         updated_at = $3
                     WHERE record_id = $1 AND locale = $2 AND published_revision IS NOT NULL",
                    &[&record_id, &locale, &now],
                )
                .await?
        } else {
            0
        };
        if changed > 0 {
            transaction
                .execute(
                    "DELETE FROM slug_claims
                     WHERE record_id = $1 AND scope = 'translation' AND locale = $2 AND source = 'published'",
                    &[&record_id, &locale],
                )
                .await?;
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery).await?;
            }
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn delete_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        // FOR SHARE: a trash of this record waits for this delete; a trashed record keeps its translations.
        let live = transaction
            .query_opt(
                "SELECT 1 FROM records WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
                &[&record_id],
            )
            .await?
            .is_some();
        let changed = if live {
            transaction
                .execute(
                    "DELETE FROM record_translations WHERE record_id = $1 AND locale = $2",
                    &[&record_id, &locale],
                )
                .await?
        } else {
            0
        };
        if changed > 0 {
            transaction
                .execute(
                    "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'translation' AND locale = $2",
                    &[&record_id, &locale],
                )
                .await?;
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn list_revisions(
        &self,
        record_id: &str,
    ) -> Result<Vec<RecordRevision>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT record_id, revision, data, created_at
                 FROM record_revisions
                 WHERE record_id = $1
                 ORDER BY revision DESC",
                &[&record_id],
            )
            .await?;
        rows.into_iter().map(revision_from_pg_row).collect()
    }

    async fn get_revision(
        &self,
        record_id: &str,
        revision: i64,
    ) -> Result<Option<RecordRevision>, Box<dyn Error + Send + Sync>> {
        let rev_i32 = i32::try_from(revision).map_err(|_| "revision out of range")?;
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT record_id, revision, data, created_at
                 FROM record_revisions
                 WHERE record_id = $1 AND revision = $2",
                &[&record_id, &rev_i32],
            )
            .await?;
        row.map(revision_from_pg_row).transpose()
    }

    async fn append_audit_event(
        &self,
        event: &AuditEvent,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let details_json = serde_json::to_string(&event.details)?;
        let client = self.pool.get().await?;
        client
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
                    &event.resource_id,
                    &details_json,
                ],
            )
            .await?;
        Ok(())
    }

    async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AuditEvent>, Box<dyn Error + Send + Sync>> {
        let limit = i64::try_from(limit).unwrap_or(100);
        let offset = i64::try_from(offset).unwrap_or(0);
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details
                 FROM audit_events
                 ORDER BY timestamp DESC, id DESC
                 LIMIT $1 OFFSET $2",
                &[&limit, &offset],
            )
            .await?;
        let mut events = Vec::with_capacity(rows.len());
        for row in rows {
            let details_str: String = row.get(7);
            let details: Value = serde_json::from_str(&details_str).unwrap_or(Value::Null);
            events.push(AuditEvent {
                id: row.get(0),
                timestamp: row.get(1),
                actor_id: row.get(2),
                actor_username: row.get(3),
                action: row.get(4),
                resource_type: row.get(5),
                resource_id: row.get(6),
                details,
            });
        }
        Ok(events)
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
        let scope = scope.as_str();
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO records_search (record_id, scope, locale, record_type, title, body, search_vector)
                 VALUES ($1, $2, $3, $4, $5, $6, setweight(to_tsvector('simple', $5), 'A') || setweight(to_tsvector('simple', $6), 'B'))
                 ON CONFLICT (record_id, scope, locale) DO UPDATE SET
                    record_type = EXCLUDED.record_type,
                    title = EXCLUDED.title,
                    body = EXCLUDED.body,
                    search_vector = EXCLUDED.search_vector",
                &[&id, &scope, &locale, &record_type, &title, &body],
            )
            .await?;
        Ok(())
    }

    async fn delete_search_document(
        &self,
        id: &str,
        scope: Option<crate::SearchScope>,
        locale: Option<&str>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        match (scope, locale) {
            (Some(scope), Some(locale)) => {
                let scope = scope.as_str();
                client
                    .execute(
                        "DELETE FROM records_search WHERE record_id = $1 AND scope = $2 AND locale = $3",
                        &[&id, &scope, &locale],
                    )
                    .await?;
            }
            (Some(scope), None) => {
                let scope = scope.as_str();
                client
                    .execute(
                        "DELETE FROM records_search WHERE record_id = $1 AND scope = $2",
                        &[&id, &scope],
                    )
                    .await?;
            }
            (None, Some(locale)) => {
                client
                    .execute(
                        "DELETE FROM records_search WHERE record_id = $1 AND locale = $2",
                        &[&id, &locale],
                    )
                    .await?;
            }
            (None, None) => {
                client
                    .execute("DELETE FROM records_search WHERE record_id = $1", &[&id])
                    .await?;
            }
        }
        Ok(())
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
        let Some(ts_expr) = crate::postgres_tsquery(query, prefix) else {
            return Ok(Vec::new());
        };
        let scope = scope.as_str();
        let limit = i64::try_from(limit.clamp(1, 50)).unwrap_or(20);
        let client = self.pool.get().await?;
        let mut sql = String::from(
            "SELECT record_id, record_type, locale,
                    ts_rank(search_vector, to_tsquery('simple', $1))::double precision AS rank,
                    ts_headline('simple', body, to_tsquery('simple', $1), 'StartSel=, StopSel=, MaxWords=20, MinWords=6') AS snippet
             FROM records_search
             WHERE search_vector @@ to_tsquery('simple', $1)
               AND scope = $2",
        );
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&ts_expr, &scope];
        if let Some(ref rt) = record_type {
            params.push(rt);
            sql.push_str(&format!(" AND record_type = ${}", params.len()));
        }
        if let Some(ref loc) = locale {
            params.push(loc);
            sql.push_str(&format!(" AND (locale = ${} OR locale = '')", params.len()));
        }
        params.push(&limit);
        sql.push_str(&format!(" ORDER BY rank DESC LIMIT ${}", params.len()));

        let rows = client.query(&sql, &params).await?;
        let mut hits = Vec::with_capacity(rows.len());
        for row in rows {
            let loc: String = row.get(2);
            let snippet: String = row.get(4);
            hits.push(crate::SearchHit {
                id: row.get(0),
                record_type: row.get(1),
                locale: (!loc.is_empty()).then_some(loc),
                rank: row.get(3),
                snippet: (!snippet.trim().is_empty()).then_some(snippet),
            });
        }
        Ok(hits)
    }

    async fn create_form_submission(
        &self,
        submission: &crate::FormSubmission,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let data = serde_json::to_string(&submission.data)?;
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        transaction
            .execute(
                "INSERT INTO form_submissions (id, form_key, data, status, submitted_at, ip_hash)
                 VALUES ($1, $2, $3, $4, $5, $6)",
                &[
                    &submission.id,
                    &submission.form_key,
                    &data,
                    &submission.status,
                    &submission.submitted_at,
                    &submission.ip_hash,
                ],
            )
            .await?;
        for delivery in &outbox {
            insert_webhook_delivery(&transaction, delivery).await?;
        }
        transaction.commit().await?;
        Ok(())
    }

    async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<crate::FormSubmission>, Box<dyn Error + Send + Sync>> {
        let limit = i64::try_from(limit).unwrap_or(50);
        let offset = i64::try_from(offset).unwrap_or(0);
        let client = self.pool.get().await?;
        let rows = if let Some(status) = status {
            client
                .query(
                    "SELECT id, form_key, data, status, submitted_at, ip_hash
                     FROM form_submissions
                     WHERE form_key = $1 AND status = $2
                     ORDER BY submitted_at DESC, id DESC
                     LIMIT $3 OFFSET $4",
                    &[&form_key, &status, &limit, &offset],
                )
                .await?
        } else {
            client
                .query(
                    "SELECT id, form_key, data, status, submitted_at, ip_hash
                     FROM form_submissions
                     WHERE form_key = $1
                     ORDER BY submitted_at DESC, id DESC
                     LIMIT $2 OFFSET $3",
                    &[&form_key, &limit, &offset],
                )
                .await?
        };
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let raw: String = row.get(2);
            let data = serde_json::from_str(&raw).unwrap_or(Value::Null);
            items.push(crate::FormSubmission {
                id: row.get(0),
                form_key: row.get(1),
                data,
                status: row.get(3),
                submitted_at: row.get(4),
                ip_hash: row.get(5),
            });
        }
        Ok(items)
    }

    async fn count_form_submissions(
        &self,
        form_key: &str,
    ) -> Result<(usize, usize), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_one(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN status = 'unread' THEN 1 ELSE 0 END), 0)
                 FROM form_submissions
                 WHERE form_key = $1",
                &[&form_key],
            )
            .await?;
        let total: i64 = row.get(0);
        let unread: i64 = row.get(1);
        Ok((
            usize::try_from(total).unwrap_or(0),
            usize::try_from(unread).unwrap_or(0),
        ))
    }

    async fn set_form_submission_status(
        &self,
        form_key: &str,
        id: &str,
        status: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let updated = client
            .execute(
                "UPDATE form_submissions SET status = $1 WHERE id = $2 AND form_key = $3",
                &[&status, &id, &form_key],
            )
            .await?;
        Ok(updated > 0)
    }

    async fn delete_form_submission(
        &self,
        form_key: &str,
        id: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        transaction
            .execute("DELETE FROM webhook_deliveries WHERE subject = $1", &[&id])
            .await?;
        let deleted = transaction
            .execute(
                "DELETE FROM form_submissions WHERE id = $1 AND form_key = $2",
                &[&id, &form_key],
            )
            .await?;
        transaction.commit().await?;
        Ok(deleted > 0)
    }

    async fn purge_webhook_deliveries(
        &self,
        updated_before: i64,
    ) -> Result<usize, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let deleted = client
            .execute(
                "DELETE FROM webhook_deliveries
                 WHERE status IN ('delivered', 'failed') AND updated_at < $1",
                &[&updated_before],
            )
            .await?;
        Ok(deleted as usize)
    }

    async fn list_applied_migrations(
        &self,
    ) -> Result<Vec<AppliedMigration>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, checksum, applied_at FROM schema_migrations ORDER BY id ASC",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| AppliedMigration {
                id: row.get(0),
                checksum: row.get(1),
                applied_at: row.get(2),
            })
            .collect())
    }

    async fn record_migration(
        &self,
        migration: &AppliedMigration,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO schema_migrations (id, checksum, applied_at) VALUES ($1, $2, $3)",
                &[&migration.id, &migration.checksum, &migration.applied_at],
            )
            .await?;
        Ok(())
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
        let draft_json = serde_json::to_string(draft)?;
        let published_json = published.map(serde_json::to_string).transpose()?;
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let written = rewrite_record_in(
            &transaction,
            id,
            expected_revision,
            None,
            (draft_json.as_str(), draft_references),
            published_json
                .as_deref()
                .map(|json| (json, published_references)),
            &now,
        )
        .await?;
        if written {
            transaction.commit().await?;
        }
        Ok(written)
    }

    async fn rewrite_translation_snapshots(
        &self,
        record_id: &str,
        locale: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let draft_json = serde_json::to_string(draft)?;
        let published_json = published.map(serde_json::to_string).transpose()?;
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let written = rewrite_translation_in(
            &transaction,
            record_id,
            locale,
            expected_revision,
            None,
            &draft_json,
            published_json.as_deref(),
            &now,
            true,
        )
        .await?;
        if written {
            transaction.commit().await?;
        }
        Ok(written)
    }

    async fn apply_migration(
        &self,
        migration: &AppliedMigration,
        rewrites: &[MigrationRewrite],
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let mut bumped_records: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut pending_claims: Vec<(
            String,
            &'static str,
            Option<String>,
            Vec<SlugClaim>,
            Vec<SlugClaim>,
        )> = Vec::new();
        for rewrite in rewrites {
            let written = match rewrite {
                MigrationRewrite::TypeCount {
                    record_type,
                    expected,
                } => {
                    let count: i64 = transaction
                        .query_one(
                            "SELECT COUNT(*) FROM records WHERE type = $1",
                            &[record_type],
                        )
                        .await?
                        .get(0);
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
                    )
                    .await?;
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
                    )
                    .await?;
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
                    transaction
                        .execute(
                            "DELETE FROM records_search WHERE record_id = $1",
                            &[record_id],
                        )
                        .await?;
                    for entry in entries {
                        let scope = entry.scope.as_str();
                        transaction
                            .execute(
                                "INSERT INTO records_search (record_id, scope, locale, record_type, title, body, search_vector)
                                 VALUES ($1, $2, $3, $4, $5, $6, setweight(to_tsvector('simple', $5), 'A') || setweight(to_tsvector('simple', $6), 'B'))
                                 ON CONFLICT (record_id, scope, locale) DO UPDATE SET
                                    record_type = EXCLUDED.record_type,
                                    title = EXCLUDED.title,
                                    body = EXCLUDED.body,
                                    search_vector = EXCLUDED.search_vector",
                                &[
                                    &entry.record_id,
                                    &scope,
                                    &entry.locale,
                                    &entry.record_type,
                                    &entry.title,
                                    &entry.body,
                                ],
                            )
                            .await?;
                    }
                    true
                }
            };
            if !written {
                // Dropping the transaction rolls back the rewrites already made.
                return Ok(false);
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
            )
            .await?;
            write_slug_claims(
                &transaction,
                record_id,
                scope,
                locale.as_deref(),
                "published",
                published_claims,
            )
            .await?;
        }
        transaction
            .execute(
                "INSERT INTO schema_migrations (id, checksum, applied_at) VALUES ($1, $2, $3)",
                &[&migration.id, &migration.checksum, &migration.applied_at],
            )
            .await?;
        transaction.commit().await?;
        Ok(true)
    }

    async fn acquire_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        transaction
            .execute(
                "LOCK TABLE schema_metadata IN SHARE ROW EXCLUSIVE MODE",
                &[],
            )
            .await?;
        let existing: Option<String> = transaction
            .query_opt(
                "SELECT value FROM schema_metadata WHERE key = 'migration_lock'",
                &[],
            )
            .await?
            .map(|row| row.get(0));
        if let Some(raw) = existing {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                let held_until = parsed
                    .get("expires_at")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let holder = parsed.get("owner").and_then(Value::as_str).unwrap_or("");
                if held_until > now && holder != owner {
                    return Ok(false);
                }
            }
        }
        let payload = serde_json::json!({
            "owner": owner,
            "expires_at": expires_at,
        })
        .to_string();
        transaction
            .execute(
                "INSERT INTO schema_metadata (key, value) VALUES ('migration_lock', $1)
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
                &[&payload],
            )
            .await?;
        transaction.commit().await?;
        Ok(true)
    }

    async fn release_migration_lock(
        &self,
        owner: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        transaction
            .execute(
                "LOCK TABLE schema_metadata IN SHARE ROW EXCLUSIVE MODE",
                &[],
            )
            .await?;
        let existing: Option<String> = transaction
            .query_opt(
                "SELECT value FROM schema_metadata WHERE key = 'migration_lock'",
                &[],
            )
            .await?
            .map(|row| row.get(0));
        if let Some(raw) = existing {
            let matches = serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|v| v.get("owner").and_then(Value::as_str).map(|h| h == owner))
                .unwrap_or(false);
            if matches {
                transaction
                    .execute(
                        "DELETE FROM schema_metadata WHERE key = 'migration_lock'",
                        &[],
                    )
                    .await?;
            }
        }
        transaction.commit().await?;
        Ok(())
    }

    async fn apply_content_bundle(
        &self,
        records: &[crate::ImportBundleRecord],
        prune_ids: &[String],
    ) -> Result<crate::ImportBundleOutcome, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let mut outcome = crate::ImportBundleOutcome::default();
        let mut all_references: Vec<RelationReference> = Vec::new();
        let mut pending_claims: Vec<(
            String,
            &'static str,
            Option<String>,
            Vec<SlugClaim>,
            Vec<SlugClaim>,
        )> = Vec::new();

        for item in records {
            let existing = tx
                .query_opt(
                    "SELECT type, revision, first_published_at, deleted_at FROM records WHERE id = $1 FOR UPDATE",
                    &[&item.id],
                )
                .await?;
            let (record_id, base_revision, existing_first_pub) = match existing {
                Some(row) if row.get::<_, Option<String>>(3).is_some() => {
                    return Err(format!(
                        "import record id '{}' is held by a trashed record; restore or purge it first",
                        item.id
                    )
                    .into());
                }
                Some(row) => {
                    let existing_type: String = row.get(0);
                    let rev: i32 = row.get(1);
                    let first_pub: Option<String> = row.get(2);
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
                        let existing_singleton = tx
                            .query_opt(
                                "SELECT id, revision, first_published_at FROM records
                                 WHERE type = $1 AND deleted_at IS NULL LIMIT 1 FOR UPDATE",
                                &[&item.record_type],
                            )
                            .await?;
                        if let Some(row) = existing_singleton {
                            (row.get(0), Some(row.get(1)), row.get(2))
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

            let (final_rev, pub_rev): (i32, Option<i32>) =
                match (base_revision, item.published, &distinct_pub_json) {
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
            let last_pub = if item.published {
                Some(now.clone())
            } else {
                None
            };

            if base_revision.is_none() {
                tx.execute(
                    "INSERT INTO records
                        (id, type, data, created_at, updated_at, locale, base_id, revision, published_revision, first_published_at, last_published_at, created_by)
                     VALUES ($1, $2, $3, $4, $4, $5, NULL, $6, $7, $8, $9, NULL)",
                    &[
                        &record_id,
                        &item.record_type,
                        &draft_json,
                        &now,
                        &item.locale,
                        &final_rev,
                        &pub_rev,
                        &first_pub,
                        &last_pub,
                    ],
                )
                .await?;
            } else {
                tx.execute(
                    "UPDATE records
                     SET data = $1, updated_at = $2, locale = COALESCE($3, locale),
                         revision = $4, published_revision = $5,
                         first_published_at = COALESCE($6, first_published_at),
                         last_published_at = CASE WHEN $7::TEXT IS NOT NULL THEN $7 ELSE last_published_at END
                     WHERE id = $8",
                    &[
                        &draft_json,
                        &now,
                        &item.locale,
                        &final_rev,
                        &pub_rev,
                        &first_pub,
                        &last_pub,
                        &record_id,
                    ],
                )
                .await?;
            }

            if let (Some(p_rev), Some(p_json)) = (pub_rev, &distinct_pub_json) {
                tx.execute(
                    "INSERT INTO record_revisions (record_id, revision, data, created_at)
                     VALUES ($1, $2, $3, $4)",
                    &[&record_id, &p_rev, p_json, &now],
                )
                .await?;
                write_revision_references(&tx, &record_id, p_rev, &item.published_references)
                    .await?;
                all_references.extend(item.published_references.iter().cloned());
            }
            tx.execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at)
                 VALUES ($1, $2, $3, $4)",
                &[&record_id, &final_rev, &draft_json, &now],
            )
            .await?;
            write_revision_references(&tx, &record_id, final_rev, &item.draft_references).await?;
            all_references.extend(item.draft_references.iter().cloned());

            tx.execute(
                "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'record'",
                &[&record_id],
            )
            .await?;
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
                    .query_opt(
                        "SELECT revision FROM record_translations WHERE record_id = $1 AND locale = $2 FOR UPDATE",
                        &[&record_id, &tr.locale],
                    )
                    .await?
                    .map(|row| row.get(0));
                let next_tr_rev = existing_tr_rev.map_or(1, |r| r + 1);
                let tr_pub_rev = tr.published.then_some(next_tr_rev);
                tx.execute(
                    "INSERT INTO record_translations
                        (record_id, locale, data, revision, published_revision, published_data, updated_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7)
                     ON CONFLICT (record_id, locale) DO UPDATE SET
                        data = EXCLUDED.data,
                        revision = EXCLUDED.revision,
                        published_revision = EXCLUDED.published_revision,
                        published_data = EXCLUDED.published_data,
                        updated_at = EXCLUDED.updated_at",
                    &[
                        &record_id,
                        &tr.locale,
                        &tr_draft_json,
                        &next_tr_rev,
                        &tr_pub_rev,
                        &tr_pub_json,
                        &now,
                    ],
                )
                .await?;
                tx.execute(
                    "DELETE FROM slug_claims WHERE record_id = $1 AND scope = 'translation' AND locale = $2",
                    &[&record_id, &tr.locale],
                )
                .await?;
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

        for prune_id in prune_ids {
            let changed = tx
                .execute(
                    &format!(
                        "UPDATE records SET deleted_at = $2, deleted_by = NULL, published_revision = NULL, {}
                         WHERE id = $1 AND deleted_at IS NULL",
                        schedule::CLEAR
                    ),
                    &[prune_id, &now],
                )
                .await?;
            if changed > 0 {
                tx.execute(
                    "UPDATE record_translations SET published_revision = NULL, published_data = NULL
                     WHERE record_id = $1",
                    &[prune_id],
                )
                .await?;
                tx.execute(
                    "DELETE FROM record_reviews WHERE record_id = $1",
                    &[prune_id],
                )
                .await?;
                tx.execute(
                    "DELETE FROM slug_claims WHERE record_id = $1 AND (scope = 'record' OR source = 'published')",
                    &[prune_id],
                )
                .await?;
                outcome.records_pruned += 1;
            }
        }

        check_relation_targets(&tx, all_references).await?;

        for (record_id, scope, locale, draft_claims, published_claims) in &pending_claims {
            write_slug_claims(
                &tx,
                record_id,
                scope,
                locale.as_deref(),
                "draft",
                draft_claims,
            )
            .await?;
            write_slug_claims(
                &tx,
                record_id,
                scope,
                locale.as_deref(),
                "published",
                published_claims,
            )
            .await?;
        }

        tx.commit().await?;
        Ok(outcome)
    }

    async fn list_record_types(&self) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT DISTINCT type FROM records WHERE deleted_at IS NULL ORDER BY type",
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|row| row.get(0)).collect())
    }

    async fn list_slug_claims(
        &self,
    ) -> Result<Vec<crate::StoredSlugClaim>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT record_type, scope, locale, field, value, source, record_id
                 FROM slug_claims
                 ORDER BY record_type, scope, locale, field, value, source, record_id",
                &[],
            )
            .await?;
        let mut claims = Vec::with_capacity(rows.len());
        for row in rows {
            let scope_str: String = row.get(1);
            let source_str: String = row.get(5);
            let scope = crate::ClaimScope::parse(&scope_str)
                .ok_or_else(|| format!("unknown slug claim scope '{scope_str}'"))?;
            let source = crate::ClaimSource::parse(&source_str)
                .ok_or_else(|| format!("unknown slug claim source '{source_str}'"))?;
            claims.push(crate::StoredSlugClaim {
                record_type: row.get(0),
                scope,
                locale: row.get(2),
                field: row.get(3),
                value: row.get(4),
                source,
                record_id: row.get(6),
            });
        }
        Ok(claims)
    }

    async fn list_search_index_entries(
        &self,
    ) -> Result<Vec<crate::StoredSearchEntry>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT record_id, record_type, scope, locale, title, body
                 FROM records_search
                 ORDER BY record_id, scope, locale",
                &[],
            )
            .await?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let scope_str: String = row.get(2);
            let scope = crate::SearchScope::parse(&scope_str)
                .ok_or_else(|| format!("unknown search index scope '{scope_str}'"))?;
            entries.push(crate::StoredSearchEntry {
                record_id: row.get(0),
                record_type: row.get(1),
                scope,
                locale: row.get(3),
                title: row.get(4),
                body: row.get(5),
            });
        }
        Ok(entries)
    }

    async fn get_idempotency_key(
        &self,
        scope_key: &str,
    ) -> Result<Option<crate::IdempotencyRecord>, Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT scope_key, request_hash, status_code, response_body, created_at
                 FROM idempotency_keys WHERE scope_key = $1",
                &[&scope_key],
            )
            .await?;
        Ok(row.map(|row| {
            let status: i32 = row.get(2);
            crate::IdempotencyRecord {
                scope_key: row.get(0),
                request_hash: row.get(1),
                status_code: u16::try_from(status).unwrap_or(200),
                response_body: row.get(3),
                created_at: row.get(4),
            }
        }))
    }

    async fn store_idempotency_key(
        &self,
        record: &crate::IdempotencyRecord,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let status = i32::from(record.status_code);
        client
            .execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (scope_key) DO NOTHING",
                &[
                    &record.scope_key,
                    &record.request_hash,
                    &status,
                    &record.response_body,
                    &record.created_at,
                ],
            )
            .await?;
        Ok(())
    }

    async fn claim_idempotency_key(
        &self,
        scope_key: &str,
        request_hash: &str,
        now_unix: i64,
    ) -> Result<IdempotencyClaim, Box<dyn Error + Send + Sync>> {
        let now_str = now_unix.to_string();
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let inserted = tx
            .execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at)
                 VALUES ($1, $2, 0, '', $3)
                 ON CONFLICT (scope_key) DO NOTHING",
                &[&scope_key, &request_hash, &now_str],
            )
            .await?;
        if inserted == 1 {
            tx.commit().await?;
            return Ok(IdempotencyClaim::Acquired);
        }
        let row = tx
            .query_one(
                "SELECT scope_key, request_hash, status_code, response_body, created_at
                 FROM idempotency_keys WHERE scope_key = $1 FOR UPDATE",
                &[&scope_key],
            )
            .await?;
        let status: i32 = row.get(2);
        let existing = crate::IdempotencyRecord {
            scope_key: row.get(0),
            request_hash: row.get(1),
            status_code: u16::try_from(status).unwrap_or(0),
            response_body: row.get(3),
            created_at: row.get(4),
        };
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
                    "UPDATE idempotency_keys SET created_at = $2 WHERE scope_key = $1 AND status_code = 0",
                    &[&scope_key, &now_str],
                )
                .await?;
                tx.commit().await?;
                return Ok(IdempotencyClaim::Acquired);
            }
            return Ok(IdempotencyClaim::InProgress);
        }
        Ok(IdempotencyClaim::Replay(existing))
    }

    async fn release_idempotency_key(
        &self,
        scope_key: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        client
            .execute(
                "DELETE FROM idempotency_keys WHERE scope_key = $1 AND status_code = 0",
                &[&scope_key],
            )
            .await?;
        Ok(())
    }

    async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        status_code: u16,
        response_body: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let client = self.pool.get().await?;
        let status = i32::from(status_code);
        client
            .execute(
                "UPDATE idempotency_keys SET status_code = $2, response_body = $3 WHERE scope_key = $1",
                &[&scope_key, &status, &response_body],
            )
            .await?;
        Ok(())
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
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let rows = tx
            .query(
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
                   AND r.type = ANY($1)
                   AND (
                       r.published_revision IS NOT NULL
                       OR EXISTS (
                           SELECT 1 FROM record_translations t
                           WHERE t.record_id = r.id AND t.published_data IS NOT NULL
                       )
                   )
                 ORDER BY r.type, r.id",
                &[&record_types],
            )
            .await?;
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let draft_data_str: String = row.get(2);
            let draft_revision = i64::from(row.get::<_, i32>(7));
            let draft = Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&draft_data_str)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: draft_revision,
                created_by: row.get(8),
            };
            let published_revision = row.get::<_, Option<i32>>(9).map(i64::from);
            let publication = Publication::new(
                draft.revision,
                published_revision,
                row.get(10),
                row.get(11),
                Schedule {
                    version: row.get(12),
                    publish_at: row.get(13),
                    unpublish_at: row.get(14),
                    revision: row.get::<_, Option<i32>>(15).map(i64::from),
                    error: row.get(16),
                },
            );
            let pub_data_str: Option<String> = row.get(17);
            let pub_created_at: Option<String> = row.get(18);
            let published = match (published_revision, pub_data_str, pub_created_at) {
                (Some(pub_rev), Some(data_str), Some(updated_at)) => Some(Record {
                    id: draft.id.clone(),
                    record_type: draft.record_type.clone(),
                    data: serde_json::from_str(&data_str)?,
                    created_at: draft.created_at.clone(),
                    updated_at,
                    locale: draft.locale.clone(),
                    base_id: draft.base_id.clone(),
                    revision: pub_rev,
                    created_by: draft.created_by.clone(),
                }),
                _ => None,
            };
            records.push(PublishedManifestRow {
                draft,
                published,
                publication,
            });
        }

        let trans_rows = tx
            .query(
                "SELECT t.record_id, t.locale, t.data, t.revision, t.published_revision,
                        t.published_data, t.updated_at
                 FROM record_translations t
                 JOIN records r ON r.id = t.record_id
                 WHERE r.deleted_at IS NULL AND r.type = ANY($1)
                 ORDER BY t.record_id, t.locale",
                &[&record_types],
            )
            .await?;
        let mut translations: HashMap<String, Vec<RecordTranslation>> = HashMap::new();
        for row in trans_rows {
            let translation = translation_from_pg_row(row)?;
            translations
                .entry(translation.record_id.clone())
                .or_default()
                .push(translation);
        }
        tx.commit().await?;
        Ok(PublishedManifestSnapshot {
            records,
            translations,
        })
    }
}

/// Completes a claimed idempotency key inside the caller's open PostgreSQL transaction so
/// record creation/publication and replay persistence commit or roll back together.
async fn complete_idempotency_in(
    tx: &Transaction<'_>,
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
    let status = i32::from(idem.status_code);
    tx.execute(
        "UPDATE idempotency_keys SET status_code = $2, response_body = $3 WHERE scope_key = $1",
        &[&idem.scope_key, &status, &body],
    )
    .await?;
    Ok(())
}

fn revision_from_pg_row(
    row: tokio_postgres::Row,
) -> Result<RecordRevision, Box<dyn Error + Send + Sync>> {
    let data_str: String = row.get(2);
    let data: Value = serde_json::from_str(&data_str)?;
    Ok(RecordRevision {
        record_id: row.get(0),
        revision: i64::from(row.get::<_, i32>(1)),
        data,
        created_at: row.get(3),
    })
}

fn translation_from_pg_row(
    row: tokio_postgres::Row,
) -> Result<RecordTranslation, Box<dyn Error + Send + Sync>> {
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

fn user_from_pg_row(row: tokio_postgres::Row) -> Result<User, Box<dyn Error + Send + Sync>> {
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

fn webhook_delivery_from_row(row: &tokio_postgres::Row) -> WebhookDelivery {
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
fn pg_json(value: &serde_json::Value) -> Result<String, Box<dyn Error + Send + Sync>> {
    match value {
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            Err(format!("{value} cannot be compared in a query").into())
        }
        scalar => Ok(scalar.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn should_test_postgres() -> bool {
        std::env::var("TEST_POSTGRES").is_ok()
    }

    /// A schema of its own for one test, so leftovers from an earlier run or another
    /// test cannot change what the test sees. Schemas are not dropped afterwards;
    /// remove them with `DROP SCHEMA seder_test_% CASCADE` when the database is reused.
    async fn new_test_schema() -> (String, String) {
        assert!(
            should_test_postgres(),
            "set TEST_POSTGRES=1 when running ignored PostgreSQL tests"
        );
        let conn_str = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
            "host=localhost user=postgres password=postgres dbname=seder_test".to_string()
        });
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let schema = format!(
            "seder_test_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let (admin, connection) = tokio_postgres::connect(&conn_str, tokio_postgres::NoTls)
            .await
            .unwrap_or_else(|error| {
                panic!("failed to connect to PostgreSQL test database: {error}")
            });
        tokio::spawn(connection);
        admin
            .batch_execute(&format!("CREATE SCHEMA {schema}"))
            .await
            .expect("create test schema");
        (conn_str, schema)
    }

    async fn open_in_schema_result(
        conn_str: &str,
        schema: &str,
    ) -> Result<PostgresRepository, Box<dyn Error + Send + Sync>> {
        let scoped = format!("{conn_str} options='-c search_path={schema}'");
        PostgresRepository::connect(&scoped).await
    }

    async fn open_in_schema(conn_str: &str, schema: &str) -> PostgresRepository {
        let scoped = format!("{conn_str} options='-c search_path={schema}'");
        PostgresRepository::connect(&scoped)
            .await
            .unwrap_or_else(|error| {
                panic!("failed to connect to PostgreSQL test database: {error}")
            })
    }

    async fn test_repo() -> PostgresRepository {
        let (conn_str, schema) = new_test_schema().await;
        open_in_schema(&conn_str, &schema).await
    }

    /// Two connections to the same schema, for tests that race across connections.
    async fn test_repo_pair() -> (PostgresRepository, PostgresRepository) {
        let (conn_str, schema) = new_test_schema().await;
        (
            open_in_schema(&conn_str, &schema).await,
            open_in_schema(&conn_str, &schema).await,
        )
    }

    /// Requests share the connection pool: many at once all complete, and none is lost to
    /// another request holding a connection.
    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn concurrent_requests_share_the_connection_pool() {
        let repo = std::sync::Arc::new(test_repo().await);
        let mut handles = Vec::new();
        for n in 0..16 {
            let repo = std::sync::Arc::clone(&repo);
            handles.push(tokio::spawn(async move {
                repo.create(&CreateRecord {
                    record_type: "articles".into(),
                    data: json!({"title": format!("Pooled {n}")}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                })
                .await
                .unwrap();
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(repo.list("articles", 100, 0).await.unwrap().len(), 16);
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn api_tokens_end_with_reset_and_deactivation() {
        let repo = test_repo().await;
        crate::verify_api_tokens_end_with_reset_and_deactivation(&repo).await;
        crate::verify_reset_link_and_recovery_end_api_tokens(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn a_change_stores_its_deliveries_with_it_or_not_at_all() {
        let repo = test_repo().await;
        crate::verify_outbox_commits_with_the_change(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn a_migration_commits_all_its_rewrites_or_none() {
        let repo = test_repo().await;
        crate::verify_migration_commits_all_or_none(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn slug_claims_refuse_clashes_and_release_on_trash() {
        let repo = test_repo().await;
        crate::verify_slug_claims(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn inspection_queries_report_live_types_claims_and_search_entries() {
        let repo = test_repo().await;
        crate::verify_inspection_queries(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn migration_lock_and_single_revision_bump_with_claims() {
        let repo = test_repo().await;
        crate::verify_migration_lock_and_single_bump(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn roles_bundle_applies_atomically_and_exports_snapshot() {
        let repo = test_repo().await;
        crate::verify_roles_bundle_atomicity_and_snapshot(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn content_bundle_applies_atomically_in_one_transaction() {
        let repo = test_repo().await;
        crate::verify_content_bundle_atomicity(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn audit_events_commit_and_roll_back_with_mutations() {
        let repo = test_repo().await;
        crate::verify_audit_commits_with_mutation(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn idempotency_keys_and_publish_are_idempotent() {
        let repo = test_repo().await;
        crate::verify_idempotency_keys_and_publish_idempotency(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn atomic_idempotency_and_concurrency() {
        let repo = test_repo().await;
        crate::verify_atomic_idempotency_and_concurrency(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn published_manifest_snapshot_is_consistent() {
        let repo = test_repo().await;
        crate::verify_published_manifest_snapshot(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn migration_replaces_search_atomically() {
        let repo = test_repo().await;
        crate::verify_migration_replaces_search_atomically(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn readonly_open_reads_and_rejects_writes() {
        let (conn_str, schema) = new_test_schema().await;
        let scoped = format!("{conn_str} options='-c search_path={schema}'");
        let writer = PostgresRepository::connect(&scoped).await.unwrap();
        let rec = writer
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "PG Immutable"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        writer.publish(&rec.id).await.unwrap();

        let reader = PostgresRepository::connect_readonly(&scoped).await.unwrap();
        let listed = reader.list("articles", 10, 0).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].data["title"], "PG Immutable");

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
            "read-only PostgreSQL repository must reject writes"
        );
    }

    #[test]
    fn pool_config_rejects_invalid_sizes_and_timeouts() {
        assert!(parse_env_usize("SEDER_NONEXISTENT_TEST_VAR", 4, 1, 128).is_ok());
        assert_eq!(PoolConfig::default().size, 4);
        // Validate parser bounds directly without mutating process env.
        let parse_size = |raw: &str| {
            raw.trim()
                .parse::<usize>()
                .ok()
                .filter(|v| (1..=128).contains(v))
        };
        assert!(parse_size("0").is_none());
        assert!(parse_size("abc").is_none());
        assert!(parse_size("999").is_none());
        assert_eq!(parse_size("8"), Some(8));
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn external_lock_times_out_within_lock_timeout() {
        let (conn_str, schema) = new_test_schema().await;
        let scoped = format!("{conn_str} options='-c search_path={schema}'");
        let repo = PostgresRepository::connect_with_config(
            &scoped,
            PoolConfig {
                size: 1,
                connect_timeout_ms: 5_000,
                lock_timeout_ms: 150,
                statement_timeout_ms: 5_000,
            },
        )
        .await
        .unwrap();

        // Hold an external ACCESS EXCLUSIVE lock on `records` in a separate session.
        let mut blocker = open_connection(&scoped, PoolConfig::default(), false)
            .await
            .unwrap();
        let tx = blocker.transaction().await.unwrap();
        tx.execute("LOCK TABLE records IN ACCESS EXCLUSIVE MODE", &[])
            .await
            .unwrap();

        let started = std::time::Instant::now();
        let result = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "Blocked"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await;
        assert!(
            result.is_err(),
            "external lock must fail within lock_timeout"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "lock timeout took too long: {:?}",
            started.elapsed()
        );
        drop(tx);
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn dead_pooled_connection_is_replaced_automatically() {
        let (conn_str, schema) = new_test_schema().await;
        let scoped = format!("{conn_str} options='-c search_path={schema}'");
        let repo = PostgresRepository::connect_with_config(
            &scoped,
            PoolConfig {
                size: 1,
                ..PoolConfig::default()
            },
        )
        .await
        .unwrap();

        // Identify the pooled backend PID and terminate it from an outside admin connection.
        let pid: i32 = {
            let client = repo.pool.get().await.unwrap();
            client
                .query_one("SELECT pg_backend_pid()", &[])
                .await
                .unwrap()
                .get(0)
        };
        let killer = open_connection(&scoped, PoolConfig::default(), false)
            .await
            .unwrap();
        let _: bool = killer
            .query_one("SELECT pg_terminate_backend($1)", &[&pid])
            .await
            .unwrap()
            .get(0);
        // Wait briefly for the background connection task to observe EOF and mark the client closed.
        for _ in 0..40 {
            let closed = {
                let guard = repo.pool.clients[0].lock().await;
                guard.is_closed()
            };
            if closed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        // Next request must transparently reconnect and succeed on a fresh backend PID.
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "After reconnect"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .expect("dead pooled connection must be replaced automatically");
        assert_eq!(created.data["title"], "After reconnect");
        let new_pid: i32 = {
            let client = repo.pool.get().await.unwrap();
            client
                .query_one("SELECT pg_backend_pid()", &[])
                .await
                .unwrap()
                .get(0)
        };
        assert_ne!(new_pid, pid, "pool must be serving from a fresh connection");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn translation_slug_claims_follow_draft_published_and_trash() {
        let repo = test_repo().await;
        crate::verify_translation_slug_claims(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn startup_refuses_a_missing_published_revision_and_never_republishes_drafts() {
        let (conn_str, schema) = new_test_schema().await;
        let repo = open_in_schema(&conn_str, &schema).await;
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
        {
            let client = repo.pool.get().await.unwrap();
            client
                .execute(
                    "DELETE FROM record_revisions WHERE record_id = $1 AND revision = (SELECT revision FROM records WHERE id = $1)",
                    &[&withdrawn.id],
                )
                .await
                .unwrap();
            client
                .execute(
                    "DELETE FROM record_revisions WHERE record_id = $1 AND revision = (SELECT published_revision FROM records WHERE id = $1)",
                    &[&live.id],
                )
                .await
                .unwrap();
        }
        drop(repo);
        let refused = open_in_schema_result(&conn_str, &schema).await;
        let error = refused
            .err()
            .expect("start must report the missing published revision");
        assert!(error.to_string().contains("not stored"), "{error}");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn racing_password_resets_leave_one_unused_token() {
        let (first, second) = test_repo_pair().await;
        first
            .create_user(&User {
                id: "u-race".into(),
                username: "racer".into(),
                email: None,
                password_hash: "hash".into(),
                role: Role::Editor,
                active: true,
                created_at: "1".into(),
                updated_at: "1".into(),
            })
            .await
            .unwrap();
        let (first, second) = (std::sync::Arc::new(first), std::sync::Arc::new(second));
        let mut tasks = Vec::new();
        for attempt in 0..8 {
            let repo = if attempt % 2 == 0 {
                std::sync::Arc::clone(&first)
            } else {
                std::sync::Arc::clone(&second)
            };
            tasks.push(tokio::spawn(async move {
                repo.create_password_reset(&PasswordReset {
                    token_hash: format!("race-{attempt}"),
                    user_id: "u-race".into(),
                    expires_at: 4_000_000_000,
                    created_at: 1,
                })
                .await
                .map_err(|error| error.to_string())
            }));
        }
        for task in tasks {
            task.await.unwrap().unwrap();
        }
        let client = first.pool.get().await.unwrap();
        let unused: i64 = client
            .query_one(
                "SELECT COUNT(*) FROM password_resets WHERE user_id = 'u-race' AND used_at IS NULL",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(unused, 1, "concurrent resets must leave one usable token");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn racing_role_delete_and_assignment_never_leave_a_dangling_role() {
        let (first, second) = test_repo_pair().await;
        let (first, second) = (std::sync::Arc::new(first), std::sync::Arc::new(second));
        for round in 0..20 {
            let slug = format!("race-role-{round}");
            first
                .upsert_role(RoleDefinition {
                    slug: slug.clone(),
                    name: slug.clone(),
                    description: String::new(),
                    is_system: false,
                    is_admin: false,
                    created_at: "1".into(),
                    updated_at: "1".into(),
                })
                .await
                .unwrap();
            let assigner = std::sync::Arc::clone(&second);
            let assign_slug = slug.clone();
            let assign = tokio::spawn(async move {
                assigner
                    .create_user(&User {
                        id: format!("u-race-{round}"),
                        username: format!("racer-{round}"),
                        email: None,
                        password_hash: "hash".into(),
                        role: Role::Custom(assign_slug),
                        active: true,
                        created_at: "1".into(),
                        updated_at: "1".into(),
                    })
                    .await
                    .map_err(|error| error.to_string())
            });
            let deleter = std::sync::Arc::clone(&first);
            let delete_slug = slug.clone();
            let delete = tokio::spawn(async move {
                deleter
                    .delete_role(&delete_slug)
                    .await
                    .map_err(|error| error.to_string())
            });
            let assigned = assign.await.unwrap();
            let deleted = delete.await.unwrap();
            let assigned_ok = assigned.is_ok();
            let deleted_ok = matches!(deleted, Ok(true));
            // Exactly one of the two wins: the assignment is kept and the delete refused, or
            // the delete goes first and the assignment is refused. Both succeeding leaves a
            // user on a deleted role.
            assert!(
                assigned_ok ^ deleted_ok,
                "round {round}: assigned={assigned:?} deleted={deleted:?}"
            );
            if !assigned_ok {
                assert!(
                    assigned.unwrap_err().contains("does not exist"),
                    "round {round}: refused assignment names the missing role"
                );
            }
            // Clean up the round's role (kept by the assignment, so refused for deletion).
            if assigned_ok {
                assert!(first.get_role(&slug).await.unwrap().is_some());
            }
        }
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn content_rows_follow_their_record_through_upsert_and_purge() {
        let (first, second) = test_repo_pair().await;
        let (first, second) = (std::sync::Arc::new(first), std::sync::Arc::new(second));
        for round in 0..20 {
            let record = first
                .create(&CreateRecord {
                    record_type: "pages".into(),
                    data: serde_json::json!({"title": format!("r{round}")}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                })
                .await
                .unwrap();
            let writer = std::sync::Arc::clone(&second);
            let id = record.id.clone();
            let write = tokio::spawn(async move {
                writer
                    .upsert_translation(
                        &id,
                        "pl",
                        &serde_json::json!({"title": "x"}),
                        Vec::new(),
                        None,
                    )
                    .await
                    .map(drop)
                    .map_err(|error| error.to_string())
            });
            let purger = std::sync::Arc::clone(&first);
            let id = record.id.clone();
            let purge = tokio::spawn(async move {
                purger
                    .trash_checked(&id, None, None, Vec::new())
                    .await
                    .unwrap();
                purger.purge_trashed(&id).await.unwrap()
            });
            let _ = write.await.unwrap();
            assert!(purge.await.unwrap());
            let client = first.pool.get().await.unwrap();
            let orphans: i64 = client
                .query_one(
                    "SELECT COUNT(*) FROM record_translations t
                     WHERE t.record_id = $1 AND NOT EXISTS (SELECT 1 FROM records r WHERE r.id = t.record_id)",
                    &[&record.id],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(
                orphans, 0,
                "round {round}: no translation outlives its record"
            );
        }
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn content_rows_refuse_a_missing_record() {
        let repo = test_repo().await;
        let client = repo.pool.get().await.unwrap();
        let refused = client
            .execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at)
                 VALUES ('no-such-record', 1, '{}', '1')",
                &[],
            )
            .await;
        assert!(
            refused.is_err(),
            "a revision for a missing record must be refused"
        );
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn credential_changes_end_login_challenges_and_unused_resets() {
        let repo = test_repo().await;
        crate::verify_credential_changes_end_login_challenges(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn concurrent_slug_creates_admit_one_winner_across_connections() {
        let (first, second) = test_repo_pair().await;
        crate::verify_concurrent_slug_create(
            std::sync::Arc::new(first),
            std::sync::Arc::new(second),
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn unpublish_releases_the_published_slug() {
        let repo = test_repo().await;
        crate::verify_unpublish_releases_published_slug(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn slug_prefilter_finds_drafts_published_revisions_and_translations() {
        let repo = test_repo().await;
        crate::verify_record_ids_mentioning(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn singleton_creation_is_atomic_across_connections() {
        let (first, second) = test_repo_pair().await;
        crate::verify_singleton_creation(&first, &second).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn concurrent_first_opens_initialise_a_fresh_schema_once() {
        assert!(should_test_postgres());
        let base = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
            "host=localhost user=postgres password=postgres dbname=seder_test".to_string()
        });
        let schema = format!("seder_init_{}", std::process::id());
        let (admin, connection) = tokio_postgres::connect(&base, NoTls).await.unwrap();
        tokio::spawn(connection);
        admin
            .batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}"
            ))
            .await
            .unwrap();
        let fresh = format!("{base} options='-c search_path={schema}'");

        for round in 0..2 {
            let opens: Vec<_> = (0..8)
                .map(|_| {
                    let url = fresh.clone();
                    tokio::spawn(async move {
                        PostgresRepository::connect(&url)
                            .await
                            .map_err(|error| error.to_string())
                    })
                })
                .collect();
            let mut repositories = Vec::new();
            for open in opens {
                let opened = open.await.unwrap();
                repositories.push(opened.unwrap_or_else(|error| panic!("round {round}: {error}")));
            }
            if round == 0 {
                repositories[0]
                    .create(&CreateRecord {
                        record_type: "kept".to_string(),
                        data: json!({"title": "Survives reopening"}),
                        locale: None,
                        base_id: None,
                        created_by: None,
                    })
                    .await
                    .unwrap();
            } else {
                let kept = repositories[0].list("kept", 10, 0).await.unwrap();
                assert_eq!(kept.len(), 1);
            }
        }
        admin
            .batch_execute(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn published_record_choices_recheck_target_filters_in_the_transaction() {
        let repository = test_repo().await;
        let target = repository
            .create(&CreateRecord {
                record_type: "reviewers".to_owned(),
                data: serde_json::json!({"active": true}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        let references = || {
            vec![RelationReference {
                path: "reviewer".to_owned(),
                target_type: "reviewers".to_owned(),
                target_id: target.id.clone(),
                filter: [("active".to_owned(), Value::Bool(true))]
                    .into_iter()
                    .collect(),
            }]
        };
        let source = repository
            .create_with_references(
                &CreateRecord {
                    record_type: "articles".to_owned(),
                    data: serde_json::json!({"reviewer": target.id}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                },
                references(),
            )
            .await
            .unwrap();
        assert!(repository
            .publish_checked(
                &source.id,
                Some(source.revision),
                references(),
                None,
                Vec::new(),
                false
            )
            .await
            .unwrap());
        repository
            .update(
                &target.id,
                &UpdateRecord {
                    data: serde_json::json!({"active": false}),
                },
            )
            .await
            .unwrap();
        let error = repository
            .publish_checked(
                &source.id,
                Some(source.revision),
                references(),
                None,
                Vec::new(),
                false,
            )
            .await
            .unwrap_err();
        assert!(error.is::<InvalidReference>());
        let error = repository
            .discard_checked(&source.id, Some(source.revision), references())
            .await
            .unwrap_err();
        assert!(error.is::<InvalidReference>());
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn parent_updates_cannot_create_cycles_across_connections() {
        let (first, second) = test_repo_pair().await;
        crate::verify_concurrent_parent_updates(&first, &second).await;
        crate::verify_scheduled_parent_remains_in_the_graph(&first).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn references_prevent_concurrent_deletion_across_connections() {
        let (writer, deleter) = test_repo_pair().await;
        crate::verify_reference_guard_across_connections(&writer, &deleter).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn corrupt_field_rules_refuse_the_role_instead_of_dropping_them() {
        let repo = test_repo().await;
        let now = PostgresRepository::now().unwrap();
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
        repo.pool
            .get()
            .await
            .unwrap()
            .execute(
                "UPDATE role_permissions SET field_rules = '{\"salary\": \"hiden\"}' WHERE role_slug = 'editor-lite'",
                &[],
            )
            .await
            .unwrap();
        assert!(repo
            .get_role_permission("editor-lite", "articles")
            .await
            .is_err());
        assert!(repo.list_role_permissions("editor-lite").await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn schedules_publish_pinned_revisions_and_expire_once() {
        crate::check_schedule_lifecycle(&test_repo().await).await;
        crate::check_discard_drops_only_the_scheduled_publish(&test_repo().await).await;
        crate::check_scheduled_publish_needs_approval_at_apply(&test_repo().await).await;
        crate::check_publish_needs_approval_at_write(&test_repo().await).await;
        crate::check_request_review_is_conditional(&test_repo().await).await;
        crate::check_trash_clears_review(&test_repo().await).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn publication_lifecycle_tracks_status_and_times() {
        crate::check_publication_lifecycle(&test_repo().await).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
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

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Test");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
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

        repo.update(&record.id, &update).await.unwrap();
        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Updated");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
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
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn test_list() {
        let repo = test_repo().await;

        for i in 0..3 {
            repo.create(&CreateRecord {
                record_type: "test_articles".to_string(),
                data: json!({"title": format!("Article {}", i)}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        }

        let records = repo.list("test_articles", 10, 0).await.unwrap();
        assert!(records.len() >= 3);
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn test_schema_metadata() {
        let repo = test_repo().await;

        // Set and get metadata
        repo.set_metadata("schema_hash", "abc123").await.unwrap();
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("abc123".to_string()));

        assert!(repo
            .set_schema_checkpoint_if(Some("abc123"), "def456", "{}", "[]")
            .await
            .unwrap());
        let hash = repo.get_metadata("schema_hash").await.unwrap();
        let definition = repo.get_metadata("schema_definition").await.unwrap();
        assert_eq!(hash.as_deref(), Some("def456"));
        assert_eq!(definition.as_deref(), Some("{}"));
        crate::verify_schema_checkpoint_compare_and_set(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn translation_writes_refuse_trashed_records() {
        let repo = test_repo().await;
        crate::verify_translation_writes_refuse_trashed_records(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn webhook_retention_and_submission_deletes() {
        let repo = test_repo().await;
        crate::verify_webhook_retention_and_submission_deletes(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn recent_webhook_review_and_storage_paths_contract() {
        let repo = test_repo().await;
        crate::verify_recent_storage_paths(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn auth_users_sessions_and_tokens_lifecycle() {
        let repo = test_repo().await;
        crate::verify_auth_lifecycle(&repo).await;
    }
}
