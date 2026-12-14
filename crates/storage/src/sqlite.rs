use crate::{
    hierarchy, inspect_active_references, schedule, CreateRecord, DuePublication, HierarchyParent,
    InvalidReference, Publication, Record, ReferenceInspector, RelationReference, Repository,
    Schedule, ScheduleChange, SingletonExists, SortOptions, UpdateRecord,
};
use async_trait::async_trait;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;
use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, Mutex};

pub struct SqliteRepository {
    conn: Arc<Mutex<Connection>>,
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

fn check_relation_targets(
    connection: &Connection,
    references: Vec<RelationReference>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut statement = connection.prepare("SELECT type, data FROM records WHERE id = ?1")?;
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
         WHERE r.id <> ?1 ORDER BY r.id",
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
    Ok(())
}

impl SqliteRepository {
    pub async fn connect(path: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let path = path.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = Connection::open(&path)?;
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
                );",
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO record_revisions (record_id, revision, data, created_at)
                 SELECT id, revision, data, updated_at FROM records",
                [],
            )?;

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

#[async_trait]
impl Repository for SqliteRepository {
    async fn create_checked(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
        singleton: bool,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let id = Self::generate_id()?;
        let now = Self::now()?;
        let data_json = serde_json::to_string(&record.data)?;
        let record_type = record.record_type.clone();
        let data = record.data.clone();

        let conn = self.conn.clone();
        let id_clone = id.clone();
        let record_type_clone = record_type.clone();
        let data_json_clone = data_json.clone();
        let now_clone = now.clone();

        let locale_clone = record.locale.clone();
        let base_id_clone = record.base_id.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if singleton {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE type = ?1)",
                    [&record_type_clone],
                    |row| row.get(0),
                )?;
                if exists {
                    return Err(Box::new(SingletonExists(record_type_clone)) as Box<dyn Error + Send + Sync>);
                }
            }
            if !references.is_empty() {
                check_relation_targets(&transaction, references)?;
            }
            transaction.execute(
                "INSERT INTO records (id, type, data, created_at, updated_at, locale, base_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![&id_clone, &record_type_clone, &data_json_clone, &now_clone, &now_clone, &locale_clone, &base_id_clone],
            )?;
            transaction.execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at) VALUES (?1, 1, ?2, ?3)",
                params![&id_clone, &data_json_clone, &now_clone],
            )?;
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
        })
    }

    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision FROM records WHERE id = ?1"
            )?;

            let mut rows = stmt.query(params![&id])?;

            if let Some(row) = rows.next()? {
                let data_json: String = row.get(2)?;
                Ok(Some(Record {
                    id: row.get(0)?,
                    record_type: row.get(1)?,
                    data: serde_json::from_str(&data_json)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                    locale: row.get(5)?,
                    base_id: row.get(6)?,
                    revision: row.get(7)?,
                }))
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn update_checked(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let now = Self::now()?;
        let data_json = serde_json::to_string(&record.data)?;
        let id = id.to_string();
        let data = record.data.clone();

        let conn = self.conn.clone();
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
                check_relation_targets(&transaction, references)?;
            }
            let (record_type, next_revision): (String, i64) = transaction.query_row(
                "SELECT type, (SELECT MAX(revision) + 1 FROM record_revisions WHERE record_id = ?1)
                 FROM records WHERE id = ?1",
                params![&id_clone],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;

            transaction.execute(
                "UPDATE records SET data = ?1, updated_at = ?2, revision = ?3 WHERE id = ?4",
                params![&data_json_clone, &now_clone, next_revision, &id_clone],
            )?;
            transaction.execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![&id_clone, next_revision, &data_json_clone, &now_clone],
            )?;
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
        })
    }

    async fn check_vocabulary_hierarchy(
        &self,
        vocabulary: &str,
        field: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = self.conn.clone();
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
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(inspector) = inspector {
                check_inbound_references(&transaction, &id, &inspector)?;
            }
            transaction.execute(
                "DELETE FROM record_revisions WHERE record_id = ?1",
                params![&id],
            )?;
            let affected =
                transaction.execute("DELETE FROM records WHERE id = ?1", params![&id])?;
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(affected > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn publish_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let now = Self::now()?;
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            check_relation_targets(&transaction, references)?;
            let changed = transaction.execute(
                &format!(
                    "UPDATE records SET published_revision = revision, last_published_at = ?2,
                   first_published_at = COALESCE(first_published_at, ?2), {}
                 WHERE id = ?1 AND (?3 IS NULL OR revision = ?3)",
                    schedule::CLEAR
                ),
                params![id, now, expected],
            )?;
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
        let conn = self.conn.clone();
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
        let conn = self.conn.clone();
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

    async fn unpublish(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let changed = conn.execute(
                &format!(
                    "UPDATE records SET published_revision = NULL, {} WHERE id = ?1",
                    schedule::CLEAR
                ),
                params![id],
            )?;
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
        let conn = self.conn.clone();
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
        let conn = self.conn.clone();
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
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let (id, version, expires) = (due.id.clone(), due.version, due.expires);
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = if expires {
                transaction.execute(schedule::EXPIRE, params![id, version])?
            } else {
                check_relation_targets(&transaction, references)?;
                transaction.execute(schedule::PUBLISH, params![id, version, now.to_string()])?
            };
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
        let conn = self.conn.clone();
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
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision
                 FROM records r JOIN record_revisions v
                   ON v.record_id = r.id AND v.revision = r.published_revision
                 WHERE r.id = ?1",
            )?;
            let mut rows = statement.query(params![id])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let data: String = row.get(2)?;
            Ok(Some(Record {
                id: row.get(0)?,
                record_type: row.get(1)?,
                data: serde_json::from_str(&data)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
                locale: row.get(5)?,
                base_id: row.get(6)?,
                revision: row.get(7)?,
            }))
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
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision
                 FROM records r JOIN record_revisions v
                   ON v.record_id = r.id AND v.revision = r.published_revision
                 WHERE r.type = ?1 ORDER BY r.id LIMIT ?2 OFFSET ?3",
            )?;
            let rows = statement.query_map(params![record_type, limit, offset], record_from_row)?;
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
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision FROM records WHERE type = ?1 ORDER BY id LIMIT ?2 OFFSET ?3"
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
        let conn = self.conn.clone();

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

    async fn set_schema_checkpoint(
        &self,
        hash: &str,
        definition: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = self.conn.clone();
        let hash = hash.to_owned();
        let definition = definition.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO schema_metadata (key, value) VALUES ('schema_hash', ?1), ('schema_definition', ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![hash, definition],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        }).await?
    }

    async fn set_metadata(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let key = key.to_string();
        let value = value.to_string();
        let conn = self.conn.clone();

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

    async fn list_filtered(
        &self,
        record_type: &str,
        filter: Option<&Value>,
        sort: Option<&SortOptions>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let record_type = record_type.to_string();
        let conn = self.conn.clone();

        // Build WHERE clause from filter
        let (where_clause, filter_json) = if let Some(f) = filter {
            let obj = f.as_object().ok_or("Filter must be JSON object")?;
            let conditions: Vec<String> = obj
                .keys()
                .map(|k| {
                    format!(
                        "json_extract(data, '$.{}') = json_extract(?2, '$.{}')",
                        k, k
                    )
                })
                .collect();
            if conditions.is_empty() {
                (String::new(), None)
            } else {
                (
                    format!(" AND {}", conditions.join(" AND ")),
                    Some(serde_json::to_string(f)?),
                )
            }
        } else {
            (String::new(), None)
        };

        // Build ORDER BY clause
        let order_clause = if let Some(s) = sort {
            format!(
                " ORDER BY json_extract(data, '$.{}') {}",
                s.field,
                if s.ascending { "ASC" } else { "DESC" }
            )
        } else {
            String::new()
        };

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| format!("SQLite lock poisoned: {error}"))?;

            let mut records = Vec::new();

            if let Some(fj) = filter_json {
                let sql = format!(
                    "SELECT id, type, data, created_at, updated_at, locale, base_id, revision FROM records WHERE type = ?1{}{} LIMIT ?3 OFFSET ?4",
                    where_clause,
                    order_clause
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![&record_type, &fj, limit, offset], record_from_row)?;
                for record in rows {
                    records.push(record?);
                }
            } else {
                let sql = format!(
                    "SELECT id, type, data, created_at, updated_at, locale, base_id, revision FROM records WHERE type = ?1{} LIMIT ?2 OFFSET ?3",
                    order_clause
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![&record_type, limit, offset], record_from_row)?;
                for record in rows {
                    records.push(record?);
                }
            }

            Ok::<_, Box<dyn Error + Send + Sync>>(records)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn test_repo() -> SqliteRepository {
        SqliteRepository::connect(":memory:").await.unwrap()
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
    async fn schedules_publish_pinned_revisions_and_expire_once() {
        crate::check_schedule_lifecycle(&test_repo().await).await;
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
}
