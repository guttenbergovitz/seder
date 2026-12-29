//! Domain-scoped workspace helpers on `ContentService` (`seder-4os.11`).
//!
//! Exposes narrow capabilities (identity store, AI/MCP metadata settings, REST idempotency,
//! translation reads, content-sync bundle apply) so `crates/api` never reaches for the raw
//! `Repository` facade.

use crate::{ApplicationError, ContentService, RecordTranslation, SearchScope};

impl ContentService {
    /// Narrow access to persisted user accounts, sessions, tokens, OIDC links, TOTP, and
    /// password resets without exposing content mutation storage primitives.
    #[must_use]
    pub fn identity(&self) -> &dyn storage::IdentityRepository {
        self.repository.as_ref()
    }

    /// Reads the active AI assistant settings (environment overrides take precedence over DB).
    pub async fn ai_settings(&self) -> (crate::ai::AiSettings, bool) {
        crate::ai::current_settings(self.repository.as_ref()).await
    }

    /// Persists operator-configured AI assistant settings.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn save_ai_settings(
        &self,
        settings: &crate::ai::AiSettings,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        crate::ai::save_settings(self.repository.as_ref(), settings).await
    }

    /// Reads a workspace metadata entry by key (e.g. MCP mode).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn metadata(&self, key: &str) -> Result<Option<String>, ApplicationError> {
        self.repository
            .get_metadata(key)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Persists a workspace metadata entry by key.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn set_metadata(&self, key: &str, value: &str) -> Result<(), ApplicationError> {
        self.repository
            .set_metadata(key, value)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Atomically claims a REST idempotency key before executing a mutation.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn claim_idempotency_key(
        &self,
        scope_key: &str,
        request_hash: &str,
        now_unix: i64,
    ) -> Result<storage::IdempotencyClaim, ApplicationError> {
        self.repository
            .claim_idempotency_key(scope_key, request_hash, now_unix)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Releases an uncommitted in-progress idempotency claim when a mutation fails.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn release_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
    ) -> Result<(), ApplicationError> {
        self.repository
            .release_idempotency_key(scope_key, claim_token)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Upgrades a committed idempotency key with the final rendered HTTP response envelope.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
        status_code: u16,
        response_body: &str,
    ) -> Result<(), ApplicationError> {
        self.repository
            .complete_idempotency_key(scope_key, claim_token, status_code, response_body)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Purges completed idempotency keys older than `older_than_unix`.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn purge_expired_idempotency_keys(
        &self,
        older_than_unix: i64,
    ) -> Result<usize, ApplicationError> {
        self.repository
            .purge_expired_idempotency_keys(older_than_unix)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Purges expired browser sessions (`expires_at <= expires_before`).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn purge_expired_sessions(
        &self,
        expires_before: i64,
    ) -> Result<usize, ApplicationError> {
        self.repository
            .purge_expired_sessions(expires_before)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Purges API tokens that were revoked or expired before `ended_before` (active tokens are
    /// untouched).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn purge_ended_api_tokens(
        &self,
        ended_before: i64,
    ) -> Result<usize, ApplicationError> {
        self.repository
            .purge_ended_api_tokens(ended_before)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Purges audit events older than `before_unix`.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn purge_audit_events(&self, before_unix: i64) -> Result<usize, ApplicationError> {
        self.repository
            .purge_audit_events(before_unix)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Fetches a single translation row for `(record_id, locale)`.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> Result<Option<RecordTranslation>, ApplicationError> {
        self.repository
            .get_translation(record_id, locale)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Lists every persisted translation row for `record_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_translations(
        &self,
        record_id: &str,
    ) -> Result<Vec<RecordTranslation>, ApplicationError> {
        self.repository
            .list_translations(record_id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Deletes full-text search index rows for `record_id` (used after bundle prunes).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn delete_search_document(
        &self,
        record_id: &str,
        scope: Option<SearchScope>,
        locale: Option<&str>,
    ) -> Result<(), ApplicationError> {
        self.repository
            .delete_search_document(record_id, scope, locale)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Applies a validated content import bundle atomically in a single transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn apply_content_bundle(
        &self,
        records: &[storage::ImportBundleRecord],
        prune_ids: &[String],
    ) -> Result<storage::ImportBundleOutcome, ApplicationError> {
        self.repository
            .apply_content_bundle(records, prune_ids)
            .await
            .map_err(ApplicationError::Storage)
    }
}
