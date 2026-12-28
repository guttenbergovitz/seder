//! `ContentRepository` implementation for `PostgresRepository`.

use super::{
    check_inbound_references, check_relation_targets, complete_idempotency_in,
    copy_translation_claims, hierarchy, insert_audit_event, insert_webhook_delivery, parent_graph,
    pg_json, revision_from_pg_row, schedule, translation_from_pg_row, trashed_from_row,
    write_revision_references, write_slug_claims, AuditEvent, ClaimScope, ClaimSource,
    DuePublication, HashMap, IdempotencyComplete, IsolationLevel, PostgresRepository, Publication,
    PublishedManifestRow, PublishedManifestSnapshot, PublishedSelect, Record, RecordRevision,
    RecordTranslation, ReferenceInspector, RelationReference, ReviewState, ReviewStatus,
    RevisionConflict, RevisionRow, Schedule, ScheduleChange, SingletonExists, SlugClaim,
    TrashedRecord, Value, WebhookDelivery, TRASH_SELECT,
};
use crate::{
    CreateRecordCommand, PublishRecordCommand, StorageError, StorageResult, UpdateRecordCommand,
};
use async_trait::async_trait;
use std::fmt::Write as _;

/// [`crate::ContentRepository::list_after`] over drafts.
const LIST_AFTER_SQL: &str = "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
     FROM records
     WHERE type = $1 AND deleted_at IS NULL AND id COLLATE \"C\" > $2 ORDER BY id COLLATE \"C\" LIMIT $3";

/// [`crate::ContentRepository::list_after`] over published snapshots.
const LIST_PUBLISHED_AFTER_SQL: &str = "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
     FROM records r JOIN record_revisions v
       ON v.record_id = r.id AND v.revision = r.published_revision
     WHERE r.type = $1 AND r.deleted_at IS NULL AND r.id COLLATE \"C\" > $2 ORDER BY r.id COLLATE \"C\" LIMIT $3";

/// [`crate::ContentRepository::former_slugs`] without its condition.
const FORMER_SLUGS_SQL: &str =
    "SELECT f.record_type, f.scope, f.locale, f.field, f.value, f.record_id, c.value
     FROM former_slugs f
     JOIN records r ON r.id = f.record_id AND r.deleted_at IS NULL
     LEFT JOIN slug_claims c
       ON c.record_id = f.record_id AND c.source = 'published' AND c.scope = f.scope
      AND c.locale = f.locale AND c.field = f.field";

/// Maps the column order shared by the `list_after` queries.
fn keyset_record(row: &tokio_postgres::Row) -> StorageResult<Record> {
    let data: String = row.get(2);
    Ok(Record {
        id: row.get(0),
        record_type: row.get(1),
        data: serde_json::from_str(&data)?,
        created_at: row.get(3),
        updated_at: row.get(4),
        locale: row.get(5),
        base_id: row.get(6),
        revision: row.get(7),
        created_by: row.get(8),
    })
}

/// One `PostgreSQL` query argument.
type Arg = Box<dyn tokio_postgres::types::ToSql + Sync + Send>;

/// Adds an argument and returns its placeholder.
fn bind(
    args: &mut Vec<Arg>,
    value: impl tokio_postgres::types::ToSql + Sync + Send + 'static,
) -> String {
    args.push(Box::new(value));
    format!("${}", args.len())
}

/// The `FROM` and `WHERE` of the published records that match `select`, with their arguments.
/// The page and its count share them.
fn published_filter(
    record_type: &str,
    select: &PublishedSelect,
) -> StorageResult<(String, Vec<Arg>)> {
    let mut args: Vec<Arg> = Vec::new();
    let type_arg = bind(&mut args, record_type.to_string());
    let mut sql = format!(
        "FROM records r JOIN record_revisions v
           ON v.record_id = r.id AND v.revision = r.published_revision
         WHERE r.type = {type_arg} AND r.deleted_at IS NULL"
    );
    for (field, value) in &select.equals {
        let key = bind(&mut args, field.clone());
        let expected = bind(&mut args, pg_json(value)?);
        let _ = write!(
            sql,
            " AND (v.data::jsonb -> {key}::text) = {expected}::text::jsonb"
        );
    }
    for (field, value) in &select.contains {
        let key = bind(&mut args, field.clone());
        let expected = bind(&mut args, serde_json::json!([value]).to_string());
        let _ = write!(
            sql,
            " AND (v.data::jsonb -> {key}::text) @> {expected}::text::jsonb"
        );
    }
    for (field, comparison, value) in &select.ranges {
        let key = bind(&mut args, field.clone());
        let stored = format!("(v.data::jsonb ->> {key}::text)");
        let operator = comparison.sql();
        if let Some(bound) = value.as_str() {
            let bound = bind(&mut args, bound.to_string());
            // Stored UTC times end in `Z`; without it the order of the text is the order in
            // time.
            let _ = write!(
                sql,
                " AND rtrim({stored}, 'Z') COLLATE \"C\" {operator} {bound}::text"
            );
        } else {
            let bound = bind(&mut args, value.to_string());
            let _ = write!(
                sql,
                " AND CASE WHEN jsonb_typeof(v.data::jsonb -> {key}::text) = 'number' \
                 THEN {stored}::numeric END {operator} {bound}::text::numeric"
            );
        }
    }
    if let Some(locale) = &select.locale {
        let locale = bind(&mut args, locale.clone());
        let _ = write!(sql, " AND r.locale = {locale}");
    }
    if let Some(base_id) = &select.base_id {
        let base_id = bind(&mut args, base_id.clone());
        let _ = write!(sql, " AND r.base_id = {base_id}");
    }
    if let Some((target_type, target_id)) = &select.references_to {
        let target_type = bind(&mut args, target_type.clone());
        let target_id = bind(&mut args, target_id.clone());
        let _ = write!(
            sql,
            " AND EXISTS (SELECT 1 FROM record_revision_references ref
               WHERE ref.record_id = r.id AND ref.revision = r.published_revision
                 AND ref.target_type = {target_type} AND ref.target_id = {target_id})"
        );
    }
    Ok((sql, args))
}

#[expect(
    clippy::too_many_lines,
    reason = "transactional PostgreSQL record mutations keep checks and writes together"
)]
#[async_trait]
impl crate::ContentRepository for PostgresRepository {
    async fn replace_slug_claims(
        &self,
        record_id: &str,
        scope: ClaimScope,
        locale: Option<&str>,
        source: ClaimSource,
        claims: Vec<SlugClaim>,
    ) -> StorageResult<()> {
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
    ) -> StorageResult<Vec<String>> {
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

    async fn create_record(&self, command: CreateRecordCommand<'_>) -> StorageResult<Record> {
        let CreateRecordCommand {
            record,
            references,
            singleton,
            claims,
            fixed_id,
            audit,
            idempotency,
        } = command;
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
            // Narrow per-type transaction-scoped advisory lock avoids serialising writers
            // on unrelated collections (`seder-l58.14`).
            transaction
                .execute(
                    "SELECT pg_advisory_xact_lock(hashtext('seder:singleton:' || $1)::bigint)",
                    &[&record.record_type],
                )
                .await?;
            let exists: bool = transaction
                .query_one(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE type = $1 AND deleted_at IS NULL)",
                    &[&record.record_type],
                )
                .await?
                .get(0);
            if exists {
                return Err(StorageError::from(SingletonExists(
                    record.record_type.clone(),
                )));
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

    async fn read(&self, id: &str) -> StorageResult<Option<Record>> {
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
                revision: row.get(7),
                created_by: row.get(8),
            }))
        } else {
            Ok(None)
        }
    }

    async fn read_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
                 FROM records
                 WHERE deleted_at IS NULL AND id = ANY($1)",
                &[&ids],
            )
            .await?;
        let mut found = HashMap::with_capacity(rows.len());
        for row in rows {
            let data_json: String = row.get(2);
            let record = Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_json)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: row.get(7),
                created_by: row.get(8),
            };
            found.insert(record.id.clone(), record);
        }
        Ok(found)
    }

    async fn update_record(&self, command: UpdateRecordCommand<'_>) -> StorageResult<Record> {
        let UpdateRecordCommand {
            id,
            record,
            references,
            parent,
            expected_revision,
            claims,
            audit,
        } = command;
        let now = Self::now()?;
        let data_json = serde_json::to_string(&record.data)?;

        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if let Some(parent) = parent {
            // Narrow per-vocabulary transaction-scoped advisory lock avoids serialising
            // writers on unrelated collections (`seder-l58.14`).
            transaction
                .execute(
                    "SELECT pg_advisory_xact_lock(hashtext('seder:hierarchy:' || $1)::bigint)",
                    &[&parent.vocabulary],
                )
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
        let current_revision: i64 = row.get(1);
        if let Some(expected) = expected_revision {
            if current_revision != expected {
                return Err(StorageError::from(RevisionConflict {
                    expected,
                    actual: current_revision,
                }));
            }
        }
        let next_revision: i64 = transaction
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
            insert_audit_event(&transaction, event, Some(id), Some(next_revision)).await?;
        }
        transaction.commit().await?;

        Ok(Record {
            id: id.to_string(),
            record_type,
            data: record.data.clone(),
            created_at: String::new(),
            updated_at: now,
            revision: next_revision,
            locale: None,
            base_id: None,
            created_by: None,
        })
    }

    async fn check_vocabulary_hierarchy(&self, vocabulary: &str, field: &str) -> StorageResult<()> {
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
    ) -> StorageResult<bool> {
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
    ) -> StorageResult<bool> {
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
    ) -> StorageResult<bool> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if singleton {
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
            // Narrow per-type transaction-scoped advisory lock avoids serialising writers
            // on unrelated collections (`seder-l58.14`).
            transaction
                .execute(
                    "SELECT pg_advisory_xact_lock(hashtext('seder:singleton:' || $1)::bigint)",
                    &[&record_type],
                )
                .await?;
            let exists: bool = transaction
                .query_one(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE type = $1 AND deleted_at IS NULL)",
                    &[&record_type],
                )
                .await?
                .get(0);
            if exists {
                return Err(StorageError::from(SingletonExists(record_type)));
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

    async fn read_trashed(&self, id: &str) -> StorageResult<Option<TrashedRecord>> {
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
    ) -> StorageResult<Vec<TrashedRecord>> {
        let conn = self.pool.get().await?;
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset_i64 = i64::try_from(offset).unwrap_or(i64::MAX);
        let rows = conn
                .query(
                    &format!(
                        "{TRASH_SELECT} WHERE deleted_at IS NOT NULL AND ($1::TEXT IS NULL OR type = $1)
                         ORDER BY CASE WHEN deleted_at ~ '^[0-9]+$' THEN deleted_at::BIGINT ELSE 0 END DESC,
                                  id COLLATE \"C\" ASC
                         LIMIT $2 OFFSET $3"
                    ),
                    &[&record_type, &limit_i64, &offset_i64],
                )
                .await?;
        Ok(rows
            .iter()
            .map(trashed_from_row)
            .collect::<Result<Vec<_>, _>>()?)
    }

    async fn review_state(&self, id: &str) -> StorageResult<Option<ReviewState>> {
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
                revision: row.get(1),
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
    ) -> StorageResult<bool> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let revision = review.revision;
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
    ) -> StorageResult<bool> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let revision = review.revision;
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
                let expected_revision = expected.revision;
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
    ) -> StorageResult<()> {
        let mut conn = self.pool.get().await?;
        let transaction = conn
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let revision = review.revision;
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

    async fn purge_trashed(&self, id: &str) -> StorageResult<bool> {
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

    async fn publish_record(&self, command: PublishRecordCommand<'_>) -> StorageResult<bool> {
        let PublishRecordCommand {
            id,
            expected_revision: expected,
            references,
            claims,
            outbox,
            require_approval,
            audit,
            idempotency,
        } = command;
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
            let current_rev: i64 = row.get(0);
            let pub_rev: Option<i64> = row.get(1);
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
    ) -> StorageResult<bool> {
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
            .and_then(|row| row.get::<_, Option<i64>>(0));
        let Some(revision) = revision else {
            return Ok(false);
        };
        if expected.is_some_and(|expected| expected != revision) {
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

    async fn publication(&self, ids: &[String]) -> StorageResult<HashMap<String, Publication>> {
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
                let revision: i64 = row.get(1);
                let published: Option<i64> = row.get(2);
                (
                    row.get(0),
                    Publication::new(
                        revision,
                        published,
                        row.get(3),
                        row.get(4),
                        Schedule {
                            version: row.get(5),
                            publish_at: row.get(6),
                            unpublish_at: row.get(7),
                            revision: row.get(8),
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
    ) -> StorageResult<bool> {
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
    ) -> StorageResult<bool> {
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

    async fn due_publications(&self, now: i64, limit: i64) -> StorageResult<Vec<DuePublication>> {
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
                    revision: row.get(5),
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
    ) -> StorageResult<bool> {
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
                        &[&due.id, &due.revision],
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
            let event = AuditEvent {
                id: Self::generate_id()?,
                timestamp: now.to_string(),
                actor_id: None,
                actor_username: "scheduler".to_string(),
                action: if due.expires {
                    "scheduled.unpublish".to_string()
                } else {
                    "scheduled.publish".to_string()
                },
                resource_type: due.record_type.clone(),
                resource_id: due.id.clone(),
                details: serde_json::json!({
                    "revision": due.revision,
                    "scheduled": true,
                }),
            };
            insert_audit_event(&transaction, &event, None, None).await?;
        }
        transaction.commit().await?;
        Ok(changed > 0)
    }

    async fn fail_due_publication(&self, due: &DuePublication, error: &str) -> StorageResult<()> {
        let conn = self.pool.get().await?;
        conn.execute(
            &schedule::FAIL.replace('?', "$"),
            &[&due.id, &due.version, &error],
        )
        .await?;
        Ok(())
    }

    async fn read_published(&self, id: &str) -> StorageResult<Option<Record>> {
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
                revision: row.get(7),
                created_by: row.get(8),
            })
        })
        .transpose()
    }

    async fn read_published_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
                 FROM records r JOIN record_revisions v
                   ON v.record_id = r.id AND v.revision = r.published_revision
                 WHERE r.deleted_at IS NULL AND r.id = ANY($1)",
                &[&ids],
            )
            .await?;
        let mut found = HashMap::with_capacity(rows.len());
        for row in rows {
            let data: String = row.get(2);
            let record = Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: row.get(7),
                created_by: row.get(8),
            };
            found.insert(record.id.clone(), record);
        }
        Ok(found)
    }

    async fn find_record_ids_by_slug_claim(
        &self,
        record_type: &str,
        field: &str,
        value: &str,
        source: crate::ClaimSource,
    ) -> StorageResult<Vec<String>> {
        let source = source.as_str();
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                "SELECT DISTINCT c.record_id
                 FROM slug_claims c
                 JOIN records r ON r.id = c.record_id
                 WHERE c.record_type = $1
                   AND c.field = $2
                   AND c.value = $3
                   AND c.source = $4
                   AND r.deleted_at IS NULL
                 ORDER BY c.record_id",
                &[&record_type, &field, &value, &source],
            )
            .await?;
        Ok(rows.into_iter().map(|row| row.get(0)).collect())
    }

    async fn former_slugs(
        &self,
        query: crate::FormerSlugQuery<'_>,
    ) -> StorageResult<Vec<crate::FormerSlug>> {
        let (condition, args): (&str, Vec<&(dyn tokio_postgres::types::ToSql + Sync)>) =
            match &query {
                crate::FormerSlugQuery::Value {
                    record_type,
                    field,
                    value,
                } => (
                    "f.record_type = $1 AND f.field = $2 AND f.value = $3",
                    vec![record_type, field, value],
                ),
                crate::FormerSlugQuery::Type(record_type) => {
                    ("f.record_type = $1", vec![record_type])
                }
                crate::FormerSlugQuery::Record(id) => ("f.record_id = $1", vec![id]),
            };
        let conn = self.pool.get().await?;
        let rows = conn
            .query(
                &format!(
                    "{FORMER_SLUGS_SQL} WHERE {condition}
                     ORDER BY f.record_type COLLATE \"C\", f.locale COLLATE \"C\",
                       f.field COLLATE \"C\", f.value COLLATE \"C\", f.scope COLLATE \"C\""
                ),
                &args,
            )
            .await?;
        rows.iter()
            .map(|row| {
                let scope: String = row.get(1);
                Ok(crate::FormerSlug {
                    record_type: row.get(0),
                    scope: ClaimScope::parse(&scope)
                        .ok_or_else(|| format!("unknown slug scope '{scope}'"))?,
                    locale: row.get(2),
                    field: row.get(3),
                    value: row.get(4),
                    record_id: row.get(5),
                    current: row.get(6),
                })
            })
            .collect()
    }

    async fn forget_former_slug(
        &self,
        former: &crate::FormerSlug,
        audit: &AuditEvent,
    ) -> StorageResult<bool> {
        let mut conn = self.pool.get().await?;
        let transaction = conn.transaction().await?;
        let removed = transaction
            .execute(
                "DELETE FROM former_slugs
                 WHERE record_type = $1 AND scope = $2 AND locale = $3 AND field = $4
                   AND value = $5 AND record_id = $6",
                &[
                    &former.record_type,
                    &former.scope.as_str(),
                    &former.locale,
                    &former.field,
                    &former.value,
                    &former.record_id,
                ],
            )
            .await?;
        if removed > 0 {
            insert_audit_event(&transaction, audit, Some(&former.record_id), None).await?;
        }
        transaction.commit().await?;
        Ok(removed > 0)
    }

    async fn collection_dashboard_stats(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
    ) -> StorageResult<HashMap<String, crate::CollectionDashboardStats>> {
        if record_types.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = self.pool.get().await?;
        let rows = if let Some(owner) = created_by {
            conn.query(
                "SELECT type,
                        COUNT(*)::bigint,
                        COALESCE(SUM(CASE WHEN published_revision IS NOT NULL AND published_revision = revision THEN 1 ELSE 0 END), 0)::bigint,
                        COALESCE(SUM(CASE WHEN published_revision IS NULL OR published_revision != revision THEN 1 ELSE 0 END), 0)::bigint,
                        COALESCE(SUM(CASE WHEN publish_at IS NOT NULL OR unpublish_at IS NOT NULL THEN 1 ELSE 0 END), 0)::bigint
                 FROM records
                 WHERE deleted_at IS NULL AND type = ANY($1) AND created_by = $2
                 GROUP BY type",
                &[&record_types, &owner],
            )
            .await?
        } else {
            conn.query(
                "SELECT type,
                        COUNT(*)::bigint,
                        COALESCE(SUM(CASE WHEN published_revision IS NOT NULL AND published_revision = revision THEN 1 ELSE 0 END), 0)::bigint,
                        COALESCE(SUM(CASE WHEN published_revision IS NULL OR published_revision != revision THEN 1 ELSE 0 END), 0)::bigint,
                        COALESCE(SUM(CASE WHEN publish_at IS NOT NULL OR unpublish_at IS NOT NULL THEN 1 ELSE 0 END), 0)::bigint
                 FROM records
                 WHERE deleted_at IS NULL AND type = ANY($1)
                 GROUP BY type",
                &[&record_types],
            )
            .await?
        };
        let mut stats = HashMap::with_capacity(rows.len());
        for row in rows {
            let rt: String = row.get(0);
            let total: i64 = row.get(1);
            let published: i64 = row.get(2);
            let pending: i64 = row.get(3);
            let scheduled: i64 = row.get(4);
            stats.insert(
                rt,
                crate::CollectionDashboardStats {
                    total: usize::try_from(total).unwrap_or(0),
                    published: usize::try_from(published).unwrap_or(0),
                    pending: usize::try_from(pending).unwrap_or(0),
                    scheduled: usize::try_from(scheduled).unwrap_or(0),
                },
            );
        }
        Ok(stats)
    }

    async fn recent_dashboard_records(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
        pending_only: bool,
        limit: usize,
    ) -> StorageResult<Vec<Record>> {
        if record_types.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.pool.get().await?;
        let mut sql = String::from(
            "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
             FROM records
             WHERE deleted_at IS NULL AND type = ANY($1)",
        );
        let rows = if let Some(owner) = created_by {
            sql.push_str(" AND created_by = $2");
            if pending_only {
                sql.push_str(" AND (published_revision IS NULL OR published_revision != revision)");
            }
            sql.push_str(" ORDER BY updated_at DESC, id ASC LIMIT $3");
            conn.query(&sql, &[&record_types, &owner, &limit_i64])
                .await?
        } else {
            if pending_only {
                sql.push_str(" AND (published_revision IS NULL OR published_revision != revision)");
            }
            sql.push_str(" ORDER BY updated_at DESC, id ASC LIMIT $2");
            conn.query(&sql, &[&record_types, &limit_i64]).await?
        };
        rows.into_iter()
            .map(|row| {
                let data_json: String = row.get(2);
                Ok(Record {
                    id: row.get(0),
                    record_type: row.get(1),
                    data: serde_json::from_str(&data_json)?,
                    created_at: row.get(3),
                    updated_at: row.get(4),
                    locale: row.get(5),
                    base_id: row.get(6),
                    revision: row.get(7),
                    created_by: row.get(8),
                })
            })
            .collect()
    }

    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<Record>> {
        let conn = self.pool.get().await?;
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset_i64 = i64::try_from(offset).unwrap_or(i64::MAX);
        let rows = conn
            .query(
                "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
             FROM records r JOIN record_revisions v
               ON v.record_id = r.id AND v.revision = r.published_revision
             WHERE r.type = $1 AND r.deleted_at IS NULL ORDER BY r.id COLLATE \"C\" LIMIT $2 OFFSET $3",
                &[&record_type, &limit_i64, &offset_i64],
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
                    revision: row.get(7),
                    created_by: row.get(8),
                })
            })
            .collect()
    }

    async fn count_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> StorageResult<usize> {
        let (filter, args) = published_filter(record_type, select)?;
        let conn = self.pool.get().await?;
        let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = args
            .iter()
            .map(|arg| &**arg as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();
        let row = conn
            .query_one(&format!("SELECT COUNT(*) {filter}"), &refs)
            .await?;
        Ok(usize::try_from(row.get::<_, i64>(0))?)
    }

    async fn list_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> StorageResult<Vec<Record>> {
        let (filter, mut args) = published_filter(record_type, select)?;
        let mut sql = format!(
            "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
             {filter}"
        );
        match &select.sort {
            None => sql.push_str(" ORDER BY r.id COLLATE \"C\" ASC"),
            Some(sort) => {
                let key = bind(&mut args, sort.field.clone());
                let text = format!("(v.data::jsonb ->> {key}::text)");
                // Numbers compare as numbers; non-numeric values (such as legacy or malformed
                // text in a numeric field) yield NULL instead of raising a 22P02 cast error.
                // Text compares in byte order, not the database's locale collation, to match
                // the in-memory order.
                let value = if sort.numeric {
                    format!(
                        "CASE WHEN jsonb_typeof(v.data::jsonb -> {key}::text) = 'number' THEN ({text})::numeric END"
                    )
                } else {
                    format!("({text}) COLLATE \"C\"")
                };
                let direction = if sort.ascending { "ASC" } else { "DESC" };
                let _ = write!(
                    sql,
                    " ORDER BY ({value} IS NOT NULL) {direction}, {value} {direction}, r.id COLLATE \"C\" ASC"
                );
            }
        }
        let limit = bind(&mut args, i64::try_from(select.limit).unwrap_or(i64::MAX));
        let offset = bind(&mut args, i64::try_from(select.offset).unwrap_or(i64::MAX));
        let _ = write!(sql, " LIMIT {limit} OFFSET {offset}");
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
                    revision: row.get(7),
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
    ) -> StorageResult<Vec<Record>> {
        let conn = self.pool.get().await?;
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset_i64 = i64::try_from(offset).unwrap_or(i64::MAX);
        let rows = conn.query(
            "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by FROM records WHERE type = $1 AND deleted_at IS NULL ORDER BY id COLLATE \"C\" LIMIT $2 OFFSET $3",
            &[&record_type, &limit_i64, &offset_i64],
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
                revision: row.get(7),
                created_by: row.get(8),
            });
        }

        Ok(records)
    }

    async fn list_after(
        &self,
        record_type: &str,
        published: bool,
        after: &str,
        limit: usize,
    ) -> StorageResult<Vec<Record>> {
        let conn = self.pool.get().await?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let sql = if published {
            LIST_PUBLISHED_AFTER_SQL
        } else {
            LIST_AFTER_SQL
        };
        let rows = conn.query(sql, &[&record_type, &after, &limit]).await?;
        rows.iter().map(keyset_record).collect()
    }

    async fn replace_revision_references(
        &self,
        record_id: &str,
        revision: i64,
        references: &[RelationReference],
    ) -> StorageResult<()> {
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
    ) -> StorageResult<Vec<RevisionRow>> {
        let (after_id, after_revision) = match after {
            Some((id, revision)) => (id.to_string(), revision),
            None => (String::new(), -1_i64),
        };
        let conn = self.pool.get().await?;
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = conn
            .query(
                "SELECT v.record_id, r.type, v.revision, v.data FROM record_revisions v
                 JOIN records r ON r.id = v.record_id
                 WHERE (v.record_id, v.revision) > ($1, $2)
                 ORDER BY v.record_id, v.revision LIMIT $3",
                &[&after_id, &after_revision, &limit_i64],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let data: String = row.get(3);
                Ok(RevisionRow {
                    record_id: row.get(0),
                    record_type: row.get(1),
                    revision: row.get(2),
                    data: serde_json::from_str(&data)?,
                })
            })
            .collect()
    }

    async fn list_translations(&self, record_id: &str) -> StorageResult<Vec<RecordTranslation>> {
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

    async fn list_translations_batch(
        &self,
        record_ids: &[String],
    ) -> StorageResult<HashMap<String, Vec<RecordTranslation>>> {
        if record_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                 FROM record_translations
                 WHERE record_id = ANY($1)
                 ORDER BY record_id, locale",
                &[&record_ids],
            )
            .await?;
        let mut grouped: HashMap<String, Vec<RecordTranslation>> =
            HashMap::with_capacity(record_ids.len());
        for row in rows {
            let translation = translation_from_pg_row(row)?;
            grouped
                .entry(translation.record_id.clone())
                .or_default()
                .push(translation);
        }
        Ok(grouped)
    }

    async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> StorageResult<Option<RecordTranslation>> {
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
    ) -> StorageResult<RecordTranslation> {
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
    ) -> StorageResult<bool> {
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
    ) -> StorageResult<bool> {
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

    async fn delete_translation(&self, record_id: &str, locale: &str) -> StorageResult<bool> {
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

    async fn list_revisions(&self, record_id: &str) -> StorageResult<Vec<RecordRevision>> {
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
    ) -> StorageResult<Option<RecordRevision>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT record_id, revision, data, created_at
                 FROM record_revisions
                 WHERE record_id = $1 AND revision = $2",
                &[&record_id, &revision],
            )
            .await?;
        row.map(revision_from_pg_row).transpose()
    }

    async fn published_manifest_snapshot(
        &self,
        record_types: &[String],
    ) -> StorageResult<PublishedManifestSnapshot> {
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
            let draft_revision: i64 = row.get(7);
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
            let published_revision: Option<i64> = row.get(9);
            let publication = Publication::new(
                draft.revision,
                published_revision,
                row.get(10),
                row.get(11),
                Schedule {
                    version: row.get(12),
                    publish_at: row.get(13),
                    unpublish_at: row.get(14),
                    revision: row.get(15),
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
