//! Editorial approval for content types with `workflow: approval` (ADR 0085).
//!
//! A review decision is bound to one draft revision. Saving the draft creates a new
//! revision, which makes an earlier decision stale, so an approval never covers text
//! that changed after it was given.

use crate::{ApplicationError, ContentService, Record};
use schema::{WebhookEvent, Workflow};
use storage::{ReviewState, ReviewStatus};

/// The reviewer's decision on a pending request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewDecision {
    /// Approve the pending review.
    Approve,
    /// Reject the pending review.
    Reject,
}

fn now_seconds() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_else(
            |_| "0".to_string(),
            |duration| duration.as_secs().to_string(),
        )
}

impl ContentService {
    /// Whether an approval of this type also publishes the approved revision.
    #[must_use]
    pub fn publishes_on_approve(&self, record_type: &str) -> bool {
        self.registry
            .get_type(record_type)
            .is_some_and(|definition| definition.publish_on_approve)
    }

    /// Whether the record's type requires review before publication.
    #[must_use]
    pub fn requires_review(&self, record_type: &str) -> bool {
        self.registry
            .get_type(record_type)
            .and_then(|definition| definition.workflow)
            == Some(Workflow::Approval)
    }

    /// The review decision that applies to the record's current draft revision.
    /// Returns `None` when the decision was made for an earlier revision.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn current_review(
        &self,
        record: &Record,
    ) -> Result<Option<ReviewState>, ApplicationError> {
        Ok(self
            .repository
            .review_state(&record.id)
            .await
            .map_err(ApplicationError::Storage)?
            .filter(|review| review.revision == record.revision))
    }

    /// Fails unless the record's current revision is approved. Types without a
    /// workflow pass unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError::ReviewRequired`] if approval is required and missing, or a repository error.
    pub async fn ensure_publishable(&self, record: &Record) -> Result<(), ApplicationError> {
        if !self.requires_review(&record.record_type) {
            return Ok(());
        }
        match self.current_review(record).await? {
            Some(review) if review.status == ReviewStatus::Approved => Ok(()),
            _ => Err(ApplicationError::ReviewRequired),
        }
    }

    /// Sends the current draft to review. Idempotent for a revision already in review.
    ///
    /// # Errors
    ///
    /// Fails if review does not apply to the record, it is in the wrong state or the repository fails.
    pub async fn request_review(
        &self,
        id: &str,
        requested_by: &str,
    ) -> Result<ReviewState, ApplicationError> {
        let record = self.read_active_record(id).await?;
        if !self.requires_review(&record.record_type) {
            return Err(ApplicationError::InvalidReview(
                "This content type does not use an approval workflow.",
            ));
        }
        let stored = self
            .repository
            .review_state(&record.id)
            .await
            .map_err(ApplicationError::Storage)?;
        if let Some(current) = stored.as_ref().filter(|current| {
            current.revision == record.revision && current.status == ReviewStatus::InReview
        }) {
            return Ok(current.clone());
        }
        let review = ReviewState {
            record_id: record.id.clone(),
            revision: record.revision,
            status: ReviewStatus::InReview,
            requested_by: Some(requested_by.to_string()),
            decided_by: None,
            note: None,
            updated_at: now_seconds(),
        };
        let outbox = self.outbox(WebhookEvent::ReviewRequested, &record)?;
        // The write only lands if the review is still what was read above. Otherwise a
        // decision made in between would be overwritten by this request.
        let written = self
            .repository
            .request_review_state(&review, stored.as_ref(), outbox)
            .await
            .map_err(ApplicationError::Storage)?;
        if written {
            return Ok(review);
        }
        match self.current_review(&record).await? {
            Some(current) if current.status == ReviewStatus::InReview => Ok(current),
            _ => Err(ApplicationError::InvalidReview(
                "This review changed while you were requesting it. Reload and check its state.",
            )),
        }
    }

    /// Approves or rejects the pending request. The author of the request cannot
    /// decide it. With `publish_on_approve`, an approval also publishes the revision.
    ///
    /// # Errors
    ///
    /// Fails if review does not apply to the record, it is in the wrong state or the repository fails.
    pub async fn decide_review(
        &self,
        id: &str,
        decision: ReviewDecision,
        decided_by: &str,
        note: Option<String>,
    ) -> Result<ReviewState, ApplicationError> {
        let record = self.read_active_record(id).await?;
        let Some(mut review) = self
            .current_review(&record)
            .await?
            .filter(|review| review.status == ReviewStatus::InReview)
        else {
            return Err(ApplicationError::InvalidReview(
                "Nothing is waiting for review on the current draft.",
            ));
        };
        if review.requested_by.as_deref() == Some(decided_by) {
            return Err(ApplicationError::InvalidReview(
                "The author of a review request cannot decide it.",
            ));
        }
        review.status = match decision {
            ReviewDecision::Approve => ReviewStatus::Approved,
            ReviewDecision::Reject => ReviewStatus::Rejected,
        };
        review.decided_by = Some(decided_by.to_string());
        review.note = note.filter(|value| !value.trim().is_empty());
        review.updated_at = now_seconds();
        // The write is conditional: if a second reviewer or a new request got in
        // between the read above and this write, the decision is refused, not stacked.
        let outbox = self.outbox(WebhookEvent::ReviewDecided, &record)?;
        let decided = self
            .repository
            .decide_review_state(&review, outbox)
            .await
            .map_err(ApplicationError::Storage)?;
        if !decided {
            return Err(ApplicationError::InvalidReview(
                "This review was decided or replaced while you were acting on it. Reload and check its state.",
            ));
        }
        let publish_on_approve = self.publishes_on_approve(&record.record_type);
        // The approval is recorded before publishing. If publication fails, the
        // approval stands and the error is returned, so the record shows as approved
        // but unpublished and can be published again without a second review.
        if decision == ReviewDecision::Approve && publish_on_approve {
            self.publish_snapshot(&record).await?;
        }
        Ok(review)
    }

    async fn read_active_record(&self, id: &str) -> Result<Record, ApplicationError> {
        self.repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
            .ok_or_else(|| ApplicationError::NotFound(id.to_string()))
    }
}
