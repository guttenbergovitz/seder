//! `MigrationAndMetaRepository` implementation for `PostgresRepository`.

use super::{
    check_relation_targets, hierarchy, insert_audit_event, parent_graph, rewrite_record_in,
    rewrite_translation_in, schedule, trashed_from_row, write_revision_references,
    write_slug_claims, AppliedMigration, AuditEvent, HashMap, IsolationLevel, MigrationRewrite,
    PostgresRepository, Record, RecordTranslation, RelationReference, SlugClaim, Value,
};
use crate::StorageResult;
use async_trait::async_trait;

#[expect(
    clippy::too_many_lines,
    reason = "transactional PostgreSQL migration, bundle import and verify snapshot routines run in a single transaction"
)]
#[async_trait]
impl crate::MigrationAndMetaRepository for PostgresRepository {
    async fn get_metadata(&self, key: &str) -> StorageResult<Option<String>> {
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
    ) -> StorageResult<bool> {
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

    async fn set_metadata(&self, key: &str, value: &str) -> StorageResult<()> {
        let conn = self.pool.get().await?;
        conn.execute(
            "INSERT INTO schema_metadata (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = $2",
            &[&key, &value],
        ).await?;
        Ok(())
    }

    async fn list_applied_migrations(&self) -> StorageResult<Vec<AppliedMigration>> {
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

    async fn record_migration(&self, migration: &AppliedMigration) -> StorageResult<()> {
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
    ) -> StorageResult<bool> {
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
    ) -> StorageResult<bool> {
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
        lock_owner: Option<&str>,
    ) -> StorageResult<bool> {
        let now = Self::now()?;
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        if let Some(expected_owner) = lock_owner {
            let existing: Option<String> = transaction
                .query_opt(
                    "SELECT value FROM schema_metadata WHERE key = 'migration_lock' FOR UPDATE",
                    &[],
                )
                .await?
                .map(|row| row.get(0));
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
                return Err(crate::StorageError::MigrationLockLost(
                    expected_owner.to_owned(),
                ));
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
        let mut slug_renames = Vec::new();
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
                MigrationRewrite::RenameFormerSlugs {
                    record_type,
                    from,
                    to,
                } => {
                    slug_renames.push((record_type, from, to));
                    true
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
                        let title_folded = crate::fold_search_text(&entry.title);
                        let body_folded = crate::fold_search_text(&entry.body);
                        transaction
                            .execute(
                                "INSERT INTO records_search (record_id, scope, locale, record_type, title, body, search_vector)
                                 VALUES ($1, $2, $3, $4, $5, $6, setweight(to_tsvector('simple', $7), 'A') || setweight(to_tsvector('simple', $8), 'B'))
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
                                    &title_folded,
                                    &body_folded,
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
        for (record_type, from, to) in &slug_renames {
            // The unique key is the slug: an entry that is already under the new name is replaced.
            transaction
                .execute(
                    "WITH moved AS (
                        DELETE FROM former_slugs WHERE record_type = $1 AND field = $2 RETURNING *
                     )
                     INSERT INTO former_slugs (record_type, scope, locale, field, value, record_id)
                     SELECT record_type, scope, locale, $3, value, record_id FROM moved
                     ON CONFLICT (record_type, scope, locale, field, value)
                     DO UPDATE SET record_id = EXCLUDED.record_id",
                    &[record_type, from, to],
                )
                .await?;
        }
        if !slug_renames.is_empty() {
            // Rewriting the claims under the new name left each current slug in the history.
            transaction
                .execute(
                    "DELETE FROM former_slugs
                 WHERE EXISTS (SELECT 1 FROM slug_claims c
                   WHERE c.source = 'published' AND c.record_type = former_slugs.record_type
                     AND c.scope = former_slugs.scope AND c.locale = former_slugs.locale
                     AND c.field = former_slugs.field AND c.value = former_slugs.value)",
                    &[],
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
    ) -> StorageResult<bool> {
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

    async fn renew_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> StorageResult<bool> {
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
        transaction
            .execute(
                "UPDATE schema_metadata SET value = $1 WHERE key = 'migration_lock'",
                &[&payload],
            )
            .await?;
        transaction.commit().await?;
        Ok(true)
    }

    async fn release_migration_lock(&self, owner: &str) -> StorageResult<()> {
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
    ) -> StorageResult<crate::ImportBundleOutcome> {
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
                    let rev: i64 = row.get(1);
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

            let (final_rev, pub_rev): (i64, Option<i64>) =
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
                    &format!(
                        "UPDATE records
                         SET data = $1, updated_at = $2, locale = COALESCE($3, locale),
                             revision = $4, published_revision = $5,
                             first_published_at = COALESCE($6, first_published_at),
                             last_published_at = CASE WHEN $7::TEXT IS NOT NULL THEN $7 ELSE last_published_at END,
                             {}
                         WHERE id = $8",
                        schedule::CLEAR
                    ),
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
                tx.execute(
                    "DELETE FROM record_reviews WHERE record_id = $1",
                    &[&record_id],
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

        // Verify every touched hierarchical taxonomy remains acyclic after all writes & prunes.
        let mut vocabularies: std::collections::BTreeSet<(&str, &str)> =
            std::collections::BTreeSet::new();
        for item in records {
            if let Some(field) = item.hierarchy_field.as_deref() {
                vocabularies.insert((item.record_type.as_str(), field));
            }
        }
        if !vocabularies.is_empty() {
            tx.execute("LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE", &[])
                .await?;
            for (vocab, field) in vocabularies {
                let rows = tx
                    .query(&format!("{}$1", hierarchy::ACTIVE_EDGES), &[&vocab])
                    .await?;
                let graph = parent_graph(rows, field)?;
                hierarchy::check_vocabulary(&graph).map_err(crate::StorageError::from)?;
            }
        }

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
            insert_audit_event(&tx, &event, None, None).await?;
        }

        tx.commit().await?;
        Ok(outcome)
    }

    async fn list_record_types(&self) -> StorageResult<Vec<String>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT DISTINCT type FROM records WHERE deleted_at IS NULL ORDER BY type",
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|row| row.get(0)).collect())
    }

    async fn list_slug_claims(&self) -> StorageResult<Vec<crate::StoredSlugClaim>> {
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

    async fn verify_store_snapshot(&self) -> StorageResult<crate::StoreVerificationSnapshot> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;

        let record_types: Vec<String> = tx
            .query(
                "SELECT DISTINCT type FROM records WHERE deleted_at IS NULL ORDER BY type",
                &[],
            )
            .await?
            .into_iter()
            .map(|row| row.get(0))
            .collect();

        let mut live_records = Vec::new();
        for row in tx
            .query(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by
                 FROM records WHERE deleted_at IS NULL ORDER BY type, id",
                &[],
            )
            .await?
        {
            let data_str: String = row.get(2);
            live_records.push(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_str)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: row.get(7),
                created_by: row.get(8),
            });
        }

        let mut published_records = Vec::new();
        for row in tx
            .query(
                "SELECT r.id, r.type, v.data, r.created_at, r.updated_at, r.locale, r.base_id, v.revision, r.created_by
                 FROM records r
                 JOIN record_revisions v ON v.record_id = r.id AND v.revision = r.published_revision
                 WHERE r.deleted_at IS NULL AND r.published_revision IS NOT NULL
                 ORDER BY r.type, r.id",
                &[],
            )
            .await?
        {
            let data_str: String = row.get(2);
            published_records.push(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_str)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
                revision: row.get(7),
                created_by: row.get(8),
            });
        }

        let published_missing_revision_ids: Vec<(String, String)> = tx
            .query(
                "SELECT r.id, r.type FROM records r
                 WHERE r.deleted_at IS NULL AND r.published_revision IS NOT NULL
                   AND NOT EXISTS (
                       SELECT 1 FROM record_revisions v
                       WHERE v.record_id = r.id AND v.revision = r.published_revision
                   )
                 ORDER BY r.type, r.id",
                &[],
            )
            .await?
            .into_iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();

        let mut trashed_records = Vec::new();
        for row in tx
            .query(
                "SELECT id, type, data, created_at, updated_at, locale, base_id, revision, created_by, deleted_at, deleted_by
                 FROM records WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id",
                &[],
            )
            .await?
        {
            trashed_records.push(trashed_from_row(&row)?);
        }

        let mut translations: HashMap<String, Vec<RecordTranslation>> = HashMap::new();
        for row in tx
            .query(
                "SELECT record_id, locale, data, revision, published_revision, published_data, updated_at
                 FROM record_translations ORDER BY record_id, locale",
                &[],
            )
            .await?
        {
            let record_id: String = row.get(0);
            let data_str: String = row.get(2);
            let pub_data_str: Option<String> = row.get(5);
            let tr = RecordTranslation {
                record_id: record_id.clone(),
                locale: row.get(1),
                data: serde_json::from_str(&data_str)?,
                revision: row.get(3),
                published_revision: row.get(4),
                published_data: pub_data_str
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?,
                updated_at: row.get(6),
            };
            translations.entry(record_id).or_default().push(tr);
        }

        let mut slug_claims = Vec::new();
        for row in tx
            .query(
                "SELECT record_type, scope, locale, field, value, source, record_id
                 FROM slug_claims
                 ORDER BY record_type, scope, locale, field, value, source, record_id",
                &[],
            )
            .await?
        {
            let scope_str: String = row.get(1);
            let source_str: String = row.get(5);
            let scope = crate::ClaimScope::parse(&scope_str)
                .ok_or_else(|| format!("unknown slug claim scope '{scope_str}'"))?;
            let source = crate::ClaimSource::parse(&source_str)
                .ok_or_else(|| format!("unknown slug claim source '{source_str}'"))?;
            slug_claims.push(crate::StoredSlugClaim {
                record_type: row.get(0),
                scope,
                locale: row.get(2),
                field: row.get(3),
                value: row.get(4),
                source,
                record_id: row.get(6),
            });
        }

        let mut slug_claim_owner_anomalies = Vec::new();
        for row in tx
            .query(
                "SELECT o.record_type, o.scope, o.locale, o.field, o.value, o.record_id
                 FROM slug_claim_owners o
                 WHERE NOT EXISTS (
                     SELECT 1 FROM slug_claims c
                     WHERE c.record_type = o.record_type AND c.scope = o.scope
                       AND c.locale = o.locale AND c.field = o.field
                       AND c.value = o.value AND c.record_id = o.record_id
                 )",
                &[],
            )
            .await?
        {
            let rt: String = row.get(0);
            let scope: String = row.get(1);
            let locale: String = row.get(2);
            let field: String = row.get(3);
            let value: String = row.get(4);
            let rid: String = row.get(5);
            slug_claim_owner_anomalies.push(format!(
                "orphaned slug_claim_owners row for {rt} ({scope}, locale='{locale}', {field}='{value}', record='{rid}')"
            ));
        }
        for row in tx
            .query(
                "SELECT c.record_type, c.scope, c.locale, c.field, c.value, c.record_id
                 FROM slug_claims c
                 WHERE NOT EXISTS (
                     SELECT 1 FROM slug_claim_owners o
                     WHERE o.record_type = c.record_type AND o.scope = c.scope
                       AND o.locale = c.locale AND o.field = c.field
                       AND o.value = c.value AND o.record_id = c.record_id
                 )",
                &[],
            )
            .await?
        {
            let rt: String = row.get(0);
            let scope: String = row.get(1);
            let locale: String = row.get(2);
            let field: String = row.get(3);
            let value: String = row.get(4);
            let rid: String = row.get(5);
            slug_claim_owner_anomalies.push(format!(
                "missing or mismatched slug_claim_owners entry for {rt} ({scope}, locale='{locale}', {field}='{value}', record='{rid}')"
            ));
        }

        let mut search_entries = Vec::new();
        for row in tx
            .query(
                "SELECT record_id, record_type, scope, locale, title, body
                 FROM records_search
                 ORDER BY record_id, scope, locale",
                &[],
            )
            .await?
        {
            let scope_str: String = row.get(2);
            let scope = match scope_str.as_str() {
                "draft" => crate::SearchScope::Draft,
                "published" => crate::SearchScope::Published,
                other => return Err(format!("unknown search scope '{other}'").into()),
            };
            search_entries.push(crate::StoredSearchEntry {
                record_id: row.get(0),
                record_type: row.get(1),
                scope,
                locale: row.get(3),
                title: row.get(4),
                body: row.get(5),
            });
        }

        tx.commit().await?;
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
            storage_integrity_errors: Vec::new(),
        })
    }
}
