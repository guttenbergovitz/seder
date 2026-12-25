//! Audit trail and form submission persistence.

use crate::{
    publication_clock, ApplicationError, AuditEvent, ContentService, FormSubmission, StorageError,
    Value,
};
use std::fmt::Write as _;

impl ContentService {
    /// Builds an [`AuditEvent`] with a fresh collision-resistant ID suitable for passing
    /// into a transactional `*_audited` mutation.
    ///
    /// # Errors
    ///
    /// Fails if secure random bytes cannot be obtained.
    pub fn build_audit_event(
        &self,
        actor_id: Option<&str>,
        actor_username: &str,
        action: &str,
        resource_type: &str,
        resource_id: &str,
        details: Value,
    ) -> Result<AuditEvent, ApplicationError> {
        // The suffix is random, so two processes or a restart cannot reuse an ID.
        let mut random = [0_u8; 8];
        getrandom::fill(&mut random).map_err(|error| {
            ApplicationError::Storage(StorageError::from(format!(
                "failed to generate audit event ID: {error}"
            )))
        })?;
        let now = publication_clock().unwrap_or(0);
        let suffix = random.iter().fold(String::new(), |mut suffix, byte| {
            let _ = write!(suffix, "{byte:02x}");
            suffix
        });
        let id = format!("{now:010}-{suffix}");
        Ok(AuditEvent {
            id,
            timestamp: now.to_string(),
            actor_id: actor_id.map(str::to_owned),
            actor_username: actor_username.to_owned(),
            action: action.to_owned(),
            resource_type: resource_type.to_owned(),
            resource_id: resource_id.to_owned(),
            details,
        })
    }

    /// Appends an audit event best-effort (ADR 0072). Core content mutations use the
    /// transactional `*_audited` service methods instead so an audit failure rolls back
    /// the write.
    pub async fn record_audit(
        &self,
        actor_id: Option<&str>,
        actor_username: &str,
        action: &str,
        resource_type: &str,
        resource_id: &str,
        details: Value,
    ) {
        let event = match self.build_audit_event(
            actor_id,
            actor_username,
            action,
            resource_type,
            resource_id,
            details,
        ) {
            Ok(event) => event,
            Err(error) => {
                tracing::warn!(error = %error, "Audit event could not be built");
                return;
            }
        };
        if let Err(error) = self.repository.append_audit_event(&event).await {
            tracing::warn!(event_id = %event.id, error = %error, "Audit event could not be recorded");
        }
    }

    /// Lists recent audit events in reverse chronological order.
    /// Most recent webhook and form-notification deliveries, newest first, for the
    /// administrator's delivery history (ADR 0091).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_webhook_deliveries(
        &self,
        limit: i64,
    ) -> Result<Vec<storage::WebhookDelivery>, ApplicationError> {
        self.repository
            .recent_webhook_deliveries(limit)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AuditEvent>, ApplicationError> {
        self.repository
            .list_audit_events(limit, offset)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Stores a submission and the deliveries it queues (endpoint, notification email)
    /// in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn create_form_submission(
        &self,
        submission: &FormSubmission,
        outbox: Vec<storage::WebhookDelivery>,
    ) -> Result<(), ApplicationError> {
        self.repository
            .create_form_submission(submission, outbox)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FormSubmission>, ApplicationError> {
        self.repository
            .list_form_submissions(form_key, status, limit, offset)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn count_form_submissions(
        &self,
        form_key: &str,
    ) -> Result<(usize, usize), ApplicationError> {
        self.repository
            .count_form_submissions(form_key)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Sets a submission's status. Only a submission of `form_key` is changed.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn set_form_submission_status(
        &self,
        form_key: &str,
        id: &str,
        status: &str,
    ) -> Result<bool, ApplicationError> {
        self.repository
            .set_form_submission_status(form_key, id, status)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Deletes a submission. Only a submission of `form_key` is deleted.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn delete_form_submission(
        &self,
        form_key: &str,
        id: &str,
    ) -> Result<bool, ApplicationError> {
        self.repository
            .delete_form_submission(form_key, id)
            .await
            .map_err(ApplicationError::Storage)
    }
}
