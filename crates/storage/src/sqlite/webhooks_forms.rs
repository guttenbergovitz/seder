//! `WebhookAndFormRepository` implementation for `SqliteRepository`.

use super::{
    insert_webhook_delivery, params, webhook_delivery_row, Arc, AuditEvent, Error,
    IdempotencyClaim, OptionalExtension, SqliteRepository, TransactionBehavior, Value,
    WebhookDelivery, IDEMPOTENCY_IN_PROGRESS_TTL_SECS,
};
use crate::StorageResult;
use async_trait::async_trait;

#[async_trait]
impl crate::WebhookAndFormRepository for SqliteRepository {
    async fn enqueue_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<i64> {
        let conn = Arc::clone(&self.conn);
        let d = delivery.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO webhook_deliveries
                    (webhook, url, event, body, signature, status, attempts, last_error,
                     next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    d.webhook,
                    d.url,
                    d.event,
                    d.body,
                    d.signature,
                    d.status,
                    d.attempts,
                    d.last_error,
                    d.next_attempt_at,
                    d.created_at,
                    d.updated_at,
                    d.subject,
                    d.signature_v2,
                    d.signed_at
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(conn.last_insert_rowid())
        })
        .await?
        .map_err(Into::into)
    }

    async fn due_webhook_deliveries(
        &self,
        now: i64,
        limit: i64,
    ) -> StorageResult<Vec<WebhookDelivery>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT d.id, d.webhook, d.url, d.event, d.body, d.signature, d.status, d.attempts,
                        d.last_error, d.next_attempt_at, d.created_at, d.updated_at, d.subject,
                        d.signature_v2, d.signed_at
                   FROM webhook_deliveries d
                  WHERE d.status = 'pending' AND d.next_attempt_at <= ?1
                    AND (d.subject IS NULL OR NOT EXISTS (
                        SELECT 1 FROM webhook_deliveries earlier
                         WHERE earlier.webhook = d.webhook
                           AND earlier.subject = d.subject
                           AND earlier.status = 'pending'
                           AND earlier.id < d.id
                    ))
                  ORDER BY d.next_attempt_at, d.id
                  LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(params![now, limit], webhook_delivery_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows)
        })
        .await?
        .map_err(Into::into)
    }

    async fn save_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let d = delivery.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "UPDATE webhook_deliveries
                    SET status = ?1, attempts = ?2, last_error = ?3,
                        next_attempt_at = ?4, updated_at = ?5
                  WHERE id = ?6",
                params![
                    d.status,
                    d.attempts,
                    d.last_error,
                    d.next_attempt_at,
                    d.updated_at,
                    d.id
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn complete_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
        expected_lease: i64,
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let d = delivery.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE webhook_deliveries
                    SET status = ?1, attempts = ?2, last_error = ?3,
                        next_attempt_at = ?4, updated_at = ?5
                  WHERE id = ?6 AND next_attempt_at = ?7 AND status = 'pending'",
                params![
                    d.status,
                    d.attempts,
                    d.last_error,
                    d.next_attempt_at,
                    d.updated_at,
                    d.id,
                    expected_lease
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn claim_webhook_delivery(
        &self,
        id: i64,
        expected_next_attempt_at: i64,
        lease_until: i64,
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE webhook_deliveries
                    SET next_attempt_at = ?3, attempts = attempts + 1
                  WHERE id = ?1 AND next_attempt_at = ?2 AND status = 'pending'",
                params![id, expected_next_attempt_at, lease_until],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn recent_webhook_deliveries(&self, limit: i64) -> StorageResult<Vec<WebhookDelivery>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT id, webhook, url, event, body, signature, status, attempts, last_error,
                        next_attempt_at, created_at, updated_at, subject, signature_v2, signed_at
                   FROM webhook_deliveries ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![limit], webhook_delivery_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows)
        })
        .await?
        .map_err(Into::into)
    }

    async fn append_audit_event(&self, event: &AuditEvent) -> StorageResult<()> {
        let event = event.clone();
        let details_json = serde_json::to_string(&event.details)?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO audit_events (id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &event.id,
                    &event.timestamp,
                    &event.actor_id,
                    &event.actor_username,
                    &event.action,
                    &event.resource_type,
                    &event.resource_id,
                    &details_json,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        ?.map_err(Into::into)
    }

    async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<AuditEvent>> {
        let limit = i64::try_from(limit).unwrap_or(100);
        let offset = i64::try_from(offset).unwrap_or(0);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details
                 FROM audit_events
                 ORDER BY timestamp DESC, id DESC
                 LIMIT ?1 OFFSET ?2",
            )?;
            let mut rows = stmt.query(params![limit, offset])?;
            let mut events = Vec::new();
            while let Some(row) = rows.next()? {
                let details_str: String = row.get(7)?;
                let details: Value = serde_json::from_str(&details_str).unwrap_or(Value::Null);
                events.push(AuditEvent {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    actor_id: row.get(2)?,
                    actor_username: row.get(3)?,
                    action: row.get(4)?,
                    resource_type: row.get(5)?,
                    resource_id: row.get(6)?,
                    details,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(events)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn purge_audit_events(&self, before_unix: i64) -> StorageResult<usize> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let deleted = conn.execute(
                "DELETE FROM audit_events
                 WHERE timestamp != ''
                   AND timestamp NOT GLOB '*[^0-9]*'
                   AND CAST(timestamp AS INTEGER) < ?1",
                params![before_unix],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted)
        })
        .await?
        .map_err(Into::into)
    }

    async fn create_form_submission(
        &self,
        submission: &crate::FormSubmission,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<()> {
        let submission = submission.clone();
        let data = serde_json::to_string(&submission.data)?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "INSERT INTO form_submissions (id, form_key, data, status, submitted_at, ip_hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &submission.id,
                    &submission.form_key,
                    &data,
                    &submission.status,
                    &submission.submitted_at,
                    &submission.ip_hash,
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

    async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<crate::FormSubmission>> {
        let form_key = form_key.to_string();
        let status = status.map(str::to_string);
        let limit = i64::try_from(limit).unwrap_or(50);
        let offset = i64::try_from(offset).unwrap_or(0);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut items = Vec::new();
            if let Some(status) = status {
                let mut stmt = conn.prepare(
                    "SELECT id, form_key, data, status, submitted_at, ip_hash
                     FROM form_submissions
                     WHERE form_key = ?1 AND status = ?2
                     ORDER BY submitted_at DESC, id DESC
                     LIMIT ?3 OFFSET ?4",
                )?;
                let mut rows = stmt.query(params![&form_key, &status, limit, offset])?;
                while let Some(row) = rows.next()? {
                    let raw: String = row.get(2)?;
                    let data = serde_json::from_str(&raw).unwrap_or(Value::Null);
                    items.push(crate::FormSubmission {
                        id: row.get(0)?,
                        form_key: row.get(1)?,
                        data,
                        status: row.get(3)?,
                        submitted_at: row.get(4)?,
                        ip_hash: row.get(5)?,
                    });
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, form_key, data, status, submitted_at, ip_hash
                     FROM form_submissions
                     WHERE form_key = ?1
                     ORDER BY submitted_at DESC, id DESC
                     LIMIT ?2 OFFSET ?3",
                )?;
                let mut rows = stmt.query(params![&form_key, limit, offset])?;
                while let Some(row) = rows.next()? {
                    let raw: String = row.get(2)?;
                    let data = serde_json::from_str(&raw).unwrap_or(Value::Null);
                    items.push(crate::FormSubmission {
                        id: row.get(0)?,
                        form_key: row.get(1)?,
                        data,
                        status: row.get(3)?,
                        submitted_at: row.get(4)?,
                        ip_hash: row.get(5)?,
                    });
                }
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(items)
        })
        .await?
        .map_err(Into::into)
    }

    async fn count_form_submissions(&self, form_key: &str) -> StorageResult<(usize, usize)> {
        let form_key = form_key.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let (total, unread): (i64, i64) = conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN status = 'unread' THEN 1 ELSE 0 END), 0)
                 FROM form_submissions
                 WHERE form_key = ?1",
                params![&form_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>((
                usize::try_from(total).unwrap_or(0),
                usize::try_from(unread).unwrap_or(0),
            ))
        })
        .await?
        .map_err(Into::into)
    }

    async fn set_form_submission_status(
        &self,
        form_key: &str,
        id: &str,
        status: &str,
    ) -> StorageResult<bool> {
        let form_key = form_key.to_string();
        let id = id.to_string();
        let status = status.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let updated = conn.execute(
                "UPDATE form_submissions SET status = ?1 WHERE id = ?2 AND form_key = ?3",
                params![&status, &id, &form_key],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(updated > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn delete_form_submission(&self, form_key: &str, id: &str) -> StorageResult<bool> {
        let form_key = form_key.to_string();
        let id = id.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<bool> {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let deleted = transaction.execute(
                "DELETE FROM form_submissions WHERE id = ?1 AND form_key = ?2",
                params![&id, &form_key],
            )?;
            if deleted > 0 {
                transaction.execute(
                    "DELETE FROM webhook_deliveries WHERE subject = ?1",
                    params![&id],
                )?;
                transaction.commit()?;
                Ok(true)
            } else {
                Ok(false)
            }
        })
        .await?
    }

    async fn purge_webhook_deliveries(&self, updated_before: i64) -> StorageResult<usize> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let deleted = conn.execute(
                "DELETE FROM webhook_deliveries
                 WHERE status IN ('delivered', 'failed') AND updated_at < ?1",
                params![updated_before],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted)
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_idempotency_key(
        &self,
        scope_key: &str,
    ) -> StorageResult<Option<crate::IdempotencyRecord>> {
        let scope_key = scope_key.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<_> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let record = conn
                .query_row(
                    "SELECT scope_key, request_hash, status_code, response_body, created_at, claim_token
                     FROM idempotency_keys WHERE scope_key = ?1",
                    params![&scope_key],
                    |row| {
                        let status: i64 = row.get(2)?;
                        Ok(crate::IdempotencyRecord {
                            scope_key: row.get(0)?,
                            request_hash: row.get(1)?,
                            status_code: u16::try_from(status).unwrap_or(200),
                            response_body: row.get(3)?,
                            created_at: row.get(4)?,
                            claim_token: row.get(5)?,
                        })
                    },
                )
                .optional()?;
            Ok(record)
        })
        .await?
    }

    async fn store_idempotency_key(&self, record: &crate::IdempotencyRecord) -> StorageResult<()> {
        let record = record.clone();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<()> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at, claim_token)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(scope_key) DO NOTHING",
                params![
                    &record.scope_key,
                    &record.request_hash,
                    i64::from(record.status_code),
                    &record.response_body,
                    &record.created_at,
                    &record.claim_token,
                ],
            )?;
            Ok(())
        })
        .await?
    }

    async fn claim_idempotency_key(
        &self,
        scope_key: &str,
        request_hash: &str,
        now_unix: i64,
    ) -> StorageResult<IdempotencyClaim> {
        let scope_key = scope_key.to_string();
        let request_hash = request_hash.to_string();
        let now_str = now_unix.to_string();
        let claim_token = Self::generate_id()?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<IdempotencyClaim> {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let inserted = tx.execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at, claim_token)
                 VALUES (?1, ?2, 0, '', ?3, ?4)
                 ON CONFLICT(scope_key) DO NOTHING",
                params![&scope_key, &request_hash, &now_str, &claim_token],
            )?;
            if inserted == 1 {
                tx.commit()?;
                return Ok(IdempotencyClaim::Acquired { claim_token });
            }
            let existing: crate::IdempotencyRecord = tx.query_row(
                "SELECT scope_key, request_hash, status_code, response_body, created_at, claim_token
                 FROM idempotency_keys WHERE scope_key = ?1",
                params![&scope_key],
                |row| {
                    let status: i64 = row.get(2)?;
                    Ok(crate::IdempotencyRecord {
                        scope_key: row.get(0)?,
                        request_hash: row.get(1)?,
                        status_code: u16::try_from(status).unwrap_or(0),
                        response_body: row.get(3)?,
                        created_at: row.get(4)?,
                        claim_token: row.get(5)?,
                    })
                },
            )?;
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
                        "UPDATE idempotency_keys
                         SET created_at = ?2, claim_token = ?3
                         WHERE scope_key = ?1 AND status_code = 0",
                        params![&scope_key, &now_str, &claim_token],
                    )?;
                    tx.commit()?;
                    return Ok(IdempotencyClaim::Acquired { claim_token });
                }
                return Ok(IdempotencyClaim::InProgress);
            }
            Ok(IdempotencyClaim::Replay(existing))
        })
        .await?
    }

    async fn release_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
    ) -> StorageResult<()> {
        let scope_key = scope_key.to_string();
        let claim_token = claim_token.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<()> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "DELETE FROM idempotency_keys
                 WHERE scope_key = ?1 AND status_code = 0 AND claim_token = ?2",
                params![&scope_key, &claim_token],
            )?;
            Ok(())
        })
        .await?
    }

    async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
        status_code: u16,
        response_body: &str,
    ) -> StorageResult<()> {
        let scope_key = scope_key.to_string();
        let claim_token = claim_token.to_string();
        let response_body = response_body.to_string();
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<()> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "UPDATE idempotency_keys
                 SET status_code = ?2, response_body = ?3
                 WHERE scope_key = ?1 AND claim_token = ?4",
                params![
                    &scope_key,
                    i64::from(status_code),
                    &response_body,
                    &claim_token,
                ],
            )?;
            Ok(())
        })
        .await?
    }

    async fn purge_expired_idempotency_keys(
        &self,
        created_before_unix: i64,
    ) -> StorageResult<usize> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> StorageResult<usize> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let deleted = conn.execute(
                "DELETE FROM idempotency_keys
                 WHERE CAST(created_at AS INTEGER) < ?1",
                params![created_before_unix],
            )?;
            Ok(deleted)
        })
        .await?
    }
}
