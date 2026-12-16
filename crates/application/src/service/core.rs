//! Construction, storage and media wiring for `ContentService`.

use crate::*;

impl ContentService {
    pub fn new(registry: Arc<Registry>, repository: Arc<dyn Repository>) -> Self {
        Self {
            registry,
            repository,
            media: None,
        }
    }

    /// Rebuilds the content service for a new registry over the same stores.
    pub fn with_registry(&self, registry: Arc<Registry>) -> Self {
        Self {
            registry,
            repository: self.repository.clone(),
            media: self.media.clone(),
        }
    }

    /// Enables uploads and original delivery from local storage.
    pub fn with_media_store(mut self, store: MediaStore) -> Self {
        self.media = Some(store);
        self
    }

    pub fn repository(&self) -> &Arc<dyn Repository> {
        &self.repository
    }

    pub fn media_store(&self) -> Option<&MediaStore> {
        self.media.as_ref()
    }
}
