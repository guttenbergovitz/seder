//! Publication, unpublication, scheduling and discard.

use crate::{
    record_references, record_write_error, ApplicationError, AuditEvent, ContentService, HashMap,
    Publication, PublicationStatus, PublishRecordCommand, Record, ScheduleChange, SearchScope,
};

impl ContentService {
    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish(&self, id: &str) -> Result<bool, ApplicationError> {
        self.publish_inner(id, None, None, None).await
    }

    /// Publishes the record and persists `audit` in the same storage transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish_audited(
        &self,
        id: &str,
        audit: &AuditEvent,
    ) -> Result<bool, ApplicationError> {
        self.publish_inner(id, None, Some(audit), None).await
    }

    /// Publishes the record and persists `audit` and optional `idempotency` completion
    /// in the same storage transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish_audited_idempotent(
        &self,
        id: &str,
        audit: &AuditEvent,
        idempotency: Option<&storage::IdempotencyComplete>,
    ) -> Result<bool, ApplicationError> {
        self.publish_inner(id, None, Some(audit), idempotency).await
    }

    /// Publishes the draft only if it is still at `expected_revision`. A client that
    /// read revision N and asks to publish N cannot publish text saved after that read.
    ///
    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish_expected(
        &self,
        id: &str,
        expected_revision: i64,
    ) -> Result<bool, ApplicationError> {
        self.publish_inner(id, Some(expected_revision), None, None)
            .await
    }

    /// Same as [`ContentService::publish_expected`], persisting `audit` in the same
    /// storage transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish_expected_audited(
        &self,
        id: &str,
        expected_revision: i64,
        audit: &AuditEvent,
    ) -> Result<bool, ApplicationError> {
        self.publish_inner(id, Some(expected_revision), Some(audit), None)
            .await
    }

    /// Same as [`ContentService::publish_expected_audited`], also completing `idempotency`
    /// in the same storage transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish_expected_audited_idempotent(
        &self,
        id: &str,
        expected_revision: i64,
        audit: &AuditEvent,
        idempotency: Option<&storage::IdempotencyComplete>,
    ) -> Result<bool, ApplicationError> {
        self.publish_inner(id, Some(expected_revision), Some(audit), idempotency)
            .await
    }

    async fn publish_inner(
        &self,
        id: &str,
        expected_revision: Option<i64>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&storage::IdempotencyComplete>,
    ) -> Result<bool, ApplicationError> {
        let Some(record) = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
        else {
            return Ok(false);
        };
        if let Some(expected) = expected_revision {
            if record.revision != expected {
                return Err(ApplicationError::PublicationConflict);
            }
        }
        self.publish_snapshot_inner(&record, audit, idempotency)
            .await?;
        Ok(true)
    }

    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish_snapshot(&self, record: &Record) -> Result<(), ApplicationError> {
        self.publish_snapshot_inner(record, None, None).await
    }

    /// Publishes `record` and persists `audit` in the same storage transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record is not publishable (schema, references or a missing approval), if it changed concurrently, or if the repository fails.
    pub async fn publish_snapshot_audited(
        &self,
        record: &Record,
        audit: &AuditEvent,
    ) -> Result<(), ApplicationError> {
        self.publish_snapshot_inner(record, Some(audit), None).await
    }

    async fn publish_snapshot_inner(
        &self,
        record: &Record,
        audit: Option<&AuditEvent>,
        idempotency: Option<&storage::IdempotencyComplete>,
    ) -> Result<(), ApplicationError> {
        self.ensure_publishable(record).await?;
        let references = self.validate_shape(&record.record_type, &record.data)?;
        self.check_slug_uniqueness(
            &record.record_type,
            &record.data,
            record.locale.as_deref(),
            Some(&record.id),
        )
        .await?;
        let outbox = self.outbox(schema::WebhookEvent::RecordPublished, record)?;
        let require_approval = self.requires_review(&record.record_type);
        if self
            .repository
            .publish_record(PublishRecordCommand {
                id: &record.id,
                expected_revision: Some(record.revision),
                references,
                claims: Some(self.slug_claims(
                    &record.record_type,
                    &record.data,
                    storage::ClaimScope::Record,
                    storage::ClaimSource::Published,
                    record.locale.as_deref(),
                )),
                outbox,
                require_approval,
                audit,
                idempotency,
            })
            .await
            .map_err(record_write_error)?
        {
            self.index_record(record, SearchScope::Published).await;
            self.index_record(record, SearchScope::Draft).await;
            self.notify_change(format!(
                "content({}): publish {}",
                record.record_type, record.id
            ));
            Ok(())
        } else if require_approval {
            Err(ApplicationError::ReviewRequired)
        } else {
            Err(ApplicationError::PublicationConflict)
        }
    }

    /// Withdraws the record from the public API and keeps its draft.
    // ponytail: published hosts that embed an unpublished component omit it;
    // a guard like ADR 0040's deletion check is the upgrade if that matters.
    /// # Errors
    ///
    /// Fails if the record changed concurrently, cannot be withdrawn, or the repository fails.
    pub async fn unpublish(&self, id: &str) -> Result<bool, ApplicationError> {
        self.unpublish_inner(id, None, None).await
    }

    /// Same as [`ContentService::unpublish`], persisting `audit` in the same storage
    /// transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record changed concurrently, cannot be withdrawn, or the repository fails.
    pub async fn unpublish_audited(
        &self,
        id: &str,
        audit: &AuditEvent,
    ) -> Result<bool, ApplicationError> {
        self.unpublish_inner(id, Some(audit), None).await
    }

    /// Same as [`ContentService::unpublish_audited`], also completing `idempotency` in the
    /// same storage transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record changed concurrently, cannot be withdrawn, or the repository fails.
    pub async fn unpublish_audited_idempotent(
        &self,
        id: &str,
        audit: &AuditEvent,
        idempotency: Option<&storage::IdempotencyComplete>,
    ) -> Result<bool, ApplicationError> {
        self.unpublish_inner(id, Some(audit), idempotency).await
    }

    async fn unpublish_inner(
        &self,
        id: &str,
        audit: Option<&AuditEvent>,
        idempotency: Option<&storage::IdempotencyComplete>,
    ) -> Result<bool, ApplicationError> {
        // The event carries the revision being withdrawn. A failed read fails the withdrawal.
        let record_snapshot = self
            .repository
            .read_published(id)
            .await
            .map_err(ApplicationError::Storage)?;
        if record_snapshot.is_none() && idempotency.is_none() {
            return Ok(false);
        }
        let outbox = match &record_snapshot {
            Some(record) => self.outbox(schema::WebhookEvent::RecordUnpublished, record)?,
            None => Vec::new(),
        };
        let unpublished = self
            .repository
            .unpublish_with_outbox_audited(id, outbox, audit, idempotency)
            .await
            .map_err(record_write_error)?;
        if unpublished {
            // All published rows of the record: the base and its translations.
            let _ = self
                .repository
                .delete_search_document(id, Some(SearchScope::Published), None)
                .await;
            if let Some(record) = record_snapshot {
                self.notify_change(format!("content({}): unpublish {}", record.record_type, id));
            }
        }
        Ok(unpublished)
    }

    /// Restores the draft to the published revision.
    ///
    /// # Errors
    ///
    /// Fails if the record cannot be discarded to its published snapshot or the repository fails.
    pub async fn discard_changes(&self, id: &str) -> Result<bool, ApplicationError> {
        let Some(published) = self.public_record(id).await? else {
            return Ok(false);
        };
        let references = record_references(&self.registry, &published.record_type, &published.data)
            .into_iter()
            .filter(|reference| !reference.filter.is_empty())
            .collect();
        let discarded = self
            .repository
            .discard_checked(id, Some(published.revision), references)
            .await
            .map_err(record_write_error)?;
        if discarded {
            self.index_record(&published, SearchScope::Draft).await;
        }
        Ok(discarded)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn publication(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, Publication>, ApplicationError> {
        self.repository
            .publication(ids)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Fails if the times are invalid, the record does not exist, is not publishable, changed concurrently or the repository fails.
    pub async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        now: i64,
    ) -> Result<(), ApplicationError> {
        if [change.publish_at, change.unpublish_at]
            .into_iter()
            .flatten()
            .any(|time| time <= now)
        {
            return Err(ApplicationError::InvalidSchedule(
                "Enter a future time in UTC.",
            ));
        }
        if change
            .publish_at
            .zip(change.unpublish_at)
            .is_some_and(|(publish, expire)| expire <= publish)
        {
            return Err(ApplicationError::InvalidSchedule(
                "Expiry must be later than publication.",
            ));
        }
        let current = self
            .preview(id)
            .await?
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        let publication = self
            .publication(std::slice::from_ref(&current.id))
            .await?
            .remove(id)
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        if current.revision != change.revision || publication.schedule.version != change.version {
            return Err(ApplicationError::ScheduleConflict);
        }
        if change.publish_at.is_none()
            && change.unpublish_at.is_some()
            && publication.status == PublicationStatus::Draft
        {
            return Err(ApplicationError::InvalidSchedule(
                "Schedule publication before setting an expiry for a draft.",
            ));
        }
        let references = if change.publish_at.is_some() {
            self.ensure_publishable(&current).await?;
            self.validate_shape(&current.record_type, &current.data)?
        } else {
            Vec::new()
        };
        if self
            .repository
            .change_schedule(id, change, references)
            .await
            .map_err(record_write_error)?
        {
            Ok(())
        } else {
            Err(ApplicationError::ScheduleConflict)
        }
    }

    /// Checks a scheduled publish when it is due, not only when it was set. The
    /// scheduled revision must still be approved (if the type has a workflow), and its
    /// slugs must still be free. Returns the references and slug claims to write.
    async fn prepare_scheduled_publish(
        &self,
        action: &storage::DuePublication,
    ) -> Result<
        (
            Vec<storage::RelationReference>,
            Option<Vec<storage::SlugClaim>>,
        ),
        ApplicationError,
    > {
        let data = action
            .data
            .as_ref()
            .ok_or(ApplicationError::InvalidSchedule(
                "The scheduled revision is unavailable.",
            ))?;
        let record = self
            .repository
            .read(&action.id)
            .await
            .map_err(ApplicationError::Storage)?
            .ok_or(ApplicationError::InvalidSchedule(
                "The record is no longer active.",
            ))?;
        if self.requires_review(&action.record_type) {
            let approved = self
                .repository
                .review_state(&action.id)
                .await
                .map_err(ApplicationError::Storage)?
                .is_some_and(|review| {
                    review.status == storage::ReviewStatus::Approved
                        && Some(review.revision) == action.revision
                });
            if !approved {
                return Err(ApplicationError::ReviewRequired);
            }
        }
        self.check_slug_uniqueness(
            &action.record_type,
            data,
            record.locale.as_deref(),
            Some(&action.id),
        )
        .await?;
        let references = self.validate_shape(&action.record_type, data)?;
        let claims = self.slug_claims(
            &action.record_type,
            data,
            storage::ClaimScope::Record,
            storage::ClaimSource::Published,
            record.locale.as_deref(),
        );
        Ok((references, Some(claims)))
    }

    /// # Errors
    ///
    /// Fails if the due actions cannot be read or one fails for a reason other than being refused.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub async fn apply_due_schedules(&self, now: i64) -> Result<(), ApplicationError> {
        const BATCH: i64 = 50;
        let mut first_transient_error: Option<ApplicationError> = None;
        loop {
            let due = self
                .repository
                .due_publications(now, BATCH)
                .await
                .map_err(ApplicationError::Storage)?;
            let full = usize::try_from(BATCH).is_ok_and(|batch| due.len() == batch);
            let mut progressed = 0usize;
            for action in due {
                let prepared = if action.expires {
                    Ok((Vec::new(), None))
                } else {
                    self.prepare_scheduled_publish(&action).await
                };
                // The deliveries are stored with the change, so they are built first: a
                // failure to build them fails this action instead of losing the event.
                let outbox = if self.registry.webhooks.is_empty() {
                    Ok(Vec::new())
                } else {
                    let event = if action.expires {
                        schema::WebhookEvent::RecordUnpublished
                    } else {
                        schema::WebhookEvent::RecordPublished
                    };
                    // An expiry withdraws the published revision; a scheduled publish sends the
                    // exact scheduled revision (`action.revision` / `action.data`), never a newer
                    // unpublished draft saved after the schedule was created.
                    let snapshot = if action.expires {
                        self.repository.read_published(&action.id).await
                    } else {
                        match self.repository.read(&action.id).await {
                            Ok(Some(mut record)) => {
                                if let (Some(rev), Some(data)) =
                                    (action.revision, action.data.as_ref())
                                {
                                    record.revision = rev;
                                    record.data = data.clone();
                                    Ok(Some(record))
                                } else {
                                    Ok(None)
                                }
                            }
                            other => other,
                        }
                    };
                    match snapshot.map_err(ApplicationError::Storage) {
                        Ok(Some(before)) => self.outbox(event, &before),
                        Ok(None) => Ok(Vec::new()),
                        Err(error) => Err(error),
                    }
                };
                let result = match (prepared, outbox) {
                    (Ok((references, claims)), Ok(outbox)) => {
                        let require_approval =
                            !action.expires && self.requires_review(&action.record_type);
                        self.repository
                            .apply_due_publication(
                                &action,
                                now,
                                references,
                                claims,
                                outbox,
                                require_approval,
                            )
                            .await
                            .map_err(record_write_error)
                            .and_then(|applied| {
                                if applied || !require_approval {
                                    Ok(applied)
                                } else {
                                    Err(ApplicationError::ReviewRequired)
                                }
                            })
                    }
                    (Err(error), _) | (_, Err(error)) => Err(error),
                };
                let message = match result {
                    // Superseded by a newer schedule or change: nothing applied, nothing to index.
                    Ok(false) => continue,
                    Ok(true) => {
                        progressed += 1;
                        // Search and the mirror follow scheduled changes like any other: the
                        // published index must reflect the exact published snapshot (never a
                        // newer draft saved after scheduling), and the mirror must notice.
                        if let Ok(Some(draft)) = self.repository.read(&action.id).await {
                            if action.expires {
                                // All published rows of the record: the base and its translations.
                                let _ = self
                                    .repository
                                    .delete_search_document(
                                        &draft.id,
                                        Some(SearchScope::Published),
                                        None,
                                    )
                                    .await;
                            } else {
                                if let Ok(Some(published)) =
                                    self.repository.read_published(&action.id).await
                                {
                                    self.index_record(&published, SearchScope::Published).await;
                                }
                                self.index_record(&draft, SearchScope::Draft).await;
                            }
                            let verb = if action.expires { "expire" } else { "publish" };
                            crate::observability::record_scheduled_publication(if action.expires {
                                crate::observability::ScheduledPublicationOutcome::Expired
                            } else {
                                crate::observability::ScheduledPublicationOutcome::Published
                            });
                            tracing::info!(
                                record_type = %draft.record_type,
                                record_id = %draft.id,
                                action = verb,
                                "Applied due scheduled publication action"
                            );
                            self.notify_change(format!(
                                "content({}): scheduled {verb} {}",
                                draft.record_type, draft.id
                            ));
                        }
                        continue;
                    }
                    Err(ApplicationError::Validation(errors)) => errors
                        .into_iter()
                        .map(|error| format!("{}: {}", error.path, error.message))
                        .collect::<Vec<_>>()
                        .join("; "),
                    Err(ApplicationError::InvalidRelation(message)) => message,
                    Err(ApplicationError::InvalidSchedule(message)) => message.to_string(),
                    Err(ApplicationError::ReviewRequired) => {
                        "The scheduled revision is not approved.".to_owned()
                    }
                    // Isolate transient/unexpected per-item errors so healthy due records in the
                    // same batch still publish instead of being starved behind one failing item.
                    Err(error) => {
                        crate::observability::record_scheduled_publication(
                            crate::observability::ScheduledPublicationOutcome::Error,
                        );
                        tracing::error!(
                            record_type = %action.record_type,
                            record_id = %action.id,
                            error = %error,
                            "Scheduled publication failed transiently"
                        );
                        if first_transient_error.is_none() {
                            first_transient_error = Some(error);
                        }
                        continue;
                    }
                };
                if let Err(error) = self
                    .repository
                    .fail_due_publication(&action, &message)
                    .await
                {
                    crate::observability::record_scheduled_publication(
                        crate::observability::ScheduledPublicationOutcome::Error,
                    );
                    tracing::error!(
                        record_type = %action.record_type,
                        record_id = %action.id,
                        error = %error,
                        "Failed to record schedule rejection"
                    );
                    if first_transient_error.is_none() {
                        first_transient_error = Some(ApplicationError::Storage(error));
                    }
                    continue;
                }
                progressed += 1;
                crate::observability::record_scheduled_publication(
                    crate::observability::ScheduledPublicationOutcome::Rejected,
                );
                tracing::warn!(
                    record_type = %action.record_type,
                    record_id = %action.id,
                    reason = %message,
                    "Scheduled publication rejected"
                );
                if let Ok(event) = self.build_audit_event(
                    None,
                    "scheduler",
                    "scheduled.rejected",
                    &action.record_type,
                    &action.id,
                    serde_json::json!({
                        "revision": action.revision,
                        "reason": message,
                    }),
                ) {
                    if let Err(error) = self.repository.append_audit_event(&event).await {
                        tracing::error!(
                            record_type = %action.record_type,
                            record_id = %action.id,
                            error = %error,
                            "Failed to audit schedule rejection"
                        );
                    }
                }
            }
            if !full || progressed == 0 {
                return match first_transient_error {
                    Some(error) => Err(error),
                    None => Ok(()),
                };
            }
        }
    }
}
