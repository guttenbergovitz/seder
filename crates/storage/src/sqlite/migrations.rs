//! `MigrationAndMetaRepository` implementation for `SqliteRepository`.

use super::{
    check_relation_targets, hierarchy, insert_audit_event, params, parent_graph, rewrite_record_in,
    rewrite_translation_in, schedule, write_revision_references, write_slug_claims,
    AppliedMigration, Arc, AuditEvent, Error, HashMap, MigrationRewrite, OptionalExtension, Record,
    RecordTranslation, RelationReference, SlugClaim, SqliteRepository, TransactionBehavior,
    TrashedRecord, Value,
};
use crate::StorageResult;
use async_trait::async_trait;

/// The `rowid`s of the search rows of every record.
fn search_rowids(conn: &rusqlite::Connection) -> rusqlite::Result<HashMap<String, Vec<i64>>> {
    let mut statement = conn.prepare("SELECT record_id, rowid FROM records_fts")?;
    let mut rows = statement.query([])?;
    let mut found: HashMap<String, Vec<i64>> = HashMap::new();
    while let Some(row) = rows.next()? {
        found.entry(row.get(0)?).or_default().push(row.get(1)?);
    }
    Ok(found)
}

#[expect(
    clippy::too_many_lines,
    reason = "transactional SQLite migration, bundle import and verify snapshot routines run in a single transaction"
)]
#[async_trait]
impl crate::MigrationAndMetaRepository for SqliteRepository {
    async fn get_metadata(&self, key: &str) -> StorageResult<Option<String>> {
        let key = key.to_string();
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || -> StorageResult<_> {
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
        .await?
    }

    async fn set_schema_checkpoint_if(
        &self,
        expected: Option<&str>,
        hash: &str,
        definition: &str,
        forms: &str,
    ) -> StorageResult<bool> {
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
        .await?.map_err(Into::into)
    }

    async fn set_metadata(&self, key: &str, value: &str) -> StorageResult<()> {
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
        .await?
        .map_err(Into::into)
    }

    async fn list_applied_migrations(&self) -> StorageResult<Vec<AppliedMigration>> {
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
        .await?
        .map_err(Into::into)
    }

    async fn record_migration(&self, migration: &AppliedMigration) -> StorageResult<()> {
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
        .await?
        .map_err(Into::into)
    }

    async fn rewrite_record_snapshots(
        &self,
        id: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
        draft_references: &[RelationReference],
        published_references: &[RelationReference],
    ) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
    }

    async fn rewrite_translation_snapshots(
        &self,
        record_id: &str,
        locale: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
    ) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
    }

    async fn apply_migration(
        &self,
        migration: &AppliedMigration,
        rewrites: &[MigrationRewrite],
        lock_owner: Option<&str>,
    ) -> StorageResult<bool> {
        let migration = migration.clone();
        let rewrites = rewrites.to_vec();
        let lock_owner = lock_owner.map(str::to_owned);
        let now = Self::now()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(expected_owner) = lock_owner.as_deref() {
                let existing: Option<String> = transaction
                    .query_row(
                        "SELECT value FROM schema_metadata WHERE key = 'migration_lock'",
                        [],
                        |row| row.get(0),
                    )
                    .optional()?;
                let still_owner = existing
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .and_then(|v| {
                        v.get("owner")
                            .and_then(Value::as_str)
                            .map(|h| h == expected_owner)
                    })
                    .unwrap_or(false);
                if !still_owner {
                    return Err(Box::new(crate::StorageError::MigrationLockLost(
                        expected_owner.to_owned(),
                    )) as Box<dyn Error + Send + Sync>);
                }
            }
            let mut bumped_records: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut pending_claims: Vec<(
                String,
                &'static str,
                Option<String>,
                Vec<SlugClaim>,
                Vec<SlugClaim>,
            )> = Vec::new();
            let mut search_rows: Option<HashMap<String, Vec<i64>>> = None;
            let mut slug_renames = Vec::new();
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
                    MigrationRewrite::RenameFormerSlugs {
                        record_type,
                        from,
                        to,
                    } => {
                        slug_renames.push((record_type, from, to));
                        true
                    }
                    MigrationRewrite::ReplaceSearch { record_id, entries } => {
                        // One pass over the index finds every record's rows; a scan per
                        // record would be quadratic (ADR 0101).
                        if search_rows.is_none() {
                            search_rows = Some(search_rowids(&transaction)?);
                        }
                        for rowid in search_rows
                            .as_mut()
                            .and_then(|rows| rows.remove(record_id))
                            .unwrap_or_default()
                        {
                            transaction.execute(
                                "DELETE FROM records_fts WHERE rowid = ?1",
                                params![rowid],
                            )?;
                        }
                        for entry in entries {
                            let title_folded = crate::fold_search_text(&entry.title);
                            let body_folded = crate::fold_search_text(&entry.body);
                            transaction.execute(
                                "INSERT INTO records_fts (rowid, record_id, record_type, scope, locale, title, body, title_folded, body_folded)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                                params![
                                    super::search::search_rowid(
                                        &entry.record_id,
                                        entry.scope.as_str(),
                                        &entry.locale,
                                    ),
                                    &entry.record_id,
                                    &entry.record_type,
                                    entry.scope.as_str(),
                                    &entry.locale,
                                    &entry.title,
                                    &entry.body,
                                    &title_folded,
                                    &body_folded,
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
            for (record_type, from, to) in &slug_renames {
                transaction.execute(
                    "UPDATE OR REPLACE former_slugs SET field = ?3 WHERE record_type = ?1 AND field = ?2",
                    params![record_type, from, to],
                )?;
            }
            if !slug_renames.is_empty() {
                // Rewriting the claims under the new name left each current slug in the history.
                transaction.execute(
                    "DELETE FROM former_slugs
                 WHERE EXISTS (SELECT 1 FROM slug_claims c
                   WHERE c.source = 'published' AND c.record_type = former_slugs.record_type
                     AND c.scope = former_slugs.scope AND c.locale = former_slugs.locale
                     AND c.field = former_slugs.field AND c.value = former_slugs.value)",
                    [],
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
        ?.map_err(Into::into)
    }

    async fn acquire_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> StorageResult<bool> {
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
        .await?
        .map_err(Into::into)
    }

    async fn renew_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> StorageResult<bool> {
        let owner = owner.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<bool> {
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
            let can_renew = existing
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .is_some_and(|parsed| {
                    let holder = parsed.get("owner").and_then(Value::as_str).unwrap_or("");
                    let held_until = parsed
                        .get("expires_at")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    holder == owner && held_until > now
                });
            if !can_renew {
                return Ok(false);
            }
            let payload = serde_json::json!({
                "owner": owner,
                "expires_at": expires_at,
            })
            .to_string();
            transaction.execute(
                "UPDATE schema_metadata SET value = ?1 WHERE key = 'migration_lock'",
                params![&payload],
            )?;
            transaction.commit()?;
            Ok(true)
        })
        .await?
    }

    async fn release_migration_lock(&self, owner: &str) -> StorageResult<()> {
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
        .await?
        .map_err(Into::into)
    }

    async fn apply_content_bundle(
        &self,
        records: &[crate::ImportBundleRecord],
        prune_ids: &[String],
    ) -> StorageResult<crate::ImportBundleOutcome> {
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
                        &format!(
                            "UPDATE records
                             SET data = ?1, updated_at = ?2, locale = COALESCE(?3, locale),
                                 revision = ?4, published_revision = ?5,
                                 first_published_at = COALESCE(?6, first_published_at),
                                 last_published_at = CASE WHEN ?7 IS NOT NULL THEN ?7 ELSE last_published_at END,
                                 {}
                             WHERE id = ?8",
                            schedule::CLEAR
                        ),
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
                    tx.execute(
                        "DELETE FROM record_reviews WHERE record_id = ?1",
                        params![&record_id],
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

            // Verify every touched hierarchical taxonomy remains acyclic after all writes & prunes.
            let mut vocabularies: std::collections::BTreeSet<(&str, &str)> =
                std::collections::BTreeSet::new();
            for item in &records {
                if let Some(field) = item.hierarchy_field.as_deref() {
                    vocabularies.insert((item.record_type.as_str(), field));
                }
            }
            for (vocab, field) in vocabularies {
                let graph = parent_graph(&tx, vocab, field)?;
                hierarchy::check_vocabulary(&graph).map_err(crate::StorageError::from)?;
            }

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

            if outcome.records_written > 0 || outcome.records_pruned > 0 {
                let event = AuditEvent {
                    id: Self::generate_id()?,
                    timestamp: now.clone(),
                    actor_id: None,
                    actor_username: "cli".to_string(),
                    action: "content.import".to_string(),
                    resource_type: "*".to_string(),
                    resource_id: "bundle".to_string(),
                    details: serde_json::json!({
                        "records_written": outcome.records_written,
                        "records_published": outcome.records_published,
                        "translations_written": outcome.translations_written,
                        "records_pruned": outcome.records_pruned,
                    }),
                };
                insert_audit_event(&tx, &event, None, None)?;
            }

            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(outcome)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn list_record_types(&self) -> StorageResult<Vec<String>> {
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
        .await?
        .map_err(Into::into)
    }

    async fn list_slug_claims(&self) -> StorageResult<Vec<crate::StoredSlugClaim>> {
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
        .await?
        .map_err(Into::into)
    }

    async fn verify_store_snapshot(&self) -> StorageResult<crate::StoreVerificationSnapshot> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<crate::StoreVerificationSnapshot> {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;

            let record_types: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT DISTINCT type FROM records WHERE deleted_at IS NULL ORDER BY type",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };

            let live_records: Vec<Record> = {
                let mut stmt = tx.prepare(
                    "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
                     FROM records WHERE deleted_at IS NULL ORDER BY type, id",
                )?;
                let mut rows = stmt.query([])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let data_str: String = row.get(2)?;
                    out.push(Record {
                        id: row.get(0)?,
                        record_type: row.get(1)?,
                        data: serde_json::from_str(&data_str)?,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                        locale: row.get(5)?,
                        base_id: row.get(6)?,
                        revision: row.get(7)?,
                        created_by: row.get(8)?,
                    });
                }
                out
            };

            let published_records: Vec<Record> = {
                let mut stmt = tx.prepare(
                    "SELECT r.id, r.type, v.data, r.created_at, r.updated_at, r.locale, r.base_id, v.revision, r.created_by
                     FROM records r
                     JOIN record_revisions v ON v.record_id = r.id AND v.revision = r.published_revision
                     WHERE r.deleted_at IS NULL AND r.published_revision IS NOT NULL
                     ORDER BY r.type, r.id",
                )?;
                let mut rows = stmt.query([])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let data_str: String = row.get(2)?;
                    out.push(Record {
                        id: row.get(0)?,
                        record_type: row.get(1)?,
                        data: serde_json::from_str(&data_str)?,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                        locale: row.get(5)?,
                        base_id: row.get(6)?,
                        revision: row.get(7)?,
                        created_by: row.get(8)?,
                    });
                }
                out
            };

            let published_missing_revision_ids: Vec<(String, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT r.id, r.type FROM records r
                     WHERE r.deleted_at IS NULL AND r.published_revision IS NOT NULL
                       AND NOT EXISTS (
                           SELECT 1 FROM record_revisions v
                           WHERE v.record_id = r.id AND v.revision = r.published_revision
                       )
                     ORDER BY r.type, r.id",
                )?;
                let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };

            let trashed_records: Vec<TrashedRecord> = {
                let mut stmt = tx.prepare(
                    "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by, deleted_at, deleted_by
                     FROM records WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id",
                )?;
                let mut rows = stmt.query([])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let data_str: String = row.get(2)?;
                    out.push(TrashedRecord {
                        record: Record {
                            id: row.get(0)?,
                            record_type: row.get(1)?,
                            data: serde_json::from_str(&data_str)?,
                            created_at: row.get(3)?,
                            updated_at: row.get(4)?,
                            locale: row.get(5)?,
                            base_id: row.get(6)?,
                            revision: row.get(7)?,
                            created_by: row.get(8)?,
                        },
                        deleted_at: row.get(9)?,
                        deleted_by: row.get(10)?,
                    });
                }
                out
            };

            let translations: HashMap<String, Vec<RecordTranslation>> = {
                let mut stmt = tx.prepare(
                    "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                     FROM record_translations ORDER BY record_id, locale",
                )?;
                let mut rows = stmt.query([])?;
                let mut map: HashMap<String, Vec<RecordTranslation>> = HashMap::new();
                while let Some(row) = rows.next()? {
                    let record_id: String = row.get(0)?;
                    let data_str: String = row.get(2)?;
                    let pub_data_str: Option<String> = row.get(5)?;
                    let tr = RecordTranslation {
                        record_id: record_id.clone(),
                        locale: row.get(1)?,
                        data: serde_json::from_str(&data_str)?,
                        revision: row.get(3)?,
                        published_revision: row.get(4)?,
                        published_data: pub_data_str
                            .as_deref()
                            .map(serde_json::from_str)
                            .transpose()?,
                        updated_at: row.get(6)?,
                    };
                    map.entry(record_id).or_default().push(tr);
                }
                map
            };

            let slug_claims: Vec<crate::StoredSlugClaim> = {
                let mut stmt = tx.prepare(
                    "SELECT record_type, scope, locale, field, value, source, record_id
                     FROM slug_claims
                     ORDER BY record_type, scope, locale, field, value, source, record_id",
                )?;
                let mut rows = stmt.query([])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let scope_str: String = row.get(1)?;
                    let source_str: String = row.get(5)?;
                    let scope = crate::ClaimScope::parse(&scope_str)
                        .ok_or_else(|| format!("unknown slug claim scope '{scope_str}'"))?;
                    let source = crate::ClaimSource::parse(&source_str)
                        .ok_or_else(|| format!("unknown slug claim source '{source_str}'"))?;
                    out.push(crate::StoredSlugClaim {
                        record_type: row.get(0)?,
                        scope,
                        locale: row.get(2)?,
                        field: row.get(3)?,
                        value: row.get(4)?,
                        source,
                        record_id: row.get(6)?,
                    });
                }
                out
            };

            let mut slug_claim_owner_anomalies = Vec::new();
            {
                let mut stmt = tx.prepare(
                    "SELECT o.record_type, o.scope, o.locale, o.field, o.value, o.record_id
                     FROM slug_claim_owners o
                     WHERE NOT EXISTS (
                         SELECT 1 FROM slug_claims c
                         WHERE c.record_type = o.record_type AND c.scope = o.scope
                           AND c.locale = o.locale AND c.field = o.field
                           AND c.value = o.value AND c.record_id = o.record_id
                     )",
                )?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let rt: String = row.get(0)?;
                    let scope: String = row.get(1)?;
                    let locale: String = row.get(2)?;
                    let field: String = row.get(3)?;
                    let value: String = row.get(4)?;
                    let rid: String = row.get(5)?;
                    slug_claim_owner_anomalies.push(format!(
                        "orphaned slug_claim_owners row for {rt} ({scope}, locale='{locale}', {field}='{value}', record='{rid}')"
                    ));
                }
            }
            {
                let mut stmt = tx.prepare(
                    "SELECT c.record_type, c.scope, c.locale, c.field, c.value, c.record_id
                     FROM slug_claims c
                     WHERE NOT EXISTS (
                         SELECT 1 FROM slug_claim_owners o
                         WHERE o.record_type = c.record_type AND o.scope = c.scope
                           AND o.locale = c.locale AND o.field = c.field
                           AND o.value = c.value AND o.record_id = c.record_id
                     )",
                )?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let rt: String = row.get(0)?;
                    let scope: String = row.get(1)?;
                    let locale: String = row.get(2)?;
                    let field: String = row.get(3)?;
                    let value: String = row.get(4)?;
                    let rid: String = row.get(5)?;
                    slug_claim_owner_anomalies.push(format!(
                        "missing or mismatched slug_claim_owners entry for {rt} ({scope}, locale='{locale}', {field}='{value}', record='{rid}')"
                    ));
                }
            }

            let search_entries: Vec<crate::StoredSearchEntry> = {
                let mut stmt = tx.prepare(
                    "SELECT record_id, record_type, scope, locale, title, body
                     FROM records_fts
                     ORDER BY record_id, scope, locale",
                )?;
                let mut rows = stmt.query([])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let scope_str: String = row.get(2)?;
                    let scope = match scope_str.as_str() {
                        "draft" => crate::SearchScope::Draft,
                        "published" => crate::SearchScope::Published,
                        other => return Err(format!("unknown search scope '{other}'").into()),
                    };
                    out.push(crate::StoredSearchEntry {
                        record_id: row.get(0)?,
                        record_type: row.get(1)?,
                        scope,
                        locale: row.get(3)?,
                        title: row.get(4)?,
                        body: row.get(5)?,
                    });
                }
                out
            };

            let mut storage_integrity_errors = Vec::new();
            {
                let mut stmt = tx.prepare("PRAGMA quick_check")?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let line: String = row.get(0)?;
                    if line != "ok" {
                        storage_integrity_errors.push(format!("SQLite quick_check: {line}"));
                    }
                }
            }
            {
                let mut stmt = tx.prepare("PRAGMA foreign_key_check")?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let table: String = row.get(0)?;
                    let rowid: Option<i64> = row.get(1)?;
                    let parent: String = row.get(2)?;
                    storage_integrity_errors.push(format!(
                        "SQLite foreign_key_check violation in '{table}' (rowid {rowid:?}) referencing '{parent}'"
                    ));
                }
            }

            tx.commit()?;
            Ok(crate::StoreVerificationSnapshot {
                record_types,
                live_records,
                published_records,
                published_missing_revision_ids,
                trashed_records,
                translations,
                slug_claims,
                slug_claim_owner_anomalies,
                search_entries,
                storage_integrity_errors,
            })
        })
        .await?
    }
}
