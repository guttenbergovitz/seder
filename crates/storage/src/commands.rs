//! Typed write command structs for [`crate::ContentRepository`] mutations.

use crate::{
    AuditEvent, CreateRecord, HierarchyParent, IdempotencyComplete, RelationReference, SlugClaim,
    UpdateRecord, WebhookDelivery,
};

/// Command for creating a new record with relation checks, singleton enforcement,
/// slug claims, optional transactional audit event, and optional idempotency completion.
#[derive(Debug, Clone)]
pub struct CreateRecordCommand<'a> {
    pub record: &'a CreateRecord,
    pub references: Vec<RelationReference>,
    pub singleton: bool,
    pub claims: Option<Vec<SlugClaim>>,
    pub fixed_id: Option<String>,
    pub audit: Option<&'a AuditEvent>,
    pub idempotency: Option<&'a IdempotencyComplete>,
}

/// Command for updating an existing draft record with relation checks, hierarchy cycle
/// guard, optimistic concurrency precondition, slug claims, and optional transactional audit.
#[derive(Debug, Clone)]
pub struct UpdateRecordCommand<'a> {
    pub id: &'a str,
    pub record: &'a UpdateRecord,
    pub references: Vec<RelationReference>,
    pub parent: Option<HierarchyParent>,
    pub expected_revision: Option<i64>,
    pub claims: Option<Vec<SlugClaim>>,
    pub audit: Option<&'a AuditEvent>,
}

/// Command for publishing a draft revision with relation checks, slug claims, webhook
/// outbox deliveries, approval enforcement, transactional audit, and idempotency completion.
#[derive(Debug, Clone)]
pub struct PublishRecordCommand<'a> {
    pub id: &'a str,
    pub expected_revision: Option<i64>,
    pub references: Vec<RelationReference>,
    pub claims: Option<Vec<SlugClaim>>,
    pub outbox: Vec<WebhookDelivery>,
    pub require_approval: bool,
    pub audit: Option<&'a AuditEvent>,
    pub idempotency: Option<&'a IdempotencyComplete>,
}
