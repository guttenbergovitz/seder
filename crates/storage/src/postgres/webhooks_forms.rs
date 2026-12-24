//! `WebhookAndFormRepository` implementation for `PostgresRepository`.

use super::{
    insert_webhook_delivery, webhook_delivery_from_row, AuditEvent, IdempotencyClaim,
    IsolationLevel, PostgresRepository, Value, WebhookDelivery, IDEMPOTENCY_IN_PROGRESS_TTL_SECS,
};
use crate::StorageResult;
use async_trait::async_trait;

#[async_trait]
impl crate::WebhookAndFormRepository for PostgresRepository {
    async fn enqueue_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<i64> {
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
    ) -> StorageResult<Vec<WebhookDelivery>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT d.id, d.webhook, d.url, d.event, d.body, d.signature, d.status, d.attempts,
                        d.last_error, d.next_attempt_at, d.created_at, d.updated_at, d.subject,
                        d.signature_v2, d.signed_at
                   FROM webhook_deliveries d
                  WHERE d.status = 'pending' AND d.next_attempt_at <= $1
                    AND (d.subject IS NULL OR NOT EXISTS (
                        SELECT 1 FROM webhook_deliveries earlier
                         WHERE earlier.webhook = d.webhook
                           AND earlier.subject = d.subject
                           AND earlier.status = 'pending'
                           AND earlier.id < d.id
                    ))
                  ORDER BY d.next_attempt_at, d.id
                  LIMIT $2",
                &[&now, &limit],
            )
            .await?;
        Ok(rows.iter().map(webhook_delivery_from_row).collect())
    }

    async fn save_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<()> {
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

    async fn complete_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
        expected_lease: i64,
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE webhook_deliveries
                    SET status = $1, attempts = $2, last_error = $3,
                        next_attempt_at = $4, updated_at = $5
                  WHERE id = $6 AND next_attempt_at = $7 AND status = 'pending'",
                &[
                    &delivery.status,
                    &delivery.attempts,
                    &delivery.last_error,
                    &delivery.next_attempt_at,
                    &delivery.updated_at,
                    &delivery.id,
                    &expected_lease,
                ],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn claim_webhook_delivery(
        &self,
        id: i64,
        expected_next_attempt_at: i64,
        lease_until: i64,
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE webhook_deliveries
                    SET next_attempt_at = $3, attempts = attempts + 1
                  WHERE id = $1 AND next_attempt_at = $2 AND status = 'pending'",
                &[&id, &expected_next_attempt_at, &lease_until],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn recent_webhook_deliveries(&self, limit: i64) -> StorageResult<Vec<WebhookDelivery>> {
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

    async fn append_audit_event(&self, event: &AuditEvent) -> StorageResult<()> {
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
    ) -> StorageResult<Vec<AuditEvent>> {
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

    async fn purge_audit_events(&self, before_unix: i64) -> StorageResult<usize> {
        let client = self.pool.get().await?;
        let deleted = client
            .execute(
                "DELETE FROM audit_events
                 WHERE timestamp ~ '^[0-9]+$'
                   AND timestamp::BIGINT < $1",
                &[&before_unix],
            )
            .await?;
        Ok(usize::try_from(deleted).unwrap_or(usize::MAX))
    }

    async fn create_form_submission(
        &self,
        submission: &crate::FormSubmission,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<()> {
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
    ) -> StorageResult<Vec<crate::FormSubmission>> {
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

    async fn count_form_submissions(&self, form_key: &str) -> StorageResult<(usize, usize)> {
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
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let updated = client
            .execute(
                "UPDATE form_submissions SET status = $1 WHERE id = $2 AND form_key = $3",
                &[&status, &id, &form_key],
            )
            .await?;
        Ok(updated > 0)
    }

    async fn delete_form_submission(&self, form_key: &str, id: &str) -> StorageResult<bool> {
        let mut client = self.pool.get().await?;
        let transaction = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let deleted = transaction
            .execute(
                "DELETE FROM form_submissions WHERE id = $1 AND form_key = $2",
                &[&id, &form_key],
            )
            .await?;
        if deleted > 0 {
            transaction
                .execute("DELETE FROM webhook_deliveries WHERE subject = $1", &[&id])
                .await?;
            transaction.commit().await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn purge_webhook_deliveries(&self, updated_before: i64) -> StorageResult<usize> {
        let client = self.pool.get().await?;
        let deleted = client
            .execute(
                "DELETE FROM webhook_deliveries
                 WHERE status IN ('delivered', 'failed') AND updated_at < $1",
                &[&updated_before],
            )
            .await?;
        Ok(usize::try_from(deleted).unwrap_or(usize::MAX))
    }

    async fn get_idempotency_key(
        &self,
        scope_key: &str,
    ) -> StorageResult<Option<crate::IdempotencyRecord>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT scope_key, request_hash, status_code, response_body, created_at, claim_token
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
                claim_token: row.get(5),
            }
        }))
    }

    async fn store_idempotency_key(&self, record: &crate::IdempotencyRecord) -> StorageResult<()> {
        let client = self.pool.get().await?;
        let status = i32::from(record.status_code);
        client
            .execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at, claim_token)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (scope_key) DO NOTHING",
                &[
                    &record.scope_key,
                    &record.request_hash,
                    &status,
                    &record.response_body,
                    &record.created_at,
                    &record.claim_token,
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
    ) -> StorageResult<IdempotencyClaim> {
        let now_str = now_unix.to_string();
        let claim_token = Self::generate_id()?;
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        let inserted = tx
            .execute(
                "INSERT INTO idempotency_keys (scope_key, request_hash, status_code, response_body, created_at, claim_token)
                 VALUES ($1, $2, 0, '', $3, $4)
                 ON CONFLICT (scope_key) DO NOTHING",
                &[&scope_key, &request_hash, &now_str, &claim_token],
            )
            .await?;
        if inserted == 1 {
            tx.commit().await?;
            return Ok(IdempotencyClaim::Acquired { claim_token });
        }
        let row = tx
            .query_one(
                "SELECT scope_key, request_hash, status_code, response_body, created_at, claim_token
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
            claim_token: row.get(5),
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
                    "UPDATE idempotency_keys
                     SET created_at = $2, claim_token = $3
                     WHERE scope_key = $1 AND status_code = 0",
                    &[&scope_key, &now_str, &claim_token],
                )
                .await?;
                tx.commit().await?;
                return Ok(IdempotencyClaim::Acquired { claim_token });
            }
            return Ok(IdempotencyClaim::InProgress);
        }
        Ok(IdempotencyClaim::Replay(existing))
    }

    async fn release_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
    ) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute(
                "DELETE FROM idempotency_keys
                 WHERE scope_key = $1 AND status_code = 0 AND claim_token = $2",
                &[&scope_key, &claim_token],
            )
            .await?;
        Ok(())
    }

    async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
        status_code: u16,
        response_body: &str,
    ) -> StorageResult<()> {
        let client = self.pool.get().await?;
        let status = i32::from(status_code);
        client
            .execute(
                "UPDATE idempotency_keys
                 SET status_code = $2, response_body = $3
                 WHERE scope_key = $1 AND claim_token = $4",
                &[&scope_key, &status, &response_body, &claim_token],
            )
            .await?;
        Ok(())
    }

    async fn purge_expired_idempotency_keys(
        &self,
        created_before_unix: i64,
    ) -> StorageResult<usize> {
        let client = self.pool.get().await?;
        let deleted = client
            .execute(
                "DELETE FROM idempotency_keys
                 WHERE created_at ~ '^-?[0-9]+$' AND created_at::BIGINT < $1",
                &[&created_before_unix],
            )
            .await?;
        Ok(usize::try_from(deleted).unwrap_or(usize::MAX))
    }
}
