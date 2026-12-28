//! `SourceRepository` implementation for `SqliteRepository` (ADR 0102).

use super::{
    insert_webhook_delivery, params, write_revision_references, write_slug_claims, Arc, Error,
    OptionalExtension, RevisionConflict, SqliteRepository, TransactionBehavior,
};
use crate::{SourceItem, SourceRun, SourceUpdateCommand, SourceVersion, StorageResult};
use async_trait::async_trait;

pub(super) const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS source_items (
        source TEXT NOT NULL,
        external_id TEXT NOT NULL,
        record_id TEXT NOT NULL,
        missing_since INTEGER,
        withdrawn_revision INTEGER,
        acknowledged INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (source, external_id)
    );
    CREATE INDEX IF NOT EXISTS source_items_missing ON source_items (source, missing_since)
        WHERE missing_since IS NOT NULL;
    CREATE TABLE IF NOT EXISTS source_runs (
        source TEXT PRIMARY KEY,
        owner TEXT NOT NULL,
        lease_until INTEGER NOT NULL,
        started_at INTEGER NOT NULL,
        finished_at INTEGER,
        report TEXT
    );";

type BoxError = Box<dyn Error + Send + Sync>;

fn item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SourceItem> {
    Ok(SourceItem {
        external_id: row.get(0)?,
        record_id: row.get(1)?,
        missing_since: row.get(2)?,
        withdrawn_revision: row.get(3)?,
        acknowledged: row.get(4)?,
    })
}

#[async_trait]
impl crate::SourceRepository for SqliteRepository {
    async fn source_items(&self, source: &str) -> StorageResult<Vec<SourceItem>> {
        let conn = Arc::clone(&self.conn);
        let source = source.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| error.to_string())?;
            let mut statement = conn.prepare(
                "SELECT external_id, record_id, missing_since, withdrawn_revision, acknowledged
                 FROM source_items WHERE source = ?1 ORDER BY external_id",
            )?;
            let items = statement
                .query_map([source], item_from_row)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok::<_, BoxError>(items)
        })
        .await?
        .map_err(Into::into)
    }

    async fn missing_source_items(&self, source: &str) -> StorageResult<Vec<SourceItem>> {
        let conn = Arc::clone(&self.conn);
        let source = source.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| error.to_string())?;
            let mut statement = conn.prepare(
                "SELECT external_id, record_id, missing_since, withdrawn_revision, acknowledged
                 FROM source_items
                 WHERE source = ?1 AND missing_since IS NOT NULL
                 ORDER BY missing_since DESC, external_id",
            )?;
            let items = statement
                .query_map([source], item_from_row)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok::<_, BoxError>(items)
        })
        .await?
        .map_err(Into::into)
    }

    async fn acknowledge_source_item(&self, source: &str, record_id: &str) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let (source, record_id) = (source.to_string(), record_id.to_string());
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| error.to_string())?;
            let changed = conn.execute(
                "UPDATE source_items SET acknowledged = 1
                 WHERE source = ?1 AND record_id = ?2 AND missing_since IS NOT NULL AND acknowledged = 0",
                params![source, record_id],
            )?;
            Ok::<_, BoxError>(changed > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn save_source_item(&self, source: &str, item: &SourceItem) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let source = source.to_string();
        let item = item.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| error.to_string())?;
            conn.execute(
                "INSERT INTO source_items (source, external_id, record_id, missing_since, withdrawn_revision, acknowledged)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (source, external_id) DO UPDATE SET record_id = excluded.record_id,
                   missing_since = excluded.missing_since,
                   withdrawn_revision = excluded.withdrawn_revision,
                   acknowledged = excluded.acknowledged",
                params![
                    source,
                    item.external_id,
                    item.record_id,
                    item.missing_since,
                    item.withdrawn_revision,
                    item.acknowledged
                ],
            )?;
            Ok::<_, BoxError>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn claim_source_run(
        &self,
        source: &str,
        owner: &str,
        now: i64,
        lease_until: i64,
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let (source, owner) = (source.to_string(), owner.to_string());
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| error.to_string())?;
            let changed = conn.execute(
                "INSERT INTO source_runs (source, owner, lease_until, started_at) VALUES (?1, ?2, ?4, ?3)
                 ON CONFLICT (source) DO UPDATE SET
                   started_at = CASE WHEN owner = excluded.owner THEN started_at ELSE excluded.started_at END,
                   finished_at = NULL, owner = excluded.owner, lease_until = excluded.lease_until
                 WHERE owner = excluded.owner OR lease_until <= ?3",
                params![source, owner, now, lease_until],
            )?;
            Ok::<_, BoxError>(changed > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn finish_source_run(
        &self,
        source: &str,
        owner: &str,
        finished_at: i64,
        report: &str,
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let (source, owner, report) = (source.to_string(), owner.to_string(), report.to_string());
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| error.to_string())?;
            let changed = conn.execute(
                "UPDATE source_runs SET finished_at = ?3, lease_until = 0, report = ?4
                 WHERE source = ?1 AND owner = ?2",
                params![source, owner, finished_at, report],
            )?;
            Ok::<_, BoxError>(changed > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn source_run(&self, source: &str) -> StorageResult<Option<SourceRun>> {
        let conn = Arc::clone(&self.conn);
        let source = source.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|error| error.to_string())?;
            let run = conn
                .query_row(
                    "SELECT started_at, finished_at, report FROM source_runs WHERE source = ?1",
                    [source],
                    |row| {
                        Ok(SourceRun {
                            started_at: row.get(0)?,
                            finished_at: row.get(1)?,
                            report: row.get(2)?,
                        })
                    },
                )
                .optional()?;
            Ok::<_, BoxError>(run)
        })
        .await?
        .map_err(Into::into)
    }

    async fn apply_source_update(&self, command: SourceUpdateCommand<'_>) -> StorageResult<()> {
        let SourceUpdateCommand {
            id,
            expected_revision,
            next_revision,
            live,
            draft,
            outbox,
        } = command;
        let id = id.to_string();
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|error| error.to_string())?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (current, next): (i64, i64) = transaction.query_row(
                "SELECT revision, (SELECT MAX(revision) + 1 FROM record_revisions WHERE record_id = ?1)
                 FROM records WHERE id = ?1 AND deleted_at IS NULL",
                params![&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if (current, next) != (expected_revision, next_revision) {
                return Err(Box::new(RevisionConflict {
                    expected: expected_revision,
                    actual: current,
                }) as BoxError);
            }
            let write = |version: &SourceVersion, revision: i64, source: &str| {
                let data = serde_json::to_string(&version.data)?;
                transaction.execute(
                    "INSERT INTO record_revisions (record_id, revision, data, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![&id, revision, &data, &now],
                )?;
                write_revision_references(&transaction, &id, revision, &version.references)?;
                write_slug_claims(&transaction, &id, "record", None, source, &version.claims)?;
                transaction.execute(
                    "UPDATE records SET data = ?2, updated_at = ?3, revision = ?4 WHERE id = ?1",
                    params![&id, &data, &now, revision],
                )?;
                Ok::<_, BoxError>(())
            };
            let mut revision = next_revision;
            if let Some(live) = &live {
                write(live, revision, "published")?;
                transaction.execute(
                    "UPDATE records SET published_revision = ?2, last_published_at = ?3,
                       first_published_at = COALESCE(first_published_at, ?3) WHERE id = ?1",
                    params![&id, revision, &now],
                )?;
                if draft.is_none() {
                    write_slug_claims(&transaction, &id, "record", None, "draft", &live.claims)?;
                }
                revision += 1;
            }
            if let Some(draft) = &draft {
                write(draft, revision, "draft")?;
            }
            for delivery in &outbox {
                insert_webhook_delivery(&transaction, delivery)?;
            }
            transaction.commit()?;
            Ok::<_, BoxError>(())
        })
        .await?
        .map_err(Into::into)
    }
}
