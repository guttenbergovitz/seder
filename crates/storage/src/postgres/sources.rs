//! `SourceRepository` implementation for `PostgresRepository` (ADR 0102).

use super::{
    insert_webhook_delivery, write_revision_references, write_slug_claims, IsolationLevel,
    PostgresRepository, RevisionConflict, Transaction,
};
use crate::{
    SourceItem, SourceRun, SourceUpdateCommand, SourceVersion, StorageError, StorageResult,
};
use async_trait::async_trait;

pub(super) const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS source_items (
        source TEXT NOT NULL,
        external_id TEXT NOT NULL,
        record_id TEXT NOT NULL,
        missing_since BIGINT,
        withdrawn_revision BIGINT,
        acknowledged BOOLEAN NOT NULL DEFAULT FALSE,
        PRIMARY KEY (source, external_id)
    );
    CREATE INDEX IF NOT EXISTS source_items_missing ON source_items (source, missing_since)
        WHERE missing_since IS NOT NULL;
    CREATE TABLE IF NOT EXISTS source_runs (
        source TEXT PRIMARY KEY,
        owner TEXT NOT NULL,
        lease_until BIGINT NOT NULL,
        started_at BIGINT NOT NULL,
        finished_at BIGINT,
        report TEXT
    );";

fn item_from_row(row: &tokio_postgres::Row) -> SourceItem {
    SourceItem {
        external_id: row.get(0),
        record_id: row.get(1),
        missing_since: row.get(2),
        withdrawn_revision: row.get(3),
        acknowledged: row.get(4),
    }
}

async fn write_version(
    transaction: &Transaction<'_>,
    id: &str,
    revision: i64,
    source: &str,
    now: &str,
    version: &SourceVersion,
) -> StorageResult<()> {
    let data = serde_json::to_string(&version.data)?;
    transaction
        .execute(
            "INSERT INTO record_revisions (record_id, revision, data, created_at)
             VALUES ($1, $2, $3, $4)",
            &[&id, &revision, &data, &now],
        )
        .await?;
    write_revision_references(transaction, id, revision, &version.references).await?;
    write_slug_claims(transaction, id, "record", None, source, &version.claims).await?;
    transaction
        .execute(
            "UPDATE records SET data = $2, updated_at = $3, revision = $4 WHERE id = $1",
            &[&id, &data, &now, &revision],
        )
        .await?;
    Ok(())
}

#[async_trait]
impl crate::SourceRepository for PostgresRepository {
    async fn source_items(&self, source: &str) -> StorageResult<Vec<SourceItem>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT external_id, record_id, missing_since, withdrawn_revision, acknowledged
                 FROM source_items WHERE source = $1 ORDER BY external_id",
                &[&source],
            )
            .await?;
        Ok(rows.iter().map(item_from_row).collect())
    }

    async fn missing_source_items(&self, source: &str) -> StorageResult<Vec<SourceItem>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT external_id, record_id, missing_since, withdrawn_revision, acknowledged
                 FROM source_items
                 WHERE source = $1 AND missing_since IS NOT NULL
                 ORDER BY missing_since DESC, external_id",
                &[&source],
            )
            .await?;
        Ok(rows.iter().map(item_from_row).collect())
    }

    async fn acknowledge_source_item(&self, source: &str, record_id: &str) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE source_items SET acknowledged = TRUE
                 WHERE source = $1 AND record_id = $2 AND missing_since IS NOT NULL AND NOT acknowledged",
                &[&source, &record_id],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn save_source_item(&self, source: &str, item: &SourceItem) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO source_items (source, external_id, record_id, missing_since, withdrawn_revision, acknowledged)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (source, external_id) DO UPDATE SET record_id = EXCLUDED.record_id,
                   missing_since = EXCLUDED.missing_since,
                   withdrawn_revision = EXCLUDED.withdrawn_revision,
                   acknowledged = EXCLUDED.acknowledged",
                &[
                    &source,
                    &item.external_id,
                    &item.record_id,
                    &item.missing_since,
                    &item.withdrawn_revision,
                    &item.acknowledged,
                ],
            )
            .await?;
        Ok(())
    }

    async fn claim_source_run(
        &self,
        source: &str,
        owner: &str,
        now: i64,
        lease_until: i64,
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "INSERT INTO source_runs AS run (source, owner, lease_until, started_at)
                 VALUES ($1, $2, $4, $3)
                 ON CONFLICT (source) DO UPDATE SET
                   started_at = CASE WHEN run.owner = EXCLUDED.owner THEN run.started_at
                                     ELSE EXCLUDED.started_at END,
                   finished_at = NULL, owner = EXCLUDED.owner, lease_until = EXCLUDED.lease_until
                 WHERE run.owner = EXCLUDED.owner OR run.lease_until <= $3",
                &[&source, &owner, &now, &lease_until],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn finish_source_run(
        &self,
        source: &str,
        owner: &str,
        finished_at: i64,
        report: &str,
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE source_runs SET finished_at = $3, lease_until = 0, report = $4
                 WHERE source = $1 AND owner = $2",
                &[&source, &owner, &finished_at, &report],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn source_run(&self, source: &str) -> StorageResult<Option<SourceRun>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT started_at, finished_at, report FROM source_runs WHERE source = $1",
                &[&source],
            )
            .await?;
        Ok(row.map(|row| SourceRun {
            started_at: row.get(0),
            finished_at: row.get(1),
            report: row.get(2),
        }))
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
        let now = Self::now()?;
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let current: i64 = transaction
            .query_opt(
                "SELECT revision FROM records WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
                &[&id],
            )
            .await?
            .ok_or("Document not found")?
            .get(0);
        // The row lock above keeps other writers from adding a revision after this read.
        let next: i64 = transaction
            .query_one(
                "SELECT MAX(revision) + 1 FROM record_revisions WHERE record_id = $1",
                &[&id],
            )
            .await?
            .get(0);
        if (current, next) != (expected_revision, next_revision) {
            return Err(StorageError::from(RevisionConflict {
                expected: expected_revision,
                actual: current,
            }));
        }
        let mut revision = next_revision;
        if let Some(live) = &live {
            write_version(&transaction, id, revision, "published", &now, live).await?;
            transaction
                .execute(
                    "UPDATE records SET published_revision = $2, last_published_at = $3,
                       first_published_at = COALESCE(first_published_at, $3) WHERE id = $1",
                    &[&id, &revision, &now],
                )
                .await?;
            if draft.is_none() {
                write_slug_claims(&transaction, id, "record", None, "draft", &live.claims).await?;
            }
            revision += 1;
        }
        if let Some(draft) = &draft {
            write_version(&transaction, id, revision, "draft", &now, draft).await?;
        }
        for delivery in &outbox {
            insert_webhook_delivery(&transaction, delivery).await?;
        }
        transaction.commit().await?;
        Ok(())
    }
}
