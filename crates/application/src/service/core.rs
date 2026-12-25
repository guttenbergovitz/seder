//! Construction, storage and media wiring for `ContentService`.

use crate::{
    ApplicationError, Arc, ContentService, MediaStore, Registry, Repository, StorageError,
};

impl ContentService {
    /// Queues the webhook deliveries for a lifecycle event. A failure to queue is
    /// logged, not returned: the change it reports has already been committed.
    ///
    /// Webhook receivers are treated as public consumers: the payload leaves out the
    /// fields the type hides from anonymous readers (`hidden_from_public`).
    /// The webhook rows for `event` on `record`, built from the public view of the
    /// record. The caller stores them in the same transaction as the change, so a
    /// change that is refused queues nothing and a stored change is never unannounced.
    pub(crate) fn outbox(
        &self,
        event: schema::WebhookEvent,
        record: &storage::Record,
    ) -> Result<Vec<storage::WebhookDelivery>, ApplicationError> {
        if self.registry.webhooks.is_empty() {
            return Ok(Vec::new());
        }
        let payload_record = self.public_record_view(record.clone());
        crate::webhooks::deliveries(&self.registry.webhooks, event, &payload_record)
            .map_err(|error| ApplicationError::Storage(StorageError::from(error)))
    }

    /// The deliveries for a translation event: the record's identity with the locale, and the
    /// translation's own fields as `data`.
    pub(crate) fn translation_outbox(
        &self,
        event: schema::WebhookEvent,
        record: &storage::Record,
        locale: &str,
        data: &serde_json::Value,
    ) -> Result<Vec<storage::WebhookDelivery>, ApplicationError> {
        if self.registry.webhooks.is_empty() {
            return Ok(Vec::new());
        }
        let view = storage::Record {
            data: data.clone(),
            locale: Some(locale.to_owned()),
            ..record.clone()
        };
        self.outbox(event, &view)
    }

    /// Starts the background worker that delivers queued webhooks and retries failed
    /// attempts. Call once at startup. Deliveries left over from a previous run resume.
    pub fn spawn_webhook_worker(&self) {
        let purge_repository = std::sync::Arc::clone(&self.repository);
        tokio::spawn(async move {
            loop {
                let cutoff = crate::webhooks::unix_now() - crate::webhooks::DELIVERY_RETENTION_SECS;
                if let Err(error) = purge_repository.purge_webhook_deliveries(cutoff).await {
                    tracing::error!(error = %error, "Webhook delivery retention purge failed");
                }
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
        let repository = std::sync::Arc::clone(&self.repository);
        tokio::spawn(async move {
            loop {
                match crate::webhooks::process_due(repository.as_ref(), 20).await {
                    Ok(0) | Err(_) => tokio::time::sleep(std::time::Duration::from_secs(2)).await,
                    Ok(_) => {}
                }
            }
        });
    }

    /// Creates a service over a schema registry and a repository.
    pub fn new(registry: Arc<Registry>, repository: Arc<dyn Repository>) -> Self {
        Self {
            registry,
            repository,
            media: None,
            change_notifier: Arc::new(std::sync::OnceLock::new()),
        }
    }

    /// Sets the publication-change listener once, at startup.
    pub fn set_change_notifier(&self, notify: impl Fn(String) + Send + Sync + 'static) {
        let _ = self.change_notifier.set(Arc::new(notify));
    }

    pub(crate) fn notify_change(&self, reason: String) {
        if let Some(notify) = self.change_notifier.get() {
            notify(reason);
        }
    }

    /// Rebuilds the content service for a new registry over the same stores.
    #[must_use]
    pub fn with_registry(&self, registry: Arc<Registry>) -> Self {
        Self {
            registry,
            repository: Arc::clone(&self.repository),
            media: self.media.clone(),
            change_notifier: Arc::clone(&self.change_notifier),
        }
    }

    /// Enables uploads and original delivery from local storage.
    #[must_use]
    pub fn with_media_store(mut self, store: MediaStore) -> Self {
        self.media = Some(store);
        self
    }

    #[cfg(test)]
    pub(crate) fn repository(&self) -> &Arc<dyn Repository> {
        &self.repository
    }

    /// The configured media store, if any.
    #[must_use]
    pub fn media_store(&self) -> Option<&MediaStore> {
        self.media.as_ref()
    }
}
