//! Typed write command structs for [`crate::ContentRepository`] mutations.

use crate::{
    AuditEvent, CreateRecord, HierarchyParent, IdempotencyComplete, RelationReference, SlugClaim,
    UpdateRecord, WebhookDelivery,
};
use serde_json::Value;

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

/// One version of a record written by [`SourceUpdateCommand`].
#[derive(Debug, Clone)]
pub struct SourceVersion {
    /// The version's JSON payload.
    pub data: Value,
    /// Its outbound references, already validated.
    pub references: Vec<RelationReference>,
    /// The slugs it claims.
    pub claims: Vec<SlugClaim>,
}

/// Changes the fields an external source owns in the live version and in the draft of one
/// record, in one transaction (ADR 0102). An editor's unfinished changes stay a draft.
#[derive(Debug, Clone)]
pub struct SourceUpdateCommand<'a> {
    /// Target record identifier.
    pub id: &'a str,
    /// The draft revision the versions were built from.
    pub expected_revision: i64,
    /// The first revision number to write. `outbox` already names it.
    pub next_revision: i64,
    /// New live version; `None` leaves the current one, if any, as it is.
    pub live: Option<SourceVersion>,
    /// New draft; `None` when the live version is also the draft.
    pub draft: Option<SourceVersion>,
    /// Webhook deliveries for the live version.
    pub outbox: Vec<WebhookDelivery>,
}

/// Which record holds an item of an external source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceItem {
    /// Identifier at the source.
    pub external_id: String,
    /// Record that holds the item.
    pub record_id: String,
    /// When the item was first missing from a complete run, in Unix seconds.
    pub missing_since: Option<i64>,
    /// The live revision withdrawn because the item was missing.
    pub withdrawn_revision: Option<i64>,
    /// Whether somebody dismissed the notice about the missing item.
    pub acknowledged: bool,
}

/// The latest run of an external source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRun {
    /// Start in Unix seconds.
    pub started_at: i64,
    /// End in Unix seconds; `None` while running or after a crash.
    pub finished_at: Option<i64>,
    /// Outcome as JSON, kept from the last finished run.
    pub report: Option<String>,
}
