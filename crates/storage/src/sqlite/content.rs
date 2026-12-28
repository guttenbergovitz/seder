//! `ContentRepository` implementation for `SqliteRepository`.

use super::{
    check_inbound_references, check_relation_targets, complete_idempotency_in,
    copy_translation_claims, hierarchy, insert_audit_event, insert_webhook_delivery, params,
    parent_graph, record_from_row, revision_from_row, schedule, sqlite_path, sqlite_scalar,
    translation_from_row, trashed_from_row, write_revision_references, write_slug_claims, Arc,
    AuditEvent, ClaimScope, ClaimSource, DuePublication, Error, HashMap, IdempotencyComplete,
    OptionalExtension, Publication, PublishedManifestRow, PublishedManifestSnapshot,
    PublishedSelect, Record, RecordRevision, RecordTranslation, ReferenceInspector,
    RelationReference, ReviewState, ReviewStatus, RevisionConflict, RevisionRow, Schedule,
    ScheduleChange, SingletonExists, SlugClaim, SqliteRepository, TransactionBehavior,
    TrashedRecord, Value, WebhookDelivery, TRASH_SELECT,
};
use crate::{CreateRecordCommand, PublishRecordCommand, StorageResult, UpdateRecordCommand};
use async_trait::async_trait;
use std::fmt::Write as _;

/// [`crate::ContentRepository::list_after`] over drafts.
pub(super) const LIST_AFTER_SQL: &str =
    "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
     FROM records
     WHERE type = ?1 AND deleted_at IS NULL AND id > ?2 ORDER BY id LIMIT ?3";

/// [`crate::ContentRepository::list_after`] over published snapshots.
pub(super) const LIST_PUBLISHED_AFTER_SQL: &str = "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
     FROM records r JOIN record_revisions v
       ON v.record_id = r.id AND v.revision = r.published_revision
     WHERE r.type = ?1 AND r.deleted_at IS NULL AND r.id > ?2 ORDER BY r.id LIMIT ?3";

/// [`crate::ContentRepository::former_slugs`] without its condition.
const FORMER_SLUGS_SQL: &str =
    "SELECT f.record_type, f.scope, f.locale, f.field, f.value, f.record_id, c.value
     FROM former_slugs f
     JOIN records r ON r.id = f.record_id AND r.deleted_at IS NULL
     LEFT JOIN slug_claims c
       ON c.record_id = f.record_id AND c.source = 'published' AND c.scope = f.scope
      AND c.locale = f.locale AND c.field = f.field";

/// The `FROM` and `WHERE` of the published records that match `select`, with their arguments.
/// The page and its count share them.
fn published_filter(
    record_type: &str,
    select: &PublishedSelect,
) -> StorageResult<(String, Vec<rusqlite::types::Value>)> {
    use rusqlite::types::Value as Sql;
    let mut sql = String::from(
        "FROM records r JOIN record_revisions v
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
        sql.push_str(" AND EXISTS (SELECT 1 FROM json_each(v.data, ?) WHERE json_each.value = ?)");
        args.push(sqlite_path(field)?);
        args.push(sqlite_scalar(value)?);
    }
    for (field, comparison, value) in &select.ranges {
        // Stored UTC times end in `Z`; without it the order of the text is the order in time.
        let column = if value.is_string() {
            "rtrim(json_extract(v.data, ?), 'Z')"
        } else {
            "json_extract(v.data, ?)"
        };
        let _ = write!(sql, " AND {column} {} ?", comparison.sql());
        args.push(sqlite_path(field)?);
        args.push(sqlite_scalar(value)?);
    }
    if let Some(locale) = &select.locale {
        sql.push_str(" AND r.locale = ?");
        args.push(Sql::Text(locale.clone()));
    }
    if let Some(base_id) = &select.base_id {
        sql.push_str(" AND r.base_id = ?");
        args.push(Sql::Text(base_id.clone()));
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
    Ok((sql, args))
}

#[expect(
    clippy::too_many_lines,
    reason = "transactional SQLite record mutations keep checks and writes together"
)]
#[async_trait]
impl crate::ContentRepository for SqliteRepository {
    async fn replace_slug_claims(
        &self,
        record_id: &str,
        scope: ClaimScope,
        locale: Option<&str>,
        source: ClaimSource,
        claims: Vec<SlugClaim>,
    ) -> StorageResult<()> {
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
        .await?
        .map_err(Into::into)
    }

    async fn record_ids_mentioning(
        &self,
        record_type: &str,
        needle: &str,
    ) -> StorageResult<Vec<String>> {
        let record_type = record_type.to_string();
        let needle = needle.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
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
        ??;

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

    async fn read(&self, id: &str) -> StorageResult<Option<Record>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || -> StorageResult<_> {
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
        .await?
    }

    async fn read_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids = ids.to_vec();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut found = HashMap::with_capacity(ids.len());
            for chunk in ids.chunks(400) {
                let placeholders = (1..=chunk.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
                     FROM records
                     WHERE deleted_at IS NULL AND id IN ({placeholders})"
                );
                let mut stmt = conn.prepare(&sql)?;
                let params_iter = chunk
                    .iter()
                    .map(|id| rusqlite::types::Value::Text(id.clone()));
                let rows = stmt.query_map(rusqlite::params_from_iter(params_iter), record_from_row)?;
                for row in rows {
                    let record = row?;
                    found.insert(record.id.clone(), record);
                }
            }
            Ok(found)
        })
        .await?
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
        ??;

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

    async fn check_vocabulary_hierarchy(&self, vocabulary: &str, field: &str) -> StorageResult<()> {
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
        .map_err(Into::into)
    }

    async fn delete_with_reference_check(
        &self,
        id: &str,
        inspector: Option<ReferenceInspector>,
    ) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
    }

    async fn trash_checked_audited(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
    ) -> StorageResult<bool> {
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
        ?.map_err(Into::into)
    }

    async fn restore_checked(
        &self,
        id: &str,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
    ) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
    }

    async fn read_trashed(&self, id: &str) -> StorageResult<Option<TrashedRecord>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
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
        .await?
    }

    async fn list_trashed(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<TrashedRecord>> {
        let record_type = record_type.map(str::to_owned);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(&format!(
                "{TRASH_SELECT} WHERE deleted_at IS NOT NULL AND (?1 IS NULL OR type = ?1)
                 ORDER BY CASE WHEN deleted_at != '' AND deleted_at NOT GLOB '*[^0-9]*'
                               THEN CAST(deleted_at AS INTEGER) ELSE 0 END DESC, id ASC LIMIT ?2 OFFSET ?3"
            ))?;
            let rows =
                statement.query_map(params![record_type, limit, offset], trashed_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?
    }

    async fn review_state(&self, id: &str) -> StorageResult<Option<ReviewState>> {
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
        .await?
        .map_err(Into::into)
    }

    async fn decide_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
    }

    async fn request_review_state(
        &self,
        review: &ReviewState,
        expected: Option<&ReviewState>,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
    }

    async fn set_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<()> {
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
        .await?
        .map_err(Into::into)
    }

    async fn purge_trashed(&self, id: &str) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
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
        ?.map_err(Into::into)
    }

    async fn discard_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> StorageResult<bool> {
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
        ?.map_err(Into::into)
    }

    async fn publication(&self, ids: &[String]) -> StorageResult<HashMap<String, Publication>> {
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
        .await?
        .map_err(Into::into)
    }

    async fn unpublish_with_outbox_audited(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> StorageResult<bool> {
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
        ?.map_err(Into::into)
    }

    async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        references: Vec<RelationReference>,
    ) -> StorageResult<bool> {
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
        .map_err(Into::into)
    }

    async fn due_publications(&self, now: i64, limit: i64) -> StorageResult<Vec<DuePublication>> {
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
        .map_err(Into::into)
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
        let (id, record_type, version, expires) = (
            due.id.clone(),
            due.record_type.clone(),
            due.version,
            due.expires,
        );
        let scheduled_revision = due.revision;
        let audit_id = Self::generate_id()?;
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
                let event = AuditEvent {
                    id: audit_id,
                    timestamp: now.to_string(),
                    actor_id: None,
                    actor_username: "scheduler".to_string(),
                    action: if expires {
                        "scheduled.unpublish".to_string()
                    } else {
                        "scheduled.publish".to_string()
                    },
                    resource_type: record_type,
                    resource_id: id,
                    details: serde_json::json!({
                        "revision": scheduled_revision,
                        "scheduled": true,
                    }),
                };
                insert_audit_event(&transaction, &event, None, None)?;
            }
            transaction.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await?.map_err(Into::into)
    }

    async fn fail_due_publication(&self, due: &DuePublication, error: &str) -> StorageResult<()> {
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
        .map_err(Into::into)
    }

    async fn read_published(&self, id: &str) -> StorageResult<Option<Record>> {
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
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
        .await?
    }

    async fn read_published_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids = ids.to_vec();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut found = HashMap::with_capacity(ids.len());
            for chunk in ids.chunks(400) {
                let placeholders = (1..=chunk.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
                     FROM records r JOIN record_revisions v
                       ON v.record_id = r.id AND v.revision = r.published_revision
                     WHERE r.deleted_at IS NULL AND r.id IN ({placeholders})"
                );
                let mut stmt = conn.prepare(&sql)?;
                let params_iter = chunk
                    .iter()
                    .map(|id| rusqlite::types::Value::Text(id.clone()));
                let rows = stmt.query_map(rusqlite::params_from_iter(params_iter), record_from_row)?;
                for row in rows {
                    let record = row?;
                    found.insert(record.id.clone(), record);
                }
            }
            Ok(found)
        })
        .await?
    }

    async fn find_record_ids_by_slug_claim(
        &self,
        record_type: &str,
        field: &str,
        value: &str,
        source: crate::ClaimSource,
    ) -> StorageResult<Vec<String>> {
        let record_type = record_type.to_string();
        let field = field.to_string();
        let value = value.to_string();
        let source = source.as_str().to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            // Left to itself, SQLite picks the primary key and reads every slug of the type.
            let mut stmt = conn.prepare(
                "SELECT DISTINCT c.record_id
                 FROM slug_claims c INDEXED BY idx_slug_claims_lookup
                 JOIN records r ON r.id = c.record_id
                 WHERE c.record_type = ?1
                   AND c.field = ?2
                   AND c.value = ?3
                   AND c.source = ?4
                   AND r.deleted_at IS NULL
                 ORDER BY c.record_id",
            )?;
            let rows = stmt.query_map(params![record_type, field, value, source], |row| {
                row.get::<_, String>(0)
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?
    }

    async fn former_slugs(
        &self,
        query: crate::FormerSlugQuery<'_>,
    ) -> StorageResult<Vec<crate::FormerSlug>> {
        let (condition, args) = match query {
            crate::FormerSlugQuery::Value {
                record_type,
                field,
                value,
            } => (
                "f.record_type = ?1 AND f.field = ?2 AND f.value = ?3",
                vec![
                    record_type.to_string(),
                    field.to_string(),
                    value.to_string(),
                ],
            ),
            crate::FormerSlugQuery::Type(record_type) => {
                ("f.record_type = ?1", vec![record_type.to_string()])
            }
            crate::FormerSlugQuery::Record(id) => ("f.record_id = ?1", vec![id.to_string()]),
        };
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(&format!(
                "{FORMER_SLUGS_SQL} WHERE {condition}
                 ORDER BY f.record_type, f.locale, f.field, f.value, f.scope"
            ))?;
            let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
            let mut found = Vec::new();
            while let Some(row) = rows.next()? {
                let scope: String = row.get(1)?;
                found.push(crate::FormerSlug {
                    record_type: row.get(0)?,
                    scope: ClaimScope::parse(&scope)
                        .ok_or_else(|| format!("unknown slug scope '{scope}'"))?,
                    locale: row.get(2)?,
                    field: row.get(3)?,
                    value: row.get(4)?,
                    record_id: row.get(5)?,
                    current: row.get(6)?,
                });
            }
            Ok(found)
        })
        .await?
    }

    async fn forget_former_slug(
        &self,
        former: &crate::FormerSlug,
        audit: &AuditEvent,
    ) -> StorageResult<bool> {
        let former = former.clone();
        let audit = audit.clone();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let removed = transaction.execute(
                "DELETE FROM former_slugs
                 WHERE record_type = ?1 AND scope = ?2 AND locale = ?3 AND field = ?4
                   AND value = ?5 AND record_id = ?6",
                params![
                    &former.record_type,
                    former.scope.as_str(),
                    &former.locale,
                    &former.field,
                    &former.value,
                    &former.record_id
                ],
            )?;
            if removed > 0 {
                insert_audit_event(&transaction, &audit, Some(&former.record_id), None)?;
            }
            transaction.commit()?;
            Ok(removed > 0)
        })
        .await?
    }

    async fn collection_dashboard_stats(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
    ) -> StorageResult<HashMap<String, crate::CollectionDashboardStats>> {
        if record_types.is_empty() {
            return Ok(HashMap::new());
        }
        let record_types = record_types.to_vec();
        let created_by = created_by.map(str::to_owned);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stats = HashMap::new();
            for chunk in record_types.chunks(400) {
                let placeholders = (1..=chunk.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut bound: Vec<rusqlite::types::Value> = chunk
                    .iter()
                    .map(|rt| rusqlite::types::Value::Text(rt.clone()))
                    .collect();
                let mut sql = format!(
                    "SELECT type,
                            COUNT(*),
                            COALESCE(SUM(CASE WHEN published_revision IS NOT NULL AND published_revision = revision THEN 1 ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN published_revision IS NULL OR published_revision != revision THEN 1 ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN publish_at IS NOT NULL OR unpublish_at IS NOT NULL THEN 1 ELSE 0 END), 0)
                     FROM records
                     WHERE deleted_at IS NULL AND type IN ({placeholders})"
                );
                if let Some(ref owner) = created_by {
                    bound.push(rusqlite::types::Value::Text(owner.clone()));
                    let _ = write!(sql, " AND created_by = ?{}", bound.len());
                }
                sql.push_str(" GROUP BY type");
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query(rusqlite::params_from_iter(bound))?;
                while let Some(row) = rows.next()? {
                    let rt: String = row.get(0)?;
                    let total: i64 = row.get(1)?;
                    let published: i64 = row.get(2)?;
                    let pending: i64 = row.get(3)?;
                    let scheduled: i64 = row.get(4)?;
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
            }
            Ok(stats)
        })
        .await?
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
        let record_types = record_types.to_vec();
        let created_by = created_by.map(str::to_owned);
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let placeholders = (1..=record_types.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut bound: Vec<rusqlite::types::Value> = record_types
                .iter()
                .map(|rt| rusqlite::types::Value::Text(rt.clone()))
                .collect();
            let mut sql = format!(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
                 FROM records
                 WHERE deleted_at IS NULL AND type IN ({placeholders})"
            );
            if let Some(ref owner) = created_by {
                bound.push(rusqlite::types::Value::Text(owner.clone()));
                let _ = write!(sql, " AND created_by = ?{}", bound.len());
            }
            if pending_only {
                sql.push_str(" AND (published_revision IS NULL OR published_revision != revision)");
            }
            bound.push(rusqlite::types::Value::Integer(limit_i64));
            let _ = write!(sql, " ORDER BY updated_at DESC, id ASC LIMIT ?{}", bound.len());
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bound), record_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?
    }

    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<Record>> {
        let record_type = record_type.to_string();
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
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
        .await?
    }

    async fn count_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> StorageResult<usize> {
        let (filter, args) = published_filter(record_type, select)?;
        let sql = format!("SELECT COUNT(*) {filter}");
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let count: i64 =
                conn.query_row(&sql, rusqlite::params_from_iter(args.iter()), |row| {
                    row.get(0)
                })?;
            Ok(usize::try_from(count)?)
        })
        .await?
    }

    async fn list_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> StorageResult<Vec<Record>> {
        use rusqlite::types::Value as Sql;
        let (filter, mut args) = published_filter(record_type, select)?;
        let mut sql = format!(
            "SELECT r.id, r.type, v.data, r.created_at, v.created_at, r.locale, r.base_id, v.revision, r.created_by
             {filter}"
        );
        match &select.sort {
            None => sql.push_str(" ORDER BY r.id ASC"),
            Some(sort) => {
                // Missing values sort first when ascending and last when descending, as the
                // in-memory order does. The id tie-break always ascends.
                let direction = if sort.ascending { "ASC" } else { "DESC" };
                let _ = write!(
                    sql,
                    " ORDER BY (json_extract(v.data, ?) IS NOT NULL) {direction}, json_extract(v.data, ?) {direction}, r.id ASC"
                );
                args.push(sqlite_path(&sort.field)?);
                args.push(sqlite_path(&sort.field)?);
            }
        }
        sql.push_str(" LIMIT ? OFFSET ?");
        args.push(Sql::Integer(
            i64::try_from(select.limit).unwrap_or(i64::MAX),
        ));
        args.push(Sql::Integer(
            i64::try_from(select.offset).unwrap_or(i64::MAX),
        ));
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(&sql)?;
            let rows =
                statement.query_map(rusqlite::params_from_iter(args.iter()), record_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?
    }

    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<Record>> {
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
        ?.map_err(Into::into)
    }

    async fn list_after(
        &self,
        record_type: &str,
        published: bool,
        after: &str,
        limit: usize,
    ) -> StorageResult<Vec<Record>> {
        let record_type = record_type.to_string();
        let after = after.to_string();
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let sql = if published {
            LIST_PUBLISHED_AFTER_SQL
        } else {
            LIST_AFTER_SQL
        };
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map(params![record_type, after, limit], record_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?
    }

    async fn replace_revision_references(
        &self,
        record_id: &str,
        revision: i64,
        references: &[RelationReference],
    ) -> StorageResult<()> {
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
        .await?
        .map_err(Into::into)
    }

    async fn revision_rows_after(
        &self,
        after: Option<(&str, i64)>,
        limit: usize,
    ) -> StorageResult<Vec<RevisionRow>> {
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
            let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
            let rows =
                statement.query_map(params![after_id, after_revision, limit_i64], |row| {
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
        .await?
        .map_err(Into::into)
    }

    async fn list_translations(&self, record_id: &str) -> StorageResult<Vec<RecordTranslation>> {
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
        ?.map_err(Into::into)
    }

    async fn list_translations_batch(
        &self,
        record_ids: &[String],
    ) -> StorageResult<HashMap<String, Vec<RecordTranslation>>> {
        if record_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let record_ids = record_ids.to_vec();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut grouped: HashMap<String, Vec<RecordTranslation>> =
                HashMap::with_capacity(record_ids.len());
            for chunk in record_ids.chunks(400) {
                let placeholders = (1..=chunk.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                     FROM record_translations
                     WHERE record_id IN ({placeholders})
                     ORDER BY record_id, locale"
                );
                let mut stmt = conn.prepare(&sql)?;
                let params_iter = chunk
                    .iter()
                    .map(|id| rusqlite::types::Value::Text(id.clone()));
                let mut rows = stmt.query(rusqlite::params_from_iter(params_iter))?;
                while let Some(row) = rows.next()? {
                    let translation = translation_from_row(row)?;
                    grouped
                        .entry(translation.record_id.clone())
                        .or_default()
                        .push(translation);
                }
            }
            Ok(grouped)
        })
        .await?
    }

    async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> StorageResult<Option<RecordTranslation>> {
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
        ?.map_err(Into::into)
    }

    async fn upsert_translation(
        &self,
        record_id: &str,
        locale: &str,
        data: &Value,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
    ) -> StorageResult<RecordTranslation> {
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
        ?.map_err(Into::into)
    }

    async fn publish_translation(
        &self,
        record_id: &str,
        locale: &str,
        references: Vec<RelationReference>,
        expected_revision: Option<i64>,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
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
        ?.map_err(Into::into)
    }

    async fn unpublish_translation(
        &self,
        record_id: &str,
        locale: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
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
        ?.map_err(Into::into)
    }

    async fn delete_translation(&self, record_id: &str, locale: &str) -> StorageResult<bool> {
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
        ?.map_err(Into::into)
    }

    async fn list_revisions(&self, record_id: &str) -> StorageResult<Vec<RecordRevision>> {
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
        .await?
        .map_err(Into::into)
    }

    async fn get_revision(
        &self,
        record_id: &str,
        revision: i64,
    ) -> StorageResult<Option<RecordRevision>> {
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
        .await?
        .map_err(Into::into)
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
        .await?
        .map_err(Into::into)
    }
}
