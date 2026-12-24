//! Typed write command structs for [`crate::ContentRepository`] mutations.

use crate::{
    AuditEvent, CreateRecord, HierarchyParent, IdempotencyComplete, RelationReference, SlugClaim,
    UpdateRecord, WebhookDelivery,
};

/// Command for creating a new record with relation checks, singleton enforcement,
/// slug claims, optional transactional audit event, and optional idempotency completion.
#[derive(Debug, Clone)]
pub struct CreateRecordCommand<'a> {
    /// Record type, initial data and authorship metadata to insert.
    pub record: &'a CreateRecord,
    /// Outbound relation and media references validated inside the same transaction.
    pub references: Vec<RelationReference>,
    /// Whether only one active record of this type may exist.
    pub singleton: bool,
    /// Optional slug claims reserved atomically with the insert.
    pub claims: Option<Vec<SlugClaim>>,
    /// Optional caller-supplied identifier (used by import/sync operations).
    pub fixed_id: Option<String>,
    /// Optional audit event written atomically in the same transaction.
    pub audit: Option<&'a AuditEvent>,
    /// Optional idempotency completion written atomically in the same transaction.
    pub idempotency: Option<&'a IdempotencyComplete>,
}

/// Command for updating an existing draft record with relation checks, hierarchy cycle
/// guard, optimistic concurrency precondition, slug claims, and optional transactional audit.
#[derive(Debug, Clone)]
pub struct UpdateRecordCommand<'a> {
    /// Target record identifier.
    pub id: &'a str,
    /// Replacement draft JSON payload.
    pub record: &'a UpdateRecord,
    /// Outbound relation and media references validated inside the same transaction.
    pub references: Vec<RelationReference>,
    /// Optional taxonomy parent edge checked for cycles inside the same transaction.
    pub parent: Option<HierarchyParent>,
    /// Optional optimistic concurrency precondition against the current draft revision.
    pub expected_revision: Option<i64>,
    /// Optional replacement draft slug claims.
    pub claims: Option<Vec<SlugClaim>>,
    /// Optional audit event written atomically in the same transaction.
    pub audit: Option<&'a AuditEvent>,
}

/// Command for publishing a draft revision with relation checks, slug claims, webhook
/// outbox deliveries, approval enforcement, transactional audit, and idempotency completion.
#[derive(Debug, Clone)]
pub struct PublishRecordCommand<'a> {
    /// Target record identifier.
    pub id: &'a str,
    /// Optional optimistic concurrency precondition against the current draft revision.
    pub expected_revision: Option<i64>,
    /// Outbound relation and media references validated inside the same transaction.
    pub references: Vec<RelationReference>,
    /// Optional replacement published slug claims.
    pub claims: Option<Vec<SlugClaim>>,
    /// Outbound webhook deliveries enqueued atomically in the same transaction.
    pub outbox: Vec<WebhookDelivery>,
    /// Whether the target revision must hold an active approval before publishing.
    pub require_approval: bool,
    /// Optional audit event written atomically in the same transaction.
    pub audit: Option<&'a AuditEvent>,
    /// Optional idempotency completion written atomically in the same transaction.
    pub idempotency: Option<&'a IdempotencyComplete>,
}
