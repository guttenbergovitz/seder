//! Soft delete, restore and purge of records (ADR 0083).

use crate::{
    record_references, record_write_error, ApplicationError, Arc, AuditEvent, ContentService,
    MediaKind, Record, SearchScope, StorageError, MEDIA_TYPE,
};

impl ContentService {
    /// Moves a record to the Trash (ADR 0083). The record is unpublished, its
    /// schedule is cancelled and it disappears from every active read path
    /// until it is restored or permanently purged.
    ///
    /// # Errors
    ///
    /// Fails if the record is still referenced, changed concurrently, or the repository fails.
    pub async fn delete_draft(&self, id: &str) -> Result<bool, ApplicationError> {
        self.delete_draft_by(id, None).await
    }

    /// # Errors
    ///
    /// Fails if the record is still referenced, changed concurrently, or the repository fails.
    pub async fn delete_draft_by(
        &self,
        id: &str,
        deleted_by: Option<&str>,
    ) -> Result<bool, ApplicationError> {
        self.delete_draft_inner(id, deleted_by, None).await
    }

    /// Moves a record to the Trash and persists `audit` in the same storage transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record is still referenced, changed concurrently, or the repository fails.
    pub async fn delete_draft_audited(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        audit: &AuditEvent,
    ) -> Result<bool, ApplicationError> {
        self.delete_draft_inner(id, deleted_by, Some(audit)).await
    }

    async fn delete_draft_inner(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        audit: Option<&AuditEvent>,
    ) -> Result<bool, ApplicationError> {
        let outbox = if self.registry.webhooks.is_empty() {
            Vec::new()
        } else {
            // A trash withdraws the published revision, so the event carries that when there is one.
            let snapshot = match self.public_record(id).await? {
                Some(published) => Some(published),
                None => self.preview(id).await?,
            };
            match snapshot {
                Some(record) => self.outbox(schema::WebhookEvent::RecordDeleted, &record)?,
                None => Vec::new(),
            }
        };
        let trashed = self.trash_record(id, deleted_by, outbox, audit).await?;
        if trashed {
            let _ = self.repository.delete_search_document(id, None, None).await;
        }
        Ok(trashed)
    }

    /// Lists trashed records, most recently deleted first.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_trash(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<storage::TrashedRecord>, ApplicationError> {
        self.repository
            .list_trashed(record_type, limit, offset)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn read_trashed(
        &self,
        id: &str,
    ) -> Result<Option<storage::TrashedRecord>, ApplicationError> {
        self.repository
            .read_trashed(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Returns a trashed record to the active set as an unpublished draft.
    /// Restoring re-validates slug uniqueness and relation targets, so a slug
    /// or target taken in the meantime is reported instead of overwritten.
    ///
    /// # Errors
    ///
    /// Fails if a relation or slug is no longer valid, or the repository fails.
    pub async fn restore_record(&self, id: &str) -> Result<Option<Record>, ApplicationError> {
        let Some(trashed) = self.read_trashed(id).await? else {
            return Ok(None);
        };
        let record = trashed.record;
        let references = self.validate_shape(&record.record_type, &record.data)?;
        self.check_slug_uniqueness(
            &record.record_type,
            &record.data,
            record.locale.as_deref(),
            Some(&record.id),
        )
        .await?;
        let restored = self
            .repository
            .restore_checked(
                id,
                references,
                self.registry.singletons.contains_key(&record.record_type),
                Some(self.slug_claims(
                    &record.record_type,
                    &record.data,
                    storage::ClaimScope::Record,
                    storage::ClaimSource::Draft,
                    record.locale.as_deref(),
                )),
            )
            .await
            .map_err(record_write_error)?;
        if restored {
            self.index_record(&record, SearchScope::Draft).await;
            Ok(Some(record))
        } else {
            Ok(None)
        }
    }

    /// Permanently removes a trashed record, its revisions, translations and,
    /// for media items, the stored original and every derived variant.
    ///
    /// # Errors
    ///
    /// Fails if the record is still referenced, or removing its files or rows fails.
    pub async fn purge_record(&self, id: &str) -> Result<bool, ApplicationError> {
        let media = match (&self.media, self.read_trashed(id).await?) {
            (Some(_), Some(trashed)) if trashed.record.record_type == MEDIA_TYPE => {
                trashed.record.data["mime"]
                    .as_str()
                    .and_then(MediaKind::from_mime)
                    .map(|kind| (kind, trashed.record.data))
            }
            _ => None,
        };
        // Replacements are named by checksum, and only the history lists the earlier ones.
        // Read it now: purging the record removes it.
        let mut checksums: Vec<String> = Vec::new();
        if let Some((_, data)) = &media {
            checksums = self
                .list_revisions(id)
                .await?
                .iter()
                .map(|revision| &revision.data)
                .chain([data])
                .filter_map(|data| data["sha256"].as_str().map(str::to_string))
                .collect();
            checksums.sort_unstable();
            checksums.dedup();
        }
        let media_kind = media.map(|(kind, _)| kind);
        // The stored original goes first. If S3 refuses the delete, the error is returned and
        // the record stays in the trash, so the purge can be retried.
        if let (Some(store), Some(kind)) = (&self.media, media_kind) {
            store
                .remove(id, kind, &checksums)
                .await
                .map_err(|error| ApplicationError::Storage(StorageError::from(error)))?;
        }
        let purged = self
            .repository
            .purge_trashed(id)
            .await
            .map_err(ApplicationError::Storage)?;
        if purged {
            let _ = self.repository.delete_search_document(id, None, None).await;
        }
        if let (true, Some(store), Some(kind)) = (purged, &self.media, media_kind) {
            if let Err(error) = store.purge(id, kind, &checksums).await {
                tracing::warn!(media_id = %id, error = %error, "Failed to purge media variants");
            }
        }
        Ok(purged)
    }

    /// Permanently removes trashed records deleted at least `retention_days`
    /// before `now` (Unix seconds) and reports how many were purged.
    ///
    /// # Errors
    ///
    /// Fails if the record is still referenced, or removing its files or rows fails.
    pub async fn purge_expired_trash(
        &self,
        now: i64,
        retention_days: u64,
    ) -> Result<usize, ApplicationError> {
        const PAGE: usize = 200;
        let cutoff = now.saturating_sub(
            i64::try_from(retention_days.saturating_mul(86_400)).unwrap_or(i64::MAX),
        );
        let mut expired = Vec::new();
        let mut offset = 0;
        loop {
            let page = self.list_trash(None, PAGE, offset).await?;
            let count = page.len();
            expired.extend(
                page.into_iter()
                    .filter(|item| {
                        item.deleted_at
                            .parse::<i64>()
                            .is_ok_and(|deleted_at| deleted_at <= cutoff)
                    })
                    .map(|item| item.record.id),
            );
            if count < PAGE {
                break;
            }
            offset += PAGE;
        }
        let mut purged = 0;
        for id in expired {
            if self.purge_record(&id).await? {
                purged += 1;
            }
        }
        Ok(purged)
    }

    pub(crate) async fn trash_record(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        outbox: Vec<storage::WebhookDelivery>,
        audit: Option<&AuditEvent>,
    ) -> Result<bool, ApplicationError> {
        let target_id = id.to_string();
        let registry = Arc::clone(&self.registry);
        self.repository
            .trash_checked_audited(
                id,
                deleted_by,
                Some(Box::new(move |target_type, source_type, data| {
                    record_references(&registry, source_type, data)
                        .into_iter()
                        .find(|reference| {
                            reference.target_type == target_type && reference.target_id == target_id
                        })
                        .map(|reference| reference.path)
                })),
                outbox,
                audit,
            )
            .await
            .map_err(record_write_error)
    }
}
