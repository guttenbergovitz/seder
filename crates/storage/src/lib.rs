use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, error::Error, fmt};

pub mod auth;
mod hierarchy;
pub mod postgres;
mod schedule;
pub mod sqlite;
pub use auth::{
    AccessScope, Action, ApiToken, AuthError, FieldAccess, PasswordReset, Role, RoleDefinition,
    RolePermission, Session, TotpRecord, User,
};
pub use hierarchy::{HierarchyCycle, HierarchyParent};
pub use schedule::{DuePublication, Schedule, ScheduleChange};

/// Criteria a published list is filtered, ordered and paged by inside storage, so the
/// application never loads a whole type to answer one page of it. Fields named here must be
/// plain: stored as written, not filled by a fallback and not hidden from the public view.
#[derive(Debug, Clone, Default)]
pub struct PublishedSelect {
    /// Scalar values the field must equal. Values are typed by the schema.
    pub equals: Vec<(String, Value)>,
    /// Strings a multi-value field must contain.
    pub contains: Vec<(String, Value)>,
    /// Locale the record must have, compared with the record's locale column.
    pub locale: Option<String>,
    /// `(target type, target id)`: the published revision must hold a relation to it.
    pub references_to: Option<(String, String)>,
    pub sort: Option<PublishedSort>,
    pub limit: usize,
    pub offset: usize,
}

/// One stored revision of a record, as the reference index backfill reads it.
#[derive(Debug, Clone)]
pub struct RevisionRow {
    pub record_id: String,
    pub record_type: String,
    pub revision: i64,
    pub data: Value,
}

/// Sort on one stored field. A record without the field sorts first when ascending, last when
/// descending; ties keep ascending id order.
#[derive(Debug, Clone)]
pub struct PublishedSort {
    pub field: String,
    pub ascending: bool,
    /// Numbers compare as numbers; everything else compares as text in byte order.
    pub numeric: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip)]
    pub revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
}

/// Whether the public API serves a record and how its draft relates to it
/// (ADR 0043).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicationStatus {
    /// Never published, or unpublished.
    Draft,
    /// The draft is the published revision.
    Published,
    /// Published, with newer draft changes.
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub status: PublicationStatus,
    pub draft_revision: i64,
    pub schedule: Schedule,
    /// Unix seconds, like the other record timestamps.
    pub first_published_at: Option<String>,
    pub last_published_at: Option<String>,
}

impl Publication {
    fn new(
        revision: i64,
        published_revision: Option<i64>,
        first_published_at: Option<String>,
        last_published_at: Option<String>,
        schedule: Schedule,
    ) -> Self {
        let status = match published_revision {
            None => PublicationStatus::Draft,
            Some(published) if published == revision => PublicationStatus::Published,
            Some(_) => PublicationStatus::Changed,
        };
        Self {
            status,
            draft_revision: revision,
            schedule,
            first_published_at,
            last_published_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRecord {
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRecord {
    pub data: Value,
}

/// A stored non-default locale overlay (ADR 0013) or complete edition (ADR 0037).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordTranslation {
    pub record_id: String,
    pub locale: String,
    pub data: Value,
    pub revision: i64,
    pub published_revision: Option<i64>,
    pub published_data: Option<Value>,
    pub updated_at: String,
}

impl RecordTranslation {
    pub fn publication_status(&self) -> PublicationStatus {
        match self.published_revision {
            None => PublicationStatus::Draft,
            Some(published) if published == self.revision => PublicationStatus::Published,
            Some(_) => PublicationStatus::Changed,
        }
    }
}

/// A stored historical snapshot in `record_revisions` (ADR 0009, ADR 0072).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordRevision {
    pub record_id: String,
    pub revision: i64,
    pub data: Value,
    pub created_at: String,
}

/// Raised when an update's `expected_revision` does not match the stored revision (ADR 0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevisionConflict {
    pub expected: i64,
    pub actual: i64,
}

impl fmt::Display for RevisionConflict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "revision conflict: expected revision {}, found {}",
            self.expected, self.actual
        )
    }
}

impl Error for RevisionConflict {}

/// One public form submission stored in `form_submissions` (ADR 0010).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormSubmission {
    pub id: String,
    pub form_key: String,
    pub data: Value,
    pub status: String,
    pub submitted_at: String,
    pub ip_hash: Option<String>,
}

/// Search visibility scope for full-text search indexes (ADR 0019).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SearchScope {
    Published,
    Draft,
}

impl SearchScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Published => "published",
            Self::Draft => "draft",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "published" => Some(Self::Published),
            "draft" => Some(Self::Draft),
            _ => None,
        }
    }
}

/// One row stored in the full-text search index (`records_fts` / `records_search`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSearchEntry {
    pub record_id: String,
    pub record_type: String,
    pub scope: SearchScope,
    pub locale: String,
    pub title: String,
    pub body: String,
}

/// One ranked full-text search hit returned by a repository backend.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub id: String,
    pub record_type: String,
    pub locale: Option<String>,
    pub rank: f64,
    pub snippet: Option<String>,
}

/// Most terms one search may use. A longer query is refused, not cut short.
pub const MAX_SEARCH_TOKENS: usize = 12;

/// Extracts safe Unicode alphanumeric tokens from a raw user search string. Every token is
/// returned; callers that accept user input check the count against `MAX_SEARCH_TOKENS`.
pub fn search_tokens(raw: &str) -> Vec<String> {
    raw.split(|ch: char| !ch.is_alphanumeric())
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Formats a safe SQLite FTS5 `MATCH` expression from user input.
pub fn fts5_match_query(raw: &str, prefix: bool) -> Option<String> {
    let tokens = search_tokens(raw);
    if tokens.is_empty() {
        return None;
    }
    let last = tokens.len() - 1;
    let terms: Vec<String> = tokens
        .into_iter()
        .enumerate()
        .map(|(index, token)| {
            let escaped = token.replace('"', "\"\"");
            if prefix && index == last {
                format!("\"{escaped}\"*")
            } else {
                format!("\"{escaped}\"")
            }
        })
        .collect();
    Some(terms.join(" "))
}

/// Formats a safe PostgreSQL `to_tsquery('simple', ...)` expression from user input.
pub fn postgres_tsquery(raw: &str, prefix: bool) -> Option<String> {
    let tokens = search_tokens(raw);
    if tokens.is_empty() {
        return None;
    }
    let last = tokens.len() - 1;
    let terms: Vec<String> = tokens
        .into_iter()
        .enumerate()
        .map(|(index, token)| {
            if prefix && index == last {
                format!("{token}:*")
            } else {
                token
            }
        })
        .collect();
    Some(terms.join(" & "))
}

/// An applied schema data migration recorded in `schema_migrations` (ADR 0016).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedMigration {
    pub id: String,
    pub checksum: String,
    pub applied_at: String,
}

/// One snapshot write of a schema data migration, committed with the rest of that migration.
#[derive(Debug, Clone)]
pub enum MigrationRewrite {
    /// A translation's draft and, when present, published data. The record's revision moves
    /// once per migration even when several translations and the base record change together.
    /// Refused unless the translation still has `expected_revision` and `expected_published`.
    Translation {
        record_id: String,
        locale: String,
        expected_revision: i64,
        expected_published: Option<i64>,
        draft: Value,
        published: Option<Value>,
        draft_claims: Vec<SlugClaim>,
        published_claims: Vec<SlugClaim>,
    },
    /// A record's draft and, when present, published snapshot. Refused unless the record still
    /// has `expected_revision` and `expected_published`.
    Record {
        id: String,
        expected_revision: i64,
        expected_published: Option<i64>,
        draft: Value,
        published: Option<Value>,
        /// Relation references of the rewritten draft and published data, as the application
        /// reads them from those values.
        draft_references: Vec<RelationReference>,
        published_references: Vec<RelationReference>,
        draft_claims: Vec<SlugClaim>,
        published_claims: Vec<SlugClaim>,
    },
    /// Every stored record of a type, trashed ones included, as the migration read them. A record
    /// created or removed since then would be missed by the migration, so it is refused.
    TypeCount { record_type: String, expected: i64 },
    /// Replaces all full-text search index entries for `record_id` inside the migration
    /// transaction so search state commits or rolls back atomically with the migration.
    ReplaceSearch {
        record_id: String,
        entries: Vec<StoredSearchEntry>,
    },
}

/// An append-only editorial or administrative audit event (ADR 0072).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: String,
    pub timestamp: String,
    pub actor_id: Option<String>,
    pub actor_username: String,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub details: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationReference {
    pub path: String,
    pub target_type: String,
    pub target_id: String,
    pub filter: serde_json::Map<String, Value>,
}

impl RelationReference {
    pub fn matches_filter(&self, data: &Value) -> bool {
        self.filter
            .iter()
            .all(|(field, expected)| data.get(field) == Some(expected))
    }
}

#[derive(Debug)]
pub struct InvalidReference(pub RelationReference);

impl fmt::Display for InvalidReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reference = &self.0;
        if !reference.filter.is_empty() {
            return write!(
                formatter, "field '{}' references '{}', which is missing, has the wrong type or does not match the target filter",
                reference.path, reference.target_id,
            );
        }
        write!(
            formatter,
            "field '{}' references '{}', which is missing or not a '{}' record",
            reference.path, reference.target_id, reference.target_type
        )
    }
}

impl Error for InvalidReference {}

#[derive(Debug)]
pub struct InboundReference {
    pub record_id: String,
    pub record_type: String,
    pub published: bool,
    pub field_path: String,
}

impl fmt::Display for InboundReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let version = if self.published {
            "published snapshot"
        } else {
            "current document"
        };
        write!(
            formatter,
            "cannot delete a referenced record: {version} '{}' ({}) uses it at '{}'",
            self.record_id, self.record_type, self.field_path
        )
    }
}

impl Error for InboundReference {}

pub type ReferenceInspector = Box<dyn Fn(&str, &str, &Value) -> Option<String> + Send + Sync>;

fn inspect_active_references(
    inspect: &ReferenceInspector,
    target_type: &str,
    id: &str,
    record_type: &str,
    draft: &str,
    published: Option<&str>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    for (published, data) in [(false, Some(draft)), (true, published)] {
        if let Some(data) = data {
            let data = serde_json::from_str(data)?;
            if let Some(field_path) = inspect(target_type, record_type, &data) {
                return Err(Box::new(InboundReference {
                    record_id: id.to_string(),
                    record_type: record_type.to_string(),
                    published,
                    field_path,
                }));
            }
        }
    }
    Ok(())
}

/// One slug value a record claims within its type and locale (ADR 0089).
///
/// `source` is `draft` for the current draft and `published` for the live revision.
/// A record holds at most one claim per (field, value, source); no two records may
/// hold the same (type, locale, field, value) in any source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlugClaim {
    pub scope: ClaimScope,
    pub field: String,
    pub locale: String,
    pub value: String,
    pub source: ClaimSource,
}

/// Whose slug a claim is: the record's own fields, or one of its translations.
/// The two never conflict with each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClaimScope {
    Record,
    Translation,
}

impl ClaimScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Translation => "translation",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "record" => Some(Self::Record),
            "translation" => Some(Self::Translation),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClaimSource {
    Draft,
    Published,
}

impl ClaimSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "draft" => Some(Self::Draft),
            "published" => Some(Self::Published),
            _ => None,
        }
    }
}

/// One row persisted in `slug_claims`, including its owning record and type.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StoredSlugClaim {
    pub record_type: String,
    pub scope: ClaimScope,
    pub locale: String,
    pub field: String,
    pub value: String,
    pub source: ClaimSource,
    pub record_id: String,
}

/// Raised when a slug claim is already held by another record. The write that
/// asked for it is rolled back in the same transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlugConflict {
    pub field: String,
    pub value: String,
}

impl std::fmt::Display for SlugConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "slug '{}' is already in use by another record",
            self.value
        )
    }
}

impl std::error::Error for SlugConflict {}

#[derive(Debug)]
pub struct SingletonExists(pub String);

impl std::fmt::Display for SingletonExists {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Singleton '{}' already has a record.", self.0)
    }
}

impl std::error::Error for SingletonExists {}

/// A record held in the Trash (ADR 0083): hidden from every active read path
/// until restored or permanently purged.
#[derive(Debug, Clone)]
pub struct TrashedRecord {
    pub record: Record,
    /// Unix seconds, like the other record timestamps.
    pub deleted_at: String,
    pub deleted_by: Option<String>,
}

/// Status of a review request (ADR 0085).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    InReview,
    Approved,
    Rejected,
}

impl ReviewStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InReview => "in_review",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "in_review" => Some(Self::InReview),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

/// Review decision for one draft revision (ADR 0085). The state applies only while
/// `revision` is still the record's current draft revision: any save makes it stale,
/// so an approval never covers text that changed afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewState {
    pub record_id: String,
    pub revision: i64,
    pub status: ReviewStatus,
    pub requested_by: Option<String>,
    pub decided_by: Option<String>,
    pub note: Option<String>,
    /// Unix seconds, like the other record timestamps.
    pub updated_at: String,
}

/// One outbound webhook delivery, stored before the first attempt so it survives
/// a restart. `signature` is computed at enqueue time, so the secret is not stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookDelivery {
    /// The form submission this delivery carries. Deleting the submission deletes it.
    pub subject: Option<String>,
    pub id: i64,
    pub webhook: String,
    pub url: String,
    pub event: String,
    pub body: String,
    pub signature: Option<String>,
    /// `X-Seder-Signature-V2`: HMAC over `signed_at` and the body, so a receiver can reject a
    /// replayed delivery. Set together with `signed_at` when the delivery is queued.
    pub signature_v2: Option<String>,
    /// Unix seconds at which `signature_v2` was made.
    pub signed_at: Option<i64>,
    /// `pending`, `delivered` or `failed`.
    pub status: String,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub next_attempt_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One translation entry in a transactional content bundle import (`seder content import`).
#[derive(Debug, Clone)]
pub struct ImportBundleTranslation {
    pub locale: String,
    pub draft_data: Value,
    pub draft_claims: Vec<SlugClaim>,
    pub published: bool,
    pub published_data: Option<Value>,
    pub published_claims: Vec<SlugClaim>,
}

/// One record entry in a transactional content bundle import (`seder content import`).
#[derive(Debug, Clone)]
pub struct ImportBundleRecord {
    pub id: String,
    pub record_type: String,
    pub locale: Option<String>,
    pub draft_data: Value,
    pub draft_references: Vec<RelationReference>,
    pub draft_claims: Vec<SlugClaim>,
    pub published: bool,
    /// When `published` is true and the live snapshot differs from `draft_data`.
    pub published_data: Option<Value>,
    pub published_references: Vec<RelationReference>,
    pub published_claims: Vec<SlugClaim>,
    pub translations: Vec<ImportBundleTranslation>,
    pub singleton: bool,
}

/// Counts returned by [`Repository::apply_content_bundle`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportBundleOutcome {
    pub records_written: usize,
    pub records_published: usize,
    pub translations_written: usize,
    pub records_pruned: usize,
}

/// Persisted outcome of an idempotent REST mutation keyed by `Idempotency-Key` (ADR 0094).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    pub scope_key: String,
    pub request_hash: String,
    pub status_code: u16,
    pub response_body: String,
    pub created_at: String,
}

/// Time-to-live (in seconds) before an abandoned in-flight idempotency claim (`status_code = 0`)
/// can be reclaimed by a retried request.
pub const IDEMPOTENCY_IN_PROGRESS_TTL_SECS: i64 = 60;

/// JSON field written by `create_checked_audited` when `IdempotencyComplete::response_body` is
/// empty, recording the created record ID inside the same database transaction as the insert.
pub const IDEMPOTENCY_CREATED_ID_SENTINEL: &str = "__seder_created_id";

/// Outcome of atomically claiming an `Idempotency-Key` slot before executing a mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyClaim {
    /// This caller acquired the key and must complete it in the mutation transaction or release it.
    Acquired,
    /// A completed mutation with the same key and request hash already committed.
    Replay(IdempotencyRecord),
    /// The same key was already claimed with a different request payload.
    Conflict,
    /// Another request with the same key and request hash is currently executing.
    InProgress,
}

/// Idempotency completion written inside the same database transaction as the mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyComplete {
    pub scope_key: String,
    pub status_code: u16,
    /// Serialised JSON response body. When empty on record creation, storage records a sentinel
    /// containing the created record ID so retries never duplicate the record after a crash.
    pub response_body: String,
}

/// One live record together with its published snapshot (when published) and publication metadata,
/// captured inside a single consistent database snapshot.
#[derive(Debug, Clone)]
pub struct PublishedManifestRow {
    pub draft: Record,
    pub published: Option<Record>,
    pub publication: Publication,
}

/// Point-in-time snapshot of all published records, publication metadata, and translations
/// for a set of content types, read in a single database transaction.
#[derive(Debug, Clone)]
pub struct PublishedManifestSnapshot {
    pub records: Vec<PublishedManifestRow>,
    pub translations: HashMap<String, Vec<RecordTranslation>>,
}

#[async_trait]
pub trait Repository: Send + Sync {
    async fn create(&self, record: &CreateRecord) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.create_with_references(record, Vec::new()).await
    }
    async fn create_with_references(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.create_checked(record, references, false, None, None)
            .await
    }
    /// `claims` of `None` writes the record without claiming slugs; `Some` claims the
    /// draft values in the same transaction and fails with [`SlugConflict`] on a clash.
    async fn create_checked(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
        fixed_id: Option<String>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.create_checked_audited(record, references, singleton, claims, fixed_id, None, None)
            .await
    }
    /// Same as [`Repository::create_checked`], also writing `audit` and optionally completing
    /// `idempotency` inside the same transaction. An empty `audit.resource_id` is populated
    /// with the created record's ID.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors create_checked with optional transactional audit and idempotency completion"
    )]
    async fn create_checked_audited(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
        fixed_id: Option<String>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>>;
    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>>;
    async fn update(
        &self,
        id: &str,
        record: &UpdateRecord,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.update_with_references(id, record, Vec::new()).await
    }
    async fn update_with_references(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.update_checked(id, record, references, None).await
    }
    async fn update_checked(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.update_checked_revision(id, record, references, parent, None, None)
            .await
    }
    async fn update_checked_revision(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
        expected_revision: Option<i64>,
        claims: Option<Vec<SlugClaim>>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.update_checked_revision_audited(
            id,
            record,
            references,
            parent,
            expected_revision,
            claims,
            None,
        )
        .await
    }
    /// Same as [`Repository::update_checked_revision`], also writing `audit` inside the
    /// same transaction. A `"revision": null` entry in `audit.details` is filled with the
    /// new revision number before committing.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors update_checked_revision with an optional transactional audit event"
    )]
    async fn update_checked_revision_audited(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
        expected_revision: Option<i64>,
        claims: Option<Vec<SlugClaim>>,
        audit: Option<&AuditEvent>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>>;
    async fn check_vocabulary_hierarchy(
        &self,
        vocabulary: &str,
        field: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn delete(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.delete_with_reference_check(id, None).await
    }
    async fn delete_with_reference_check(
        &self,
        id: &str,
        inspector: Option<ReferenceInspector>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Moves a record to the Trash (ADR 0083): unpublishes it, cancels its
    /// schedule and hides it from active reads. Records still referenced by an
    /// active (non-trashed) record are refused through `inspector`.
    async fn trash_checked(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.trash_checked_audited(id, deleted_by, inspector, outbox, None)
            .await
    }
    /// Same as [`Repository::trash_checked`], also writing `audit` inside the same
    /// transaction when the record is moved to the Trash.
    async fn trash_checked_audited(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Returns a trashed record to the active set as an unpublished draft after
    /// confirming its relation targets still exist. A singleton type refuses the
    /// restore with `SingletonExists` when an active record of that type exists.
    async fn restore_checked(
        &self,
        id: &str,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn read_trashed(
        &self,
        id: &str,
    ) -> Result<Option<TrashedRecord>, Box<dyn Error + Send + Sync>>;
    async fn list_trashed(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<TrashedRecord>, Box<dyn Error + Send + Sync>>;
    /// Review state of the record's draft, if one was recorded (ADR 0085).
    async fn review_state(
        &self,
        id: &str,
    ) -> Result<Option<ReviewState>, Box<dyn Error + Send + Sync>>;
    /// Stores a delivery before its first attempt and returns its id.
    async fn enqueue_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
    ) -> Result<i64, Box<dyn Error + Send + Sync>>;
    /// Pending deliveries whose next attempt time has passed, oldest first.
    async fn due_webhook_deliveries(
        &self,
        now: i64,
        limit: i64,
    ) -> Result<Vec<WebhookDelivery>, Box<dyn Error + Send + Sync>>;
    /// Claims a due delivery for one worker: moves its `next_attempt_at` to
    /// `lease_until` if it still holds `expected_next_attempt_at`. Returns `false`
    /// when another worker already took it, so two instances never send it twice.
    async fn claim_webhook_delivery(
        &self,
        id: i64,
        expected_next_attempt_at: i64,
        lease_until: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Writes back the outcome of an attempt.
    async fn save_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Most recent deliveries first, for the delivery history.
    async fn recent_webhook_deliveries(
        &self,
        limit: i64,
    ) -> Result<Vec<WebhookDelivery>, Box<dyn Error + Send + Sync>>;
    /// Records or replaces the review state of a record.
    async fn set_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Writes a new request only while the stored review still equals `expected` (`None`: no
    /// review stored). Returns `false` when the stored review changed since it was read.
    async fn request_review_state(
        &self,
        review: &ReviewState,
        expected: Option<&ReviewState>,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Writes a decision only while the stored review is still waiting at the same
    /// revision. Returns `false` when another decision or a new request got there first.
    async fn decide_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Permanently removes a trashed record with its revisions and translations.
    /// Active records are never purged.
    async fn purge_trashed(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn publish(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.publish_revision(id, None).await
    }
    async fn publish_revision(
        &self,
        id: &str,
        expected: Option<i64>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.publish_checked(id, expected, Vec::new(), None, Vec::new(), false)
            .await
    }
    /// Publishes the revision `expected` names, and stores `outbox` in the same
    /// transaction. Nothing is stored when the publish is refused. With `require_approval`,
    /// the publish applies only while the review of `expected` is approved, checked in the
    /// same transaction; without an `expected` revision that check always refuses.
    async fn publish_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.publish_checked_audited(
            id,
            expected,
            references,
            claims,
            outbox,
            require_approval,
            None,
            None,
        )
        .await
    }
    /// Same as [`Repository::publish_checked`], also writing `audit` and optionally completing
    /// `idempotency` inside the same transaction when the publish applies.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors publish_checked with optional transactional audit and idempotency completion"
    )]
    async fn publish_checked_audited(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Replaces one unit of claims: a record's (`locale` of `None`) or a translation's
    /// for `locale`, in one source. Used by the startup backfill.
    async fn replace_slug_claims(
        &self,
        record_id: &str,
        scope: ClaimScope,
        locale: Option<&str>,
        source: ClaimSource,
        claims: Vec<SlugClaim>,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Replaces the draft with a new revision holding the published data.
    /// Returns `false` when the record is missing or not published.
    async fn discard_draft(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.discard_checked(id, None, Vec::new()).await
    }
    async fn discard_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Publication state for each existing record among `ids`.
    async fn publication(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, Publication>, Box<dyn Error + Send + Sync>>;
    async fn unpublish(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.unpublish_with_outbox(id, Vec::new()).await
    }
    /// Unpublishes a record and stores `outbox` in the same transaction.
    async fn unpublish_with_outbox(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.unpublish_with_outbox_audited(id, outbox, None, None)
            .await
    }
    /// Same as [`Repository::unpublish_with_outbox`], also writing `audit` and optionally
    /// completing `idempotency` inside the same transaction when the record is unpublished.
    async fn unpublish_with_outbox_audited(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn due_publications(
        &self,
        now: i64,
        limit: i64,
    ) -> Result<Vec<DuePublication>, Box<dyn Error + Send + Sync>>;
    /// Applies one due publish or expiry, and stores `outbox` in the same transaction
    /// when the change applies. With `require_approval`, a publish applies only while the
    /// review of the scheduled revision is approved, checked in that same transaction.
    /// Returns `false` when nothing applied.
    async fn apply_due_publication(
        &self,
        due: &DuePublication,
        now: i64,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn fail_due_publication(
        &self,
        due: &DuePublication,
        error: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn read_published(
        &self,
        id: &str,
    ) -> Result<Option<Record>, Box<dyn Error + Send + Sync>>;
    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    /// The published records of a type that match `select`, in its order, one page of them.
    async fn list_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    /// IDs of the live records of a type whose draft, published revision or any
    /// translation text contains `needle` as a plain substring. A superset filter for
    /// slug lookups: callers still check the resolved value.
    async fn record_ids_mentioning(
        &self,
        record_type: &str,
        needle: &str,
    ) -> Result<Vec<String>, Box<dyn Error + Send + Sync>>;
    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    async fn get_metadata(&self, key: &str)
        -> Result<Option<String>, Box<dyn Error + Send + Sync>>;
    /// Writes the schema checkpoint (hash, definition and form settings) only if the stored
    /// hash is still `expected` (`None` means no hash is stored). Returns `false`, and writes
    /// nothing, when another instance has recorded a different schema since it was read.
    async fn set_schema_checkpoint_if(
        &self,
        expected: Option<&str>,
        hash: &str,
        definition: &str,
        forms: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn set_metadata(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Replaces the relation references stored for one revision of a record, in one transaction.
    async fn replace_revision_references(
        &self,
        record_id: &str,
        revision: i64,
        references: &[RelationReference],
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Up to `limit` stored revisions of every record, trashed ones included, after `after`
    /// (record id, revision), in that order.
    async fn revision_rows_after(
        &self,
        after: Option<(&str, i64)>,
        limit: usize,
    ) -> Result<Vec<RevisionRow>, Box<dyn Error + Send + Sync>>;
    async fn count_users(&self) -> Result<i64, Box<dyn Error + Send + Sync>>;
    async fn list_users(&self) -> Result<Vec<User>, Box<dyn Error + Send + Sync>>;
    async fn get_user_by_id(&self, id: &str) -> Result<Option<User>, Box<dyn Error + Send + Sync>>;
    async fn get_user_by_username(
        &self,
        username: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>>;
    /// Returns the local user linked to an external OIDC identity (ADR 0084).
    /// Finds the account whose stored (lower-cased) email matches exactly.
    async fn get_user_by_email(
        &self,
        email: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>>;
    /// Sets or clears an account's email. Fails with `EmailTaken` when another account holds it.
    async fn set_user_email(
        &self,
        id: &str,
        email: Option<&str>,
        updated_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn get_user_by_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>>;
    /// Links an external OIDC identity to a local user. An existing link is kept.
    async fn link_identity(
        &self,
        issuer: &str,
        subject: &str,
        user_id: &str,
        linked_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Inserts the initial administrator only when the user store is empty.
    async fn bootstrap_admin(&self, user: &User) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn create_user(&self, user: &User) -> Result<User, Box<dyn Error + Send + Sync>>;
    /// Updates role and active state, rejecting demotion or deactivation of the
    /// last active administrator and revoking sessions on deactivation.
    async fn update_user(
        &self,
        id: &str,
        role: Role,
        active: bool,
        updated_at: &str,
    ) -> Result<User, Box<dyn Error + Send + Sync>>;
    /// Resets a user's Argon2id hash and revokes their active sessions.
    async fn reset_user_password(
        &self,
        id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Operator recovery: promotes/activates `username` and resets its password,
    /// or creates a new active administrator if `username` does not exist.
    async fn recover_admin(
        &self,
        id: &str,
        username: &str,
        password_hash: &str,
        now: &str,
    ) -> Result<User, Box<dyn Error + Send + Sync>>;
    async fn create_session(&self, session: &Session) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn get_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> Result<Option<(Session, User)>, Box<dyn Error + Send + Sync>>;
    async fn delete_session(&self, token_hash: &str) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn delete_user_sessions(&self, user_id: &str)
        -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Returns the account's TOTP record, pending or confirmed (ADR 0087).
    async fn get_totp(
        &self,
        user_id: &str,
    ) -> Result<Option<TotpRecord>, Box<dyn Error + Send + Sync>>;
    /// Stores a new pending secret. Returns false if the account already has a confirmed one.
    async fn store_totp_pending(
        &self,
        user_id: &str,
        secret: &str,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Confirms the pending secret at `step` and stores recovery code digests.
    /// Returns false if there is no pending secret.
    async fn confirm_totp(
        &self,
        user_id: &str,
        step: i64,
        recovery_hashes: &[String],
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Records a used time step. Returns false if `step` was already used or not confirmed.
    async fn advance_totp_step(
        &self,
        user_id: &str,
        step: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Consumes an unused recovery code digest. Returns false if unknown or already used.
    async fn use_recovery_code(
        &self,
        user_id: &str,
        code_hash: &str,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Removes the account's TOTP secret and recovery codes.
    async fn delete_totp(&self, user_id: &str) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Stores the digest of a sign-in challenge that awaits a second factor.
    async fn create_login_challenge(
        &self,
        token_hash: &str,
        user_id: &str,
        expires_at: i64,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Returns the account for a live challenge.
    async fn get_login_challenge(
        &self,
        token_hash: &str,
        now: i64,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>>;
    async fn delete_login_challenge(
        &self,
        token_hash: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Stores a reset token for a user and revokes that user's earlier unused tokens.
    async fn create_password_reset(
        &self,
        reset: &PasswordReset,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Uses a live token (not used, not expired): sets the password, revokes the
    /// account's sessions and returns the account id. `None` if the token cannot be used.
    async fn consume_password_reset(
        &self,
        token_hash: &str,
        now: i64,
        password_hash: &str,
        updated_at: &str,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>>;
    async fn create_api_token(&self, token: &ApiToken) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn list_api_tokens(
        &self,
        user_id: &str,
    ) -> Result<Vec<ApiToken>, Box<dyn Error + Send + Sync>>;
    async fn get_user_by_api_token(
        &self,
        token_hash: &str,
    ) -> Result<Option<User>, Box<dyn Error + Send + Sync>>;
    async fn revoke_api_token(
        &self,
        id: &str,
        revoked_at: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn list_roles(&self) -> Result<Vec<RoleDefinition>, Box<dyn Error + Send + Sync>>;
    async fn get_role(
        &self,
        slug: &str,
    ) -> Result<Option<RoleDefinition>, Box<dyn Error + Send + Sync>>;
    async fn upsert_role(
        &self,
        role: RoleDefinition,
    ) -> Result<RoleDefinition, Box<dyn Error + Send + Sync>>;
    async fn delete_role(&self, slug: &str) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn list_role_permissions(
        &self,
        role_slug: &str,
    ) -> Result<Vec<RolePermission>, Box<dyn Error + Send + Sync>>;
    async fn get_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> Result<Option<RolePermission>, Box<dyn Error + Send + Sync>>;
    async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> Result<RolePermission, Box<dyn Error + Send + Sync>>;
    async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Reads all roles and their permissions in a single consistent snapshot transaction.
    async fn export_roles_snapshot(
        &self,
    ) -> Result<Vec<(RoleDefinition, Vec<RolePermission>)>, Box<dyn Error + Send + Sync>>;
    /// Applies a roles bundle (upserts + optional permission/role prunes) in one transaction.
    /// Refuses modifying or pruning system roles and pruning roles still assigned to users;
    /// any failure rolls back the entire bundle.
    async fn apply_roles_bundle(
        &self,
        roles: &[RoleDefinition],
        permissions: &[RolePermission],
        prune_permissions: &[(String, String)],
        prune_roles: &[String],
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn list_translations(
        &self,
        record_id: &str,
    ) -> Result<Vec<RecordTranslation>, Box<dyn Error + Send + Sync>>;
    async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> Result<Option<RecordTranslation>, Box<dyn Error + Send + Sync>>;
    /// Replaces the translation's draft. `claims` of `Some` replaces its draft slug
    /// claims in the same transaction; `None` leaves them as they are.
    async fn upsert_translation(
        &self,
        record_id: &str,
        locale: &str,
        data: &Value,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
    ) -> Result<RecordTranslation, Box<dyn Error + Send + Sync>>;
    /// Publishes the stored translation draft. With `expected_revision`, publication
    /// is refused (`false`) unless the draft still has that revision. Trashed records
    /// are never published.
    /// Publishes the translation draft and queues `outbox` in the same transaction, only when
    /// the publish happened.
    async fn publish_translation(
        &self,
        record_id: &str,
        locale: &str,
        references: Vec<RelationReference>,
        expected_revision: Option<i64>,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Withdraws the live translation and queues `outbox` in the same transaction, only when
    /// something was withdrawn.
    async fn unpublish_translation(
        &self,
        record_id: &str,
        locale: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn delete_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn list_revisions(
        &self,
        record_id: &str,
    ) -> Result<Vec<RecordRevision>, Box<dyn Error + Send + Sync>>;
    async fn get_revision(
        &self,
        record_id: &str,
        revision: i64,
    ) -> Result<Option<RecordRevision>, Box<dyn Error + Send + Sync>>;
    async fn append_audit_event(
        &self,
        event: &AuditEvent,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AuditEvent>, Box<dyn Error + Send + Sync>>;
    async fn upsert_search_document(
        &self,
        id: &str,
        record_type: &str,
        scope: SearchScope,
        locale: &str,
        title: &str,
        body: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn delete_search_document(
        &self,
        id: &str,
        scope: Option<SearchScope>,
        locale: Option<&str>,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn search_documents(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: SearchScope,
        prefix: bool,
        limit: usize,
    ) -> Result<Vec<SearchHit>, Box<dyn Error + Send + Sync>>;
    async fn create_form_submission(
        &self,
        submission: &FormSubmission,
        outbox: Vec<WebhookDelivery>,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FormSubmission>, Box<dyn Error + Send + Sync>>;
    async fn count_form_submissions(
        &self,
        form_key: &str,
    ) -> Result<(usize, usize), Box<dyn Error + Send + Sync>>;
    /// Sets a submission's status, only when it belongs to `form_key`.
    async fn set_form_submission_status(
        &self,
        form_key: &str,
        id: &str,
        status: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Deletes a submission, only when it belongs to `form_key`.
    /// Deletes the submission together with every delivery that carries it, pending ones included.
    async fn delete_form_submission(
        &self,
        form_key: &str,
        id: &str,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Deletes delivered and failed deliveries last updated before `updated_before`. Pending
    /// deliveries are never purged. Returns how many rows were removed.
    async fn purge_webhook_deliveries(
        &self,
        updated_before: i64,
    ) -> Result<usize, Box<dyn Error + Send + Sync>>;
    async fn list_applied_migrations(
        &self,
    ) -> Result<Vec<AppliedMigration>, Box<dyn Error + Send + Sync>>;
    async fn record_migration(
        &self,
        migration: &AppliedMigration,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Writes every rewrite in order and records the migration, in one transaction. Returns
    /// `Ok(false)` and writes nothing when any rewrite finds its record or translation at a
    /// different revision, so a migration is either applied whole or not at all.
    async fn apply_migration(
        &self,
        migration: &AppliedMigration,
        rewrites: &[MigrationRewrite],
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Acquires an exclusive migration lease for `owner` until `expires_at` (Unix seconds).
    /// Returns `Ok(true)` if the lease was free or expired at `now`; `Ok(false)` if another
    /// live runner currently holds it.
    async fn acquire_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Releases the migration lease only if `owner` still holds it.
    async fn release_migration_lock(&self, owner: &str)
        -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Rewrites a record's draft data and (when present) its published revision snapshot
    /// in place during an explicit schema data migration (ADR 0016). Returns `false`
    /// without writing when the record is no longer at `expected_revision`.
    async fn rewrite_record_snapshots(
        &self,
        id: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
        draft_references: &[RelationReference],
        published_references: &[RelationReference],
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Rewrites a translation row's draft and published overlay snapshots in place
    /// during an explicit schema data migration (ADR 0016).
    async fn rewrite_translation_snapshots(
        &self,
        record_id: &str,
        locale: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Applies a content import bundle (record creates/updates, publication snapshots,
    /// translations, relation checks, optional prunes, and slug claims) in one transaction.
    /// Any error on any item rolls back the entire bundle.
    async fn apply_content_bundle(
        &self,
        records: &[ImportBundleRecord],
        prune_ids: &[String],
    ) -> Result<ImportBundleOutcome, Box<dyn Error + Send + Sync>>;
    /// Distinct `record_type` keys present among non-trashed records, sorted ascending.
    async fn list_record_types(&self) -> Result<Vec<String>, Box<dyn Error + Send + Sync>>;
    /// Every persisted row in `slug_claims`, sorted deterministically for offline verification.
    async fn list_slug_claims(&self) -> Result<Vec<StoredSlugClaim>, Box<dyn Error + Send + Sync>>;
    /// Every persisted row in the full-text search index, sorted deterministically for verification.
    async fn list_search_index_entries(
        &self,
    ) -> Result<Vec<StoredSearchEntry>, Box<dyn Error + Send + Sync>>;
    /// Looks up a previously stored idempotent mutation outcome by scoped key (ADR 0094).
    async fn get_idempotency_key(
        &self,
        scope_key: &str,
    ) -> Result<Option<IdempotencyRecord>, Box<dyn Error + Send + Sync>>;
    /// Persists an idempotent mutation outcome; first writer wins on duplicate `scope_key`.
    async fn store_idempotency_key(
        &self,
        record: &IdempotencyRecord,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Atomically claims an `Idempotency-Key` slot before running a mutation.
    ///
    /// Inserts an in-progress row (`status_code = 0`) when free or when a prior in-flight claim
    /// has expired past [`IDEMPOTENCY_IN_PROGRESS_TTL_SECS`]. Concurrent callers with the same
    /// key and hash receive [`IdempotencyClaim::InProgress`]; different hashes receive
    /// [`IdempotencyClaim::Conflict`]; completed keys return [`IdempotencyClaim::Replay`].
    async fn claim_idempotency_key(
        &self,
        scope_key: &str,
        request_hash: &str,
        now_unix: i64,
    ) -> Result<IdempotencyClaim, Box<dyn Error + Send + Sync>>;
    /// Releases an in-progress (`status_code = 0`) idempotency claim after a failed mutation.
    /// Never removes a completed (`status_code > 0`) entry.
    async fn release_idempotency_key(
        &self,
        scope_key: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Updates the cached response payload for an already-claimed or committed idempotency key.
    async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        status_code: u16,
        response_body: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    /// Reads all published records (plus unpublished bases with published translations), their
    /// publication metadata, and their translations for `record_types` in a single consistent
    /// database transaction.
    async fn published_manifest_snapshot(
        &self,
        record_types: &[String],
    ) -> Result<PublishedManifestSnapshot, Box<dyn Error + Send + Sync>>;
}

pub async fn create_repository(
    database_url: &str,
) -> Result<Box<dyn Repository>, Box<dyn Error + Send + Sync>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let repo = postgres::PostgresRepository::connect(database_url).await?;
        Ok(Box::new(repo))
    } else {
        // Default to SQLite
        let repo = sqlite::SqliteRepository::connect(database_url).await?;
        Ok(Box::new(repo))
    }
}

/// Opens the configured database in strict read-only mode without running schema
/// initialisation, DDL statements, WAL mode changes, or startup backfills.
pub async fn create_readonly_repository(
    database_url: &str,
) -> Result<Box<dyn Repository>, Box<dyn Error + Send + Sync>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let repo = postgres::PostgresRepository::connect_readonly(database_url).await?;
        Ok(Box::new(repo))
    } else {
        let repo = sqlite::SqliteRepository::connect_readonly(database_url).await?;
        Ok(Box::new(repo))
    }
}

#[cfg(test)]
async fn verify_singleton_creation(first: &dyn Repository, second: &dyn Repository) {
    let record = CreateRecord {
        record_type: format!("singleton_{}", std::process::id()),
        data: serde_json::json!({"name": "Project"}),
        locale: None,
        base_id: None,
        created_by: None,
    };
    let (a, b) = tokio::join!(
        first.create_checked(&record, Vec::new(), true, None, None),
        second.create_checked(&record, Vec::new(), true, None, None)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let error = if let Err(error) = a {
        error
    } else {
        b.unwrap_err()
    };
    assert!(error.downcast_ref::<SingletonExists>().is_some());
    assert_eq!(
        first.list(&record.record_type, 2, 0).await.unwrap().len(),
        1
    );
}

#[cfg(test)]
async fn verify_concurrent_parent_updates(first: &dyn Repository, second: &dyn Repository) {
    let record = CreateRecord {
        record_type: "topics".to_owned(),
        data: serde_json::json!({}),
        locale: None,
        base_id: None,
        created_by: None,
    };
    let a = first.create(&record).await.unwrap();
    let b = first.create(&record).await.unwrap();
    let update = |id: &str| UpdateRecord {
        data: serde_json::json!({"parent": id}),
    };
    let parent = |id: &str| HierarchyParent {
        vocabulary: record.record_type.clone(),
        field: "parent",
        target_id: id.to_owned(),
    };
    let a_update = update(&b.id);
    let b_update = update(&a.id);
    let (a_result, b_result) = tokio::join!(
        first.update_checked(&a.id, &a_update, Vec::new(), Some(parent(&b.id))),
        second.update_checked(&b.id, &b_update, Vec::new(), Some(parent(&a.id))),
    );
    let error = match (a_result, b_result) {
        (Ok(_), Err(error)) | (Err(error), Ok(_)) => error,
        (a, b) => panic!("expected exactly one write to succeed: {a:?}, {b:?}"),
    };
    assert!(error.is::<HierarchyCycle>(), "{error}");
}

#[cfg(test)]
async fn verify_scheduled_parent_remains_in_the_graph(repository: &dyn Repository) {
    let source = CreateRecord {
        record_type: "scheduled_topics".to_owned(),
        data: serde_json::json!({}),
        locale: None,
        base_id: None,
        created_by: None,
    };
    let a = repository.create(&source).await.unwrap();
    let b = repository.create(&source).await.unwrap();
    let parent = |id: &str| HierarchyParent {
        vocabulary: source.record_type.clone(),
        field: "parent",
        target_id: id.to_owned(),
    };
    let b_update = repository
        .update_checked(
            &b.id,
            &UpdateRecord {
                data: serde_json::json!({"parent": a.id}),
            },
            Vec::new(),
            Some(parent(&a.id)),
        )
        .await
        .unwrap();
    assert!(repository
        .change_schedule(
            &b.id,
            ScheduleChange {
                version: 0,
                revision: b_update.revision,
                publish_at: Some(60),
                unpublish_at: None,
            },
            Vec::new()
        )
        .await
        .unwrap());
    let b_update = repository
        .update(
            &b.id,
            &UpdateRecord {
                data: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let a_update = UpdateRecord {
        data: serde_json::json!({"parent": b.id}),
    };
    let error = repository
        .update_checked(&a.id, &a_update, Vec::new(), Some(parent(&b.id)))
        .await
        .unwrap_err();
    assert!(error.is::<HierarchyCycle>(), "{error}");

    assert!(repository
        .change_schedule(
            &b.id,
            ScheduleChange {
                version: 1,
                revision: b_update.revision,
                publish_at: None,
                unpublish_at: None,
            },
            Vec::new()
        )
        .await
        .unwrap());
    repository
        .update_checked(&a.id, &a_update, Vec::new(), Some(parent(&b.id)))
        .await
        .unwrap();
    repository
        .check_vocabulary_hierarchy(&source.record_type, "parent")
        .await
        .unwrap();
}

#[cfg(test)]
async fn verify_reference_guard_across_connections(
    writer: &dyn Repository,
    deleter: &dyn Repository,
) {
    use serde_json::json;

    fn document(record_type: &str, data: Value) -> CreateRecord {
        CreateRecord {
            record_type: record_type.to_string(),
            data,
            locale: None,
            base_id: None,
            created_by: None,
        }
    }

    fn inspector(target: &str) -> ReferenceInspector {
        let target = target.to_string();
        Box::new(move |target_type, source_type, data| {
            (target_type == "race_targets"
                && source_type == "race_hosts"
                && data["related"] == target)
                .then(|| "related".to_string())
        })
    }

    fn references(target: &str) -> Vec<RelationReference> {
        vec![RelationReference {
            path: "related".to_string(),
            target_type: "race_targets".to_string(),
            target_id: target.to_string(),
            filter: serde_json::Map::new(),
        }]
    }

    let target = writer
        .create(&document("race_targets", json!({})))
        .await
        .unwrap();
    let source = writer
        .create_with_references(
            &document("race_hosts", json!({"related": target.id})),
            references(&target.id),
        )
        .await
        .unwrap();
    assert!(writer.publish(&source.id).await.unwrap());
    writer
        .update(&source.id, &UpdateRecord { data: json!({}) })
        .await
        .unwrap();
    let error = deleter
        .delete_with_reference_check(&target.id, Some(inspector(&target.id)))
        .await
        .unwrap_err();
    let conflict = error.downcast_ref::<InboundReference>().unwrap();
    assert!(conflict.published);
    assert_eq!(conflict.record_id, source.id);
    assert_eq!(conflict.field_path, "related");
    assert!(writer.unpublish(&source.id).await.unwrap());
    assert!(deleter
        .delete_with_reference_check(&target.id, Some(inspector(&target.id)))
        .await
        .unwrap());
    assert!(writer.delete(&source.id).await.unwrap());

    for update in [false, true] {
        for _ in 0..5 {
            let target = writer
                .create(&document("race_targets", json!({})))
                .await
                .unwrap();
            let source = if update {
                Some(
                    writer
                        .create(&document("race_hosts", json!({})))
                        .await
                        .unwrap(),
                )
            } else {
                None
            };
            let save = async {
                let data = json!({"related": target.id});
                if let Some(source) = &source {
                    writer
                        .update_with_references(
                            &source.id,
                            &UpdateRecord { data },
                            references(&target.id),
                        )
                        .await
                } else {
                    writer
                        .create_with_references(
                            &document("race_hosts", data),
                            references(&target.id),
                        )
                        .await
                }
            };
            let delete =
                deleter.delete_with_reference_check(&target.id, Some(inspector(&target.id)));
            let (save, delete) = tokio::join!(save, delete);
            match (save, delete) {
                (Ok(saved), Err(error)) => {
                    assert!(error.is::<InboundReference>(), "{error}");
                    assert_eq!(saved.data["related"], target.id);
                    assert!(deleter.read(&target.id).await.unwrap().is_some());
                    assert!(writer.delete(&saved.id).await.unwrap());
                    assert!(deleter.delete(&target.id).await.unwrap());
                }
                (Err(error), Ok(true)) => {
                    assert!(error.is::<InvalidReference>(), "{error}");
                    assert!(writer.read(&target.id).await.unwrap().is_none());
                    if let Some(source) = source {
                        assert_eq!(
                            writer.read(&source.id).await.unwrap().unwrap().data,
                            json!({})
                        );
                        assert!(writer.delete(&source.id).await.unwrap());
                    }
                }
                outcome => panic!("write and delete must have exactly one winner: {outcome:?}"),
            }
        }
    }
}

/// Shared lifecycle check for both backends.
#[cfg(test)]
pub(crate) async fn check_publication_lifecycle(repo: &dyn Repository) {
    use serde_json::json;
    async fn state(repo: &dyn Repository, id: String) -> Publication {
        let mut states = repo.publication(std::slice::from_ref(&id)).await.unwrap();
        states.remove(&id).unwrap()
    }
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "One"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = record.id.clone();
    let draft = state(repo, id.clone()).await;
    assert_eq!(draft.status, PublicationStatus::Draft);
    assert_eq!(draft.first_published_at, None);

    assert!(repo.publish(&id).await.unwrap());
    let published_revision = repo.read_published(&id).await.unwrap().unwrap();
    let published = state(repo, id.clone()).await;
    assert_eq!(published.status, PublicationStatus::Published);
    let first = published.first_published_at.clone().unwrap();
    assert_eq!(published.last_published_at.as_deref(), Some(first.as_str()));

    let update = UpdateRecord {
        data: json!({"title": "Two"}),
    };
    let previous_draft = repo.update(&id, &update).await.unwrap();
    let latest_draft = repo.update(&id, &update).await.unwrap();
    assert!(!repo
        .publish_revision(&id, Some(previous_draft.revision))
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(&id).await.unwrap().unwrap().revision,
        published_revision.revision
    );
    assert_eq!(
        state(repo, id.clone()).await.status,
        PublicationStatus::Changed
    );

    assert!(repo.discard_draft(&id).await.unwrap());
    let after_discard = repo.read_published(&id).await.unwrap().unwrap();
    assert_eq!(after_discard.revision, published_revision.revision);
    assert_eq!(after_discard.updated_at, published_revision.updated_at);
    assert_eq!(
        repo.read(&id).await.unwrap().unwrap().data,
        json!({"title": "One"})
    );
    assert_eq!(
        state(repo, id.clone()).await.status,
        PublicationStatus::Published
    );
    let fresh_draft = repo.update(&id, &update).await.unwrap();
    assert!(fresh_draft.revision > latest_draft.revision);
    assert!(repo
        .publish_revision(&id, Some(fresh_draft.revision))
        .await
        .unwrap());

    assert!(repo.unpublish(&id).await.unwrap());
    let unpublished = state(repo, id.clone()).await;
    assert_eq!(unpublished.status, PublicationStatus::Draft);
    assert_eq!(
        unpublished.first_published_at.as_deref(),
        Some(first.as_str())
    );
    assert!(!repo.discard_draft(&id).await.unwrap());

    assert!(repo.publish(&id).await.unwrap());
    let republished = state(repo, id.clone()).await;
    assert_eq!(
        republished.first_published_at.as_deref(),
        Some(first.as_str())
    );
    assert!(
        republished
            .last_published_at
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= first.parse().unwrap()
    );
    assert!(repo
        .publication(&["missing".into()])
        .await
        .unwrap()
        .is_empty());
}

/// A review-gated scheduled publish applies only while the scheduled revision is approved at the
/// moment of the write, so a revoked approval between the check and the apply is not published.
#[cfg(test)]
pub(crate) async fn check_scheduled_publish_needs_approval_at_apply(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Live"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = record.id.as_str();
    assert!(repo.publish(id).await.unwrap());
    let edited = repo
        .update(
            id,
            &UpdateRecord {
                data: json!({"title": "Pending"}),
            },
        )
        .await
        .unwrap();
    let state = repo
        .publication(&[id.to_string()])
        .await
        .unwrap()
        .remove(id)
        .unwrap();
    assert!(repo
        .change_schedule(
            id,
            ScheduleChange {
                version: state.schedule.version,
                revision: edited.revision,
                publish_at: Some(500),
                unpublish_at: None,
            },
            Vec::new(),
        )
        .await
        .unwrap());
    let review = |status| ReviewState {
        record_id: id.to_string(),
        revision: edited.revision,
        status,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "1".into(),
    };
    repo.set_review_state(&review(ReviewStatus::Approved), Vec::new())
        .await
        .unwrap();
    let due = repo.due_publications(500, 10).await.unwrap();
    assert_eq!(due.len(), 1);

    // Approval is withdrawn after the due list was read: the apply must refuse.
    repo.set_review_state(&review(ReviewStatus::InReview), Vec::new())
        .await
        .unwrap();
    assert!(!repo
        .apply_due_publication(&due[0], 500, Vec::new(), None, Vec::new(), true)
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "Live"})
    );
    assert!(repo.publication(&[id.to_string()]).await.unwrap()[id]
        .schedule
        .is_active());

    // Approved again: the same schedule applies.
    repo.set_review_state(&review(ReviewStatus::Approved), Vec::new())
        .await
        .unwrap();
    assert!(repo
        .apply_due_publication(&due[0], 500, Vec::new(), None, Vec::new(), true)
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "Pending"})
    );
}

/// A review-gated publish applies only while the review of the revision it names is approved,
/// checked in the same write, so an approval withdrawn after the application's check is not used.
#[cfg(test)]
pub(crate) async fn check_publish_needs_approval_at_write(repo: &dyn Repository) {
    use serde_json::json;
    let created = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "First"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = created.id.as_str();
    let review = |revision, status| ReviewState {
        record_id: id.to_string(),
        revision,
        status,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "1".into(),
    };
    repo.set_review_state(
        &review(created.revision, ReviewStatus::Approved),
        Vec::new(),
    )
    .await
    .unwrap();
    assert!(repo
        .publish_checked(
            id,
            Some(created.revision),
            Vec::new(),
            None,
            Vec::new(),
            true
        )
        .await
        .unwrap());

    let edited = repo
        .update(
            id,
            &UpdateRecord {
                data: json!({"title": "Second"}),
            },
        )
        .await
        .unwrap();
    repo.set_review_state(&review(edited.revision, ReviewStatus::InReview), Vec::new())
        .await
        .unwrap();
    assert!(!repo
        .publish_checked(
            id,
            Some(edited.revision),
            Vec::new(),
            None,
            Vec::new(),
            true
        )
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "First"}),
        "an unapproved revision went live"
    );

    // Without a named revision the approval cannot be established, so the publish is refused.
    repo.set_review_state(&review(edited.revision, ReviewStatus::Approved), Vec::new())
        .await
        .unwrap();
    assert!(!repo
        .publish_checked(id, None, Vec::new(), None, Vec::new(), true)
        .await
        .unwrap());
    assert!(repo
        .publish_checked(
            id,
            Some(edited.revision),
            Vec::new(),
            None,
            Vec::new(),
            true
        )
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "Second"})
    );
}

/// A request is written only while the review it was based on is still stored, so a decision
/// made after the request read the review is not overwritten by it.
#[cfg(test)]
pub(crate) async fn check_trash_clears_review(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Reviewed"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let waiting = ReviewState {
        record_id: record.id.clone(),
        revision: record.revision,
        status: ReviewStatus::InReview,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "10".into(),
    };
    assert!(repo
        .request_review_state(&waiting, None, Vec::new())
        .await
        .unwrap());
    let mut approved = waiting.clone();
    approved.status = ReviewStatus::Approved;
    approved.decided_by = Some("editor".into());
    approved.updated_at = "11".into();

    assert!(repo
        .trash_checked(&record.id, None, None, Vec::new())
        .await
        .unwrap());
    // The trash takes the review with it, so nothing is left to approve.
    assert!(repo.review_state(&record.id).await.unwrap().is_none());
    // A decision that reads the review before the trash and writes after it is refused.
    assert!(!repo
        .decide_review_state(&approved, Vec::new())
        .await
        .unwrap());
    assert!(repo.review_state(&record.id).await.unwrap().is_none());

    // After a restore the approval does not come back; the record must be requested again.
    assert!(repo
        .restore_checked(&record.id, Vec::new(), false, None)
        .await
        .unwrap());
    assert!(repo.review_state(&record.id).await.unwrap().is_none());
    assert!(!repo
        .decide_review_state(&approved, Vec::new())
        .await
        .unwrap());
}

#[cfg(test)]
pub(crate) async fn check_request_review_is_conditional(repo: &dyn Repository) {
    // A review needs a live record to attach to.
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: serde_json::json!({"title": "Requested"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let waiting = ReviewState {
        record_id: record.id.clone(),
        revision: 3,
        status: ReviewStatus::InReview,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "10".into(),
    };
    // No review stored yet: the first request lands, a second one that also expected none does not.
    assert!(repo
        .request_review_state(&waiting, None, Vec::new())
        .await
        .unwrap());
    assert!(!repo
        .request_review_state(&waiting, None, Vec::new())
        .await
        .unwrap());

    // A request that read `waiting` and an approval that lands before the request writes:
    // the stale request is refused and the approval stands.
    let mut approved = waiting.clone();
    approved.status = ReviewStatus::Approved;
    approved.decided_by = Some("editor".into());
    approved.updated_at = "11".into();
    assert!(repo
        .decide_review_state(&approved, Vec::new())
        .await
        .unwrap());
    let mut again = waiting.clone();
    again.updated_at = "12".into();
    assert!(!repo
        .request_review_state(&again, Some(&waiting), Vec::new())
        .await
        .unwrap());
    let stored = repo.review_state(&record.id).await.unwrap().unwrap();
    assert_eq!(stored.status, ReviewStatus::Approved);
    assert_eq!(stored.decided_by.as_deref(), Some("editor"));

    // Read again after the decision: the request lands and replaces it.
    assert!(repo
        .request_review_state(&again, Some(&approved), Vec::new())
        .await
        .unwrap());
    assert_eq!(
        repo.review_state(&record.id).await.unwrap().unwrap().status,
        ReviewStatus::InReview
    );
}

/// Discarding the draft drops a scheduled publish of the discarded revision, and keeps a scheduled
/// unpublish of the live revision.
#[cfg(test)]
pub(crate) async fn check_discard_drops_only_the_scheduled_publish(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Live"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = record.id.as_str();
    assert!(repo.publish(id).await.unwrap());
    let edited = repo
        .update(
            id,
            &UpdateRecord {
                data: json!({"title": "Pending"}),
            },
        )
        .await
        .unwrap();
    let state = repo
        .publication(&[id.to_string()])
        .await
        .unwrap()
        .remove(id)
        .unwrap();
    assert!(repo
        .change_schedule(
            id,
            ScheduleChange {
                version: state.schedule.version,
                revision: edited.revision,
                publish_at: Some(500),
                unpublish_at: Some(900),
            },
            Vec::new(),
        )
        .await
        .unwrap());
    assert!(repo.discard_draft(id).await.unwrap());
    let after = repo
        .publication(&[id.to_string()])
        .await
        .unwrap()
        .remove(id)
        .unwrap();
    assert_eq!(
        after.schedule.publish_at, None,
        "discard left the scheduled publish"
    );
    assert_eq!(
        after.schedule.revision, None,
        "discard left the scheduled revision"
    );
    assert_eq!(
        after.schedule.unpublish_at,
        Some(900),
        "discard dropped the live unpublish"
    );
    assert!(repo.due_publications(500, 10).await.unwrap().is_empty());
}

/// Shared scheduling check for both backends (ADR 0047).
#[cfg(test)]
pub(crate) async fn check_schedule_lifecycle(repo: &dyn Repository) {
    use serde_json::json;
    async fn state(repo: &dyn Repository, id: &str) -> Publication {
        let mut states = repo.publication(&[id.to_string()]).await.unwrap();
        states.remove(id).unwrap()
    }
    async fn create(repo: &dyn Repository, title: &str) -> Record {
        repo.create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": title}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap()
    }
    let change = |state: &Publication, publish_at, unpublish_at| ScheduleChange {
        version: state.schedule.version,
        revision: state.draft_revision,
        publish_at,
        unpublish_at,
    };

    // Scheduling pins the saved draft; a later edit is not what goes live.
    let record = create(repo, "Pinned").await;
    let id = record.id.as_str();
    let before = state(repo, id).await;
    assert!(repo
        .change_schedule(id, change(&before, Some(100), Some(200)), Vec::new())
        .await
        .unwrap());
    let scheduled = state(repo, id).await;
    assert!(scheduled.schedule.is_active());
    assert_eq!(scheduled.schedule.revision, Some(before.draft_revision));
    // A stale schedule version is rejected.
    assert!(!repo
        .change_schedule(id, change(&before, Some(150), None), Vec::new())
        .await
        .unwrap());
    repo.update(
        id,
        &UpdateRecord {
            data: json!({"title": "Later edit"}),
        },
    )
    .await
    .unwrap();
    assert!(repo.due_publications(99, 10).await.unwrap().is_empty());

    let due = repo.due_publications(100, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(!due[0].expires);
    assert_eq!(due[0].data, Some(json!({"title": "Pinned"})));
    assert!(repo
        .apply_due_publication(&due[0], 100, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap());
    // Applying the same action twice does nothing.
    assert!(!repo
        .apply_due_publication(&due[0], 100, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap());
    let published = repo.read_published(id).await.unwrap().unwrap();
    assert_eq!(published.data, json!({"title": "Pinned"}));
    let live = state(repo, id).await;
    assert_eq!(live.status, PublicationStatus::Changed);
    assert_eq!(live.first_published_at.as_deref(), Some("100"));
    assert_eq!(live.schedule.publish_at, None);
    assert_eq!(live.schedule.unpublish_at, Some(200));

    let due = repo.due_publications(200, 10).await.unwrap();
    assert!(due[0].expires);
    assert!(repo
        .apply_due_publication(&due[0], 200, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap());
    assert!(repo.read_published(id).await.unwrap().is_none());
    assert!(!state(repo, id).await.schedule.is_active());

    // When both deadlines passed during downtime, expiry wins and nothing goes live.
    let late = create(repo, "Late").await;
    let initial = state(repo, &late.id).await;
    repo.change_schedule(&late.id, change(&initial, Some(300), Some(400)), Vec::new())
        .await
        .unwrap();
    let due = repo.due_publications(500, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(due[0].expires);
    repo.apply_due_publication(&due[0], 500, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap();
    let after = state(repo, &late.id).await;
    assert_eq!(after.status, PublicationStatus::Draft);
    assert_eq!(after.first_published_at, None);

    // A failed action is kept for the editor and no longer retried.
    let failing = create(repo, "Failing").await;
    let initial = state(repo, &failing.id).await;
    repo.change_schedule(&failing.id, change(&initial, Some(600), None), Vec::new())
        .await
        .unwrap();
    let due = repo.due_publications(600, 10).await.unwrap();
    repo.fail_due_publication(&due[0], "title: required")
        .await
        .unwrap();
    assert_eq!(
        state(repo, &failing.id).await.schedule.error.as_deref(),
        Some("title: required")
    );
    assert!(repo.due_publications(700, 10).await.unwrap().is_empty());

    // Publish now cancels the schedule; an expiry alone needs a published record.
    let current = state(repo, &failing.id).await;
    assert!(!repo
        .change_schedule(&failing.id, change(&current, None, Some(900)), Vec::new())
        .await
        .unwrap());
    repo.publish(&failing.id).await.unwrap();
    let current = state(repo, &failing.id).await;
    assert!(!current.schedule.is_active());
    assert_eq!(current.schedule.error, None);
    assert!(repo
        .change_schedule(&failing.id, change(&current, None, Some(900)), Vec::new())
        .await
        .unwrap());
}

#[cfg(test)]
pub(crate) async fn verify_auth_lifecycle(repo: &dyn Repository) {
    let admin = User {
        email: None,
        id: "u-admin".into(),
        username: "admin".into(),
        password_hash: "hash-1".into(),
        role: Role::Admin,
        active: true,
        created_at: "10".into(),
        updated_at: "10".into(),
    };
    assert!(repo.bootstrap_admin(&admin).await.unwrap());
    // Second bootstrap is a no-op and never overwrites credentials.
    let second_boot = User {
        email: None,
        id: "u-other".into(),
        username: "other".into(),
        password_hash: "hash-2".into(),
        role: Role::Admin,
        active: true,
        created_at: "11".into(),
        updated_at: "11".into(),
    };
    assert!(!repo.bootstrap_admin(&second_boot).await.unwrap());
    assert_eq!(repo.count_users().await.unwrap(), 1);

    // Duplicate username rejected.
    let dup = repo.create_user(&admin).await;
    assert!(dup
        .unwrap_err()
        .downcast_ref::<AuthError>()
        .is_some_and(|error| matches!(error, AuthError::UsernameTaken(_))));

    // Last active admin cannot be demoted or disabled.
    assert!(repo
        .update_user("u-admin", Role::Editor, true, "12")
        .await
        .unwrap_err()
        .downcast_ref::<AuthError>()
        .is_some_and(|error| matches!(error, AuthError::LastActiveAdmin)));
    assert!(repo
        .update_user("u-admin", Role::Admin, false, "12")
        .await
        .unwrap_err()
        .downcast_ref::<AuthError>()
        .is_some_and(|error| matches!(error, AuthError::LastActiveAdmin)));

    // Create editor and session, verify expiry and revocation on deactivation.
    let editor = User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash-ed".into(),
        role: Role::Editor,
        active: true,
        created_at: "12".into(),
        updated_at: "12".into(),
    };
    repo.create_user(&editor).await.unwrap();
    repo.create_session(&Session {
        token_hash: "sess-hash".into(),
        user_id: "u-editor".into(),
        csrf_token: "csrf-1".into(),
        expires_at: 100,
        created_at: 50,
    })
    .await
    .unwrap();
    assert!(repo.get_session("sess-hash", 99).await.unwrap().is_some());
    assert!(repo.get_session("sess-hash", 100).await.unwrap().is_none());

    // API token lookup and revocation.
    repo.create_api_token(&ApiToken {
        id: "tok-1".into(),
        user_id: "u-editor".into(),
        name: "CI".into(),
        token_hash: "tok-hash".into(),
        created_at: "12".into(),
        revoked_at: None,
    })
    .await
    .unwrap();
    assert_eq!(
        repo.get_user_by_api_token("tok-hash")
            .await
            .unwrap()
            .unwrap()
            .username,
        "editor"
    );

    // Deactivating editor revokes sessions and blocks API tokens.
    repo.update_user("u-editor", Role::Editor, false, "13")
        .await
        .unwrap();
    assert!(repo.get_session("sess-hash", 60).await.unwrap().is_none());
    assert!(repo
        .get_user_by_api_token("tok-hash")
        .await
        .unwrap()
        .is_none());

    // Re-activating does not bring the deactivated token back: it stays ended.
    repo.update_user("u-editor", Role::Editor, true, "14")
        .await
        .unwrap();
    assert!(repo
        .get_user_by_api_token("tok-hash")
        .await
        .unwrap()
        .is_none());
    assert!(!repo.revoke_api_token("tok-1", "15").await.unwrap());

    // Operator recovery promotes/activates and resets password.
    let recovered = repo
        .recover_admin("u-rec", "editor", "hash-recovered", "16")
        .await
        .unwrap();
    assert_eq!(recovered.role, Role::Admin);
    assert!(recovered.active);
    assert_eq!(recovered.password_hash, "hash-recovered");
}

/// Contract for the paths added in 0.44 and 0.45, run against every backend so that
/// SQLite and PostgreSQL cannot drift apart.
#[cfg(test)]
pub(crate) async fn verify_recent_storage_paths(repo: &dyn Repository) {
    // Webhook deliveries: queued, due, written back, and kept in history.
    let now = 1_000;
    let delivery = WebhookDelivery {
        subject: None,
        id: 0,
        webhook: "rebuild".into(),
        url: "https://hooks.example.com/x".into(),
        event: "record.published".into(),
        body: "{}".into(),
        signature: Some("abc".into()),
        signature_v2: None,
        signed_at: None,
        status: "pending".into(),
        attempts: 0,
        last_error: None,
        next_attempt_at: now,
        created_at: now,
        updated_at: now,
    };
    let id = repo.enqueue_webhook_delivery(&delivery).await.unwrap();
    assert!(id > 0);
    let due = repo.due_webhook_deliveries(now, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].signature.as_deref(), Some("abc"));
    assert!(repo
        .due_webhook_deliveries(now - 1, 10)
        .await
        .unwrap()
        .is_empty());

    let mut done = due[0].clone();
    done.status = "delivered".into();
    done.attempts = 1;
    repo.save_webhook_delivery(&done).await.unwrap();
    assert!(repo
        .due_webhook_deliveries(now + 1_000, 10)
        .await
        .unwrap()
        .is_empty());
    let history = repo.recent_webhook_deliveries(5).await.unwrap();
    assert_eq!(history[0].status, "delivered");
    assert_eq!(history[0].attempts, 1);

    // Conditional review decision: only the first writer from `in_review` wins.
    // The review needs a live record to attach to.
    let reviewed = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: serde_json::json!({"title": "Review"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let waiting = ReviewState {
        record_id: reviewed.id.clone(),
        revision: 1,
        status: ReviewStatus::InReview,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "1".into(),
    };
    repo.set_review_state(&waiting, Vec::new()).await.unwrap();
    let mut first = waiting.clone();
    first.status = ReviewStatus::Approved;
    first.decided_by = Some("editor".into());
    assert!(repo.decide_review_state(&first, Vec::new()).await.unwrap());
    let mut late = waiting.clone();
    late.status = ReviewStatus::Rejected;
    late.decided_by = Some("second".into());
    assert!(!repo.decide_review_state(&late, Vec::new()).await.unwrap());
    let stored = repo.review_state(&reviewed.id).await.unwrap().unwrap();
    assert_eq!(stored.status, ReviewStatus::Approved);
    assert_eq!(stored.decided_by.as_deref(), Some("editor"));
}

/// Storage contract for slug prefiltering: the live records whose text contains a value,
/// in any draft, published revision or translation, and nothing else.
#[cfg(test)]
pub(crate) async fn verify_record_ids_mentioning(repo: &dyn Repository) {
    use serde_json::json;
    let draft_only = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "A", "slug": "needle-draft"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let translated = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "B", "slug": "other"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_translation(
        &translated.id,
        "pl",
        &json!({"slug": "needle-pl"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    assert!(repo
        .publish_translation(&translated.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap());
    let unrelated = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "C", "slug": "elsewhere"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let ids = repo.record_ids_mentioning("pages", "needle").await.unwrap();
    assert!(ids.contains(&draft_only.id), "{ids:?}");
    assert!(ids.contains(&translated.id), "{ids:?}");
    assert!(!ids.contains(&unrelated.id), "{ids:?}");
    assert!(repo
        .record_ids_mentioning("articles", "needle")
        .await
        .unwrap()
        .is_empty());
}

/// Storage contract for schema migrations: a migration is one transaction. If any rewrite
/// is stale none is written and the migration is not recorded; when all are current, all are
/// written and the migration is recorded. Runs against every backend.
/// Stores the deliveries of a change with the change: a refused change stores none, an
/// applied one stores exactly its own rows. Shared by every backend's test module.
/// API tokens end with a password reset and with deactivation, and stay ended when the
/// account is reactivated. Shared by every backend's test module.
#[cfg(test)]
pub(crate) async fn verify_api_tokens_end_with_reset_and_deactivation(repo: &dyn Repository) {
    use crate::auth::{ApiToken, Role, User};
    let user = repo
        .create_user(&User {
            id: "u-token".into(),
            username: "tokenuser".into(),
            email: None,
            password_hash: "hash".into(),
            role: Role::Editor,
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
    repo.create_api_token(&ApiToken {
        id: "t-1".into(),
        user_id: user.id.clone(),
        name: "ci".into(),
        token_hash: "hash-of-ci".into(),
        created_at: "1".into(),
        revoked_at: None,
    })
    .await
    .unwrap();
    assert!(repo
        .get_user_by_api_token("hash-of-ci")
        .await
        .unwrap()
        .is_some());

    repo.reset_user_password(&user.id, "new-hash", "2")
        .await
        .unwrap();
    assert!(
        repo.get_user_by_api_token("hash-of-ci")
            .await
            .unwrap()
            .is_none(),
        "a password reset must end API tokens"
    );

    repo.create_api_token(&ApiToken {
        id: "t-2".into(),
        user_id: user.id.clone(),
        name: "after".into(),
        token_hash: "hash-of-after".into(),
        created_at: "3".into(),
        revoked_at: None,
    })
    .await
    .unwrap();
    repo.update_user(&user.id, Role::Editor, false, "4")
        .await
        .unwrap();
    repo.update_user(&user.id, Role::Editor, true, "5")
        .await
        .unwrap();
    assert!(
        repo.get_user_by_api_token("hash-of-after")
            .await
            .unwrap()
            .is_none(),
        "reactivation must not bring deactivated tokens back"
    );
}

/// The reset link and admin recovery end API tokens too, as an administrator reset does.
#[cfg(test)]
pub(crate) async fn verify_reset_link_and_recovery_end_api_tokens(repo: &dyn Repository) {
    use crate::auth::{ApiToken, PasswordReset, Role, User};
    repo.create_user(&User {
        id: "u-link".into(),
        username: "linkuser".into(),
        email: None,
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    repo.create_api_token(&ApiToken {
        id: "t-link".into(),
        user_id: "u-link".into(),
        name: "ci".into(),
        token_hash: "hash-of-link".into(),
        created_at: "1".into(),
        revoked_at: None,
    })
    .await
    .unwrap();
    repo.create_password_reset(&PasswordReset {
        token_hash: "reset-link-token".into(),
        user_id: "u-link".into(),
        expires_at: 4_000_000_000,
        created_at: 1,
    })
    .await
    .unwrap();
    let consumed = repo
        .consume_password_reset("reset-link-token", 2, "new-hash", "2")
        .await
        .unwrap();
    assert_eq!(consumed.as_deref(), Some("u-link"));
    assert!(
        repo.get_user_by_api_token("hash-of-link")
            .await
            .unwrap()
            .is_none(),
        "a reset link must end API tokens"
    );

    repo.create_api_token(&ApiToken {
        id: "t-recover".into(),
        user_id: "u-link".into(),
        name: "after-reset".into(),
        token_hash: "hash-of-recover".into(),
        created_at: "3".into(),
        revoked_at: None,
    })
    .await
    .unwrap();
    repo.recover_admin("u-link", "linkuser", "recovered-hash", "4")
        .await
        .unwrap();
    assert!(
        repo.get_user_by_api_token("hash-of-recover")
            .await
            .unwrap()
            .is_none(),
        "recovery must end API tokens"
    );
}

#[cfg(test)]
pub(crate) async fn verify_schema_checkpoint_compare_and_set(repo: &dyn Repository) {
    // Starts from whatever the store holds, so it works on a shared database too.
    let stored = repo.get_metadata("schema_hash").await.unwrap();
    assert!(repo
        .set_schema_checkpoint_if(stored.as_deref(), "h1", "{\"v\":1}", "[]")
        .await
        .unwrap());
    // A checkpoint read from a state that is no longer stored is refused and writes nothing.
    assert!(!repo
        .set_schema_checkpoint_if(Some("never-stored"), "h2", "{\"v\":2}", "[\"x\"]")
        .await
        .unwrap());
    assert_eq!(
        repo.get_metadata("schema_hash").await.unwrap().as_deref(),
        Some("h1")
    );
    assert_eq!(
        repo.get_metadata("schema_forms").await.unwrap().as_deref(),
        Some("[]")
    );

    assert!(repo
        .set_schema_checkpoint_if(Some("h1"), "h2", "{\"v\":2}", "[\"x\"]")
        .await
        .unwrap());
    assert_eq!(
        repo.get_metadata("schema_hash").await.unwrap().as_deref(),
        Some("h2")
    );
    assert_eq!(
        repo.get_metadata("schema_definition")
            .await
            .unwrap()
            .as_deref(),
        Some("{\"v\":2}")
    );
    assert_eq!(
        repo.get_metadata("schema_forms").await.unwrap().as_deref(),
        Some("[\"x\"]")
    );

    assert!(!repo
        .set_schema_checkpoint_if(Some("h1"), "h3", "{}", "[]")
        .await
        .unwrap());
    assert_eq!(
        repo.get_metadata("schema_hash").await.unwrap().as_deref(),
        Some("h2")
    );
}

#[cfg(test)]
pub(crate) async fn verify_webhook_retention_and_submission_deletes(repo: &dyn Repository) {
    fn delivery(status: &str, updated_at: i64, subject: Option<&str>) -> WebhookDelivery {
        WebhookDelivery {
            subject: subject.map(str::to_owned),
            id: 0,
            webhook: "hook".into(),
            url: "https://hooks.example.test/x".into(),
            event: "record.published".into(),
            body: "{}".into(),
            signature: None,
            signature_v2: None,
            signed_at: None,
            status: status.into(),
            attempts: 1,
            last_error: None,
            next_attempt_at: 0,
            created_at: updated_at,
            updated_at,
        }
    }
    // Purge removes only terminal rows last updated before the cutoff.
    for row in [
        delivery("delivered", 10, None),
        delivery("failed", 20, None),
        delivery("pending", 30, None),
        delivery("delivered", 500, None),
    ] {
        repo.enqueue_webhook_delivery(&row).await.unwrap();
    }
    assert_eq!(repo.purge_webhook_deliveries(100).await.unwrap(), 2);
    let left = repo.recent_webhook_deliveries(50).await.unwrap();
    assert!(left
        .iter()
        .any(|d| d.status == "pending" && d.updated_at == 30));
    assert!(left
        .iter()
        .any(|d| d.status == "delivered" && d.updated_at == 500));
    assert!(!left
        .iter()
        .any(|d| d.updated_at == 10 || d.updated_at == 20));

    // Deleting a form submission deletes the deliveries that carry it, pending ones included.
    let submission = FormSubmission {
        id: "sub-retention".into(),
        form_key: "contact".into(),
        data: serde_json::json!({"email": "a@example.test"}),
        status: "unread".into(),
        submitted_at: "1".into(),
        ip_hash: None,
    };
    repo.create_form_submission(
        &submission,
        vec![delivery("pending", 40, Some("sub-retention"))],
    )
    .await
    .unwrap();
    assert!(repo
        .delete_form_submission("contact", "sub-retention")
        .await
        .unwrap());
    let after = repo.recent_webhook_deliveries(50).await.unwrap();
    assert!(!after
        .iter()
        .any(|d| d.subject.as_deref() == Some("sub-retention")));
    // The unrelated pending delivery is still there.
    assert!(after
        .iter()
        .any(|d| d.updated_at == 30 && d.status == "pending"));
}

#[cfg(test)]
pub(crate) async fn verify_outbox_commits_with_the_change(repo: &dyn Repository) {
    use crate::WebhookDelivery;
    use serde_json::json;
    let created = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Outbox"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let row = |webhook: &str| WebhookDelivery {
        subject: None,
        id: 0,
        webhook: webhook.into(),
        url: "http://127.0.0.1:9/hook".into(),
        event: "record.published".into(),
        body: "{}".into(),
        signature: None,
        signature_v2: None,
        signed_at: None,
        status: "pending".into(),
        attempts: 0,
        last_error: None,
        next_attempt_at: 0,
        created_at: 0,
        updated_at: 0,
    };
    // A stale expected revision is refused, and its delivery is not stored.
    assert!(!repo
        .publish_checked(
            &created.id,
            Some(created.revision + 1),
            Vec::new(),
            None,
            vec![row("stale")],
            false
        )
        .await
        .unwrap());
    assert!(repo
        .due_webhook_deliveries(i64::MAX, 10)
        .await
        .unwrap()
        .is_empty());
    // An applied publish stores its delivery with it.
    assert!(repo
        .publish_checked(
            &created.id,
            Some(created.revision),
            Vec::new(),
            None,
            vec![row("applied")],
            false
        )
        .await
        .unwrap());
    let due = repo.due_webhook_deliveries(i64::MAX, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].webhook, "applied");
}

#[cfg(test)]
pub(crate) async fn verify_migration_commits_all_or_none(repo: &dyn Repository) {
    use crate::{AppliedMigration, MigrationRewrite};
    use serde_json::json;
    let mut ids = Vec::new();
    for title in ["First", "Second"] {
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": title}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        ids.push((created.id, created.revision));
    }
    let applied = AppliedMigration {
        id: "0001_retitle".into(),
        checksum: "abc".into(),
        applied_at: "1".into(),
    };
    let stale = vec![
        MigrationRewrite::Record {
            id: ids[0].0.clone(),
            expected_revision: ids[0].1,
            expected_published: None,
            draft: json!({"title": "Renamed"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
        MigrationRewrite::Record {
            id: ids[1].0.clone(),
            expected_revision: ids[1].1 + 7,
            expected_published: None,
            draft: json!({"title": "Stale"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
    ];
    assert!(!repo.apply_migration(&applied, &stale).await.unwrap());
    assert_eq!(
        repo.read(&ids[0].0).await.unwrap().unwrap().data["title"],
        "First"
    );
    assert!(repo.list_applied_migrations().await.unwrap().is_empty());

    let current = vec![
        MigrationRewrite::Record {
            id: ids[0].0.clone(),
            expected_revision: ids[0].1,
            expected_published: None,
            draft: json!({"title": "Renamed"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
        MigrationRewrite::Record {
            id: ids[1].0.clone(),
            expected_revision: ids[1].1,
            expected_published: None,
            draft: json!({"title": "Also renamed"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
    ];
    assert!(repo.apply_migration(&applied, &current).await.unwrap());
    assert_eq!(
        repo.read(&ids[0].0).await.unwrap().unwrap().data["title"],
        "Renamed"
    );
    assert_eq!(
        repo.read(&ids[1].0).await.unwrap().unwrap().data["title"],
        "Also renamed"
    );
    let recorded = repo.list_applied_migrations().await.unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].id, "0001_retitle");
}

/// Storage contract for slug claims (ADR 0089): a write holding a claim another
/// record holds is refused, and trashing releases the claim.
#[cfg(test)]
pub(crate) async fn verify_slug_claims(repo: &dyn Repository) {
    use serde_json::json;
    fn claim(value: &str) -> Vec<SlugClaim> {
        vec![SlugClaim {
            scope: ClaimScope::Record,
            field: "slug".into(),
            locale: String::new(),
            value: value.into(),
            source: ClaimSource::Draft,
        }]
    }
    fn draft(value: &str) -> CreateRecord {
        CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": value, "slug": value}),
            locale: None,
            base_id: None,
            created_by: None,
        }
    }
    let first = repo
        .create_checked(
            &draft("taken"),
            Vec::new(),
            false,
            Some(claim("taken")),
            None,
        )
        .await
        .unwrap();
    let clash = repo
        .create_checked(
            &draft("taken"),
            Vec::new(),
            false,
            Some(claim("taken")),
            None,
        )
        .await
        .expect_err("second record must not claim a held slug");
    assert!(clash.downcast_ref::<SlugConflict>().is_some(), "{clash}");

    assert!(repo
        .trash_checked(&first.id, None, None, Vec::new())
        .await
        .unwrap());
    let reused = repo
        .create_checked(
            &draft("taken"),
            Vec::new(),
            false,
            Some(claim("taken")),
            None,
        )
        .await
        .expect("trashing releases the slug");

    let restore = repo
        .restore_checked(&first.id, Vec::new(), false, Some(claim("taken")))
        .await
        .expect_err("restore must not revive a held slug");
    assert!(
        restore.downcast_ref::<SlugConflict>().is_some(),
        "{restore}"
    );

    // Writes without claims never touch the table.
    repo.update_checked_revision(
        &reused.id,
        &UpdateRecord {
            data: json!({"title": "moved", "slug": "moved"}),
        },
        Vec::new(),
        None,
        None,
        Some(claim("moved")),
    )
    .await
    .unwrap();
    repo.create_checked(
        &draft("taken"),
        Vec::new(),
        false,
        Some(claim("taken")),
        None,
    )
    .await
    .expect("the old value is released by the update");
}

/// Storage contract for translation slug claims (ADR 0089): a translation draft holds
/// its slug against other records in the same locale, publish and unpublish move the
/// published source, and trash keeps the draft claim.
#[cfg(test)]
pub(crate) async fn verify_translation_writes_refuse_trashed_records(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_translation(
        &record.id,
        "pl",
        &json!({"title": "Tytul"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    assert!(repo
        .publish_translation(&record.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap());
    assert!(repo
        .trash_checked(&record.id, None, None, Vec::new())
        .await
        .unwrap());

    // A write that was read before the trash is refused, and the trashed translation keeps its text.
    assert!(repo
        .upsert_translation(
            &record.id,
            "pl",
            &json!({"title": "Zmienione"}),
            Vec::new(),
            None
        )
        .await
        .is_err());
    assert!(!repo
        .unpublish_translation(&record.id, "pl", Vec::new())
        .await
        .unwrap());
    assert!(!repo.delete_translation(&record.id, "pl").await.unwrap());
    let kept = repo
        .get_translation(&record.id, "pl")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.data["title"], "Tytul");
}

/// Racing creates of one slug across two connections admit exactly one winner. Each connection
/// is a separate instance of the server sharing the database.
#[cfg(test)]
pub(crate) async fn verify_concurrent_slug_create(
    first: std::sync::Arc<dyn Repository>,
    second: std::sync::Arc<dyn Repository>,
) {
    use serde_json::json;
    let mut tasks = Vec::new();
    for attempt in 0..8 {
        let repo = if attempt % 2 == 0 {
            std::sync::Arc::clone(&first)
        } else {
            std::sync::Arc::clone(&second)
        };
        tasks.push(tokio::spawn(async move {
            repo.create_checked(
                &CreateRecord {
                    record_type: "pages".into(),
                    data: json!({"title": "Contested", "slug": "contested"}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                },
                Vec::new(),
                false,
                Some(vec![SlugClaim {
                    scope: ClaimScope::Record,
                    field: "slug".into(),
                    locale: String::new(),
                    value: "contested".into(),
                    source: ClaimSource::Draft,
                }]),
                None,
            )
            .await
            .map_err(|error| error.to_string())
        }));
    }
    let mut winners = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => winners += 1,
            Err(error) => assert!(error.contains("already in use"), "{error}"),
        }
    }
    assert_eq!(winners, 1, "exactly one racing create keeps the slug");
}

/// A login challenge does not survive deactivation, a password reset, or a consumed reset,
/// and an unused reset does not survive an administrator's password reset.
#[cfg(test)]
pub(crate) async fn verify_credential_changes_end_login_challenges(repo: &dyn Repository) {
    let user = User {
        id: "u-chal".into(),
        username: "challenger".into(),
        email: None,
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    repo.create_user(&user).await.unwrap();

    // Deactivation, then reactivation before the challenge expires: the challenge stays dead.
    repo.create_login_challenge("chal-deactivated", "u-chal", 4_000_000_000)
        .await
        .unwrap();
    repo.update_user("u-chal", Role::Editor, false, "2")
        .await
        .unwrap();
    repo.update_user("u-chal", Role::Editor, true, "3")
        .await
        .unwrap();
    assert!(repo
        .get_login_challenge("chal-deactivated", 2)
        .await
        .unwrap()
        .is_none());

    // An administrator's reset ends a live challenge and cancels an unused reset link.
    repo.create_login_challenge("chal-reset", "u-chal", 4_000_000_000)
        .await
        .unwrap();
    repo.create_password_reset(&PasswordReset {
        token_hash: "unused-reset".into(),
        user_id: "u-chal".into(),
        expires_at: 4_000_000_000,
        created_at: 1,
    })
    .await
    .unwrap();
    repo.reset_user_password("u-chal", "new-hash", "4")
        .await
        .unwrap();
    assert!(repo
        .get_login_challenge("chal-reset", 2)
        .await
        .unwrap()
        .is_none());
    assert!(repo
        .consume_password_reset("unused-reset", 2, "x", "5")
        .await
        .unwrap()
        .is_none());

    // A consumed reset ends the challenges that were open for the account.
    repo.create_login_challenge("chal-consumed", "u-chal", 4_000_000_000)
        .await
        .unwrap();
    repo.create_password_reset(&PasswordReset {
        token_hash: "live-reset".into(),
        user_id: "u-chal".into(),
        expires_at: 4_000_000_000,
        created_at: 1,
    })
    .await
    .unwrap();
    assert_eq!(
        repo.consume_password_reset("live-reset", 2, "y", "6")
            .await
            .unwrap()
            .as_deref(),
        Some("u-chal")
    );
    assert!(repo
        .get_login_challenge("chal-consumed", 2)
        .await
        .unwrap()
        .is_none());
}

/// Unpublishing a record releases the slug it published, as expiry does.
#[cfg(test)]
pub(crate) async fn verify_unpublish_releases_published_slug(repo: &dyn Repository) {
    use serde_json::json;
    fn claim(source: ClaimSource, value: &str) -> Vec<SlugClaim> {
        vec![SlugClaim {
            scope: ClaimScope::Record,
            field: "slug".into(),
            locale: String::new(),
            value: value.into(),
            source,
        }]
    }
    fn draft(value: &str) -> CreateRecord {
        CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": value, "slug": value}),
            locale: None,
            base_id: None,
            created_by: None,
        }
    }
    let live = repo
        .create_checked(
            &draft("draft-only"),
            Vec::new(),
            false,
            Some(claim(ClaimSource::Draft, "draft-only")),
            None,
        )
        .await
        .unwrap();
    assert!(repo
        .publish_checked(
            &live.id,
            None,
            Vec::new(),
            Some(claim(ClaimSource::Published, "live")),
            Vec::new(),
            false,
        )
        .await
        .unwrap());
    let blocked = repo
        .create_checked(
            &draft("live"),
            Vec::new(),
            false,
            Some(claim(ClaimSource::Draft, "live")),
            None,
        )
        .await
        .expect_err("a published slug is held while the record is live");
    assert!(
        blocked.downcast_ref::<SlugConflict>().is_some(),
        "{blocked}"
    );

    assert!(repo.unpublish(&live.id).await.unwrap());
    repo.create_checked(
        &draft("live"),
        Vec::new(),
        false,
        Some(claim(ClaimSource::Draft, "live")),
        None,
    )
    .await
    .expect("unpublishing releases the published slug");
}

#[cfg(test)]
pub(crate) async fn verify_translation_slug_claims(repo: &dyn Repository) {
    use serde_json::json;
    fn claim(value: &str) -> Vec<SlugClaim> {
        vec![SlugClaim {
            scope: ClaimScope::Translation,
            field: "slug".into(),
            locale: "pl".into(),
            value: value.into(),
            source: ClaimSource::Draft,
        }]
    }
    async fn page(repo: &dyn Repository) -> Record {
        repo.create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap()
    }
    let a = page(repo).await;
    let b = page(repo).await;
    repo.upsert_translation(
        &a.id,
        "pl",
        &json!({"slug": "x"}),
        Vec::new(),
        Some(claim("x")),
    )
    .await
    .unwrap();
    let clash = repo
        .upsert_translation(
            &b.id,
            "pl",
            &json!({"slug": "x"}),
            Vec::new(),
            Some(claim("x")),
        )
        .await
        .expect_err("same locale slug is held");
    assert!(clash.downcast_ref::<SlugConflict>().is_some(), "{clash}");

    // Publishing and unpublishing leave the draft claim in place.
    assert!(repo
        .publish_translation(&a.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap());
    assert!(repo
        .unpublish_translation(&a.id, "pl", Vec::new())
        .await
        .unwrap());
    assert!(repo
        .upsert_translation(
            &b.id,
            "pl",
            &json!({"slug": "x"}),
            Vec::new(),
            Some(claim("x"))
        )
        .await
        .is_err());

    // Moving the draft to another slug releases the old one.
    repo.upsert_translation(
        &a.id,
        "pl",
        &json!({"slug": "y"}),
        Vec::new(),
        Some(claim("y")),
    )
    .await
    .unwrap();
    repo.upsert_translation(
        &b.id,
        "pl",
        &json!({"slug": "x"}),
        Vec::new(),
        Some(claim("x")),
    )
    .await
    .expect("old slug released");

    // Trashing keeps the translation draft, so its slug stays held.
    assert!(repo
        .trash_checked(&a.id, None, None, Vec::new())
        .await
        .unwrap());
    let c = page(repo).await;
    let held = repo
        .upsert_translation(
            &c.id,
            "pl",
            &json!({"slug": "y"}),
            Vec::new(),
            Some(claim("y")),
        )
        .await
        .expect_err("trashed record keeps its translation slug");
    assert!(held.downcast_ref::<SlugConflict>().is_some(), "{held}");

    // A trashed record's translation is not deleted, so its slug stays held.
    assert!(!repo.delete_translation(&a.id, "pl").await.unwrap());
    assert!(repo
        .upsert_translation(
            &c.id,
            "pl",
            &json!({"slug": "y"}),
            Vec::new(),
            Some(claim("y")),
        )
        .await
        .is_err());

    // Restoring the record and deleting the translation releases it.
    assert!(repo
        .restore_checked(&a.id, Vec::new(), false, None)
        .await
        .unwrap());
    assert!(repo.delete_translation(&a.id, "pl").await.unwrap());
    repo.upsert_translation(
        &c.id,
        "pl",
        &json!({"slug": "y"}),
        Vec::new(),
        Some(claim("y")),
    )
    .await
    .expect("deleted translation releases its slug");
}

#[cfg(test)]
pub(crate) async fn verify_inspection_queries(repo: &dyn Repository) {
    use serde_json::json;

    let article = repo
        .create_checked(
            &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Hello", "slug": "hello"}),
                locale: None,
                base_id: None,
                created_by: None,
            },
            Vec::new(),
            false,
            Some(vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "hello".into(),
                source: ClaimSource::Draft,
            }]),
            None,
        )
        .await
        .unwrap();
    let trashed = repo
        .create(&CreateRecord {
            record_type: "obsolete".into(),
            data: json!({"title": "Gone"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    assert!(repo
        .trash_checked(&trashed.id, None, None, Vec::new())
        .await
        .unwrap());
    repo.upsert_search_document(
        &article.id,
        "articles",
        SearchScope::Draft,
        "",
        "Hello",
        "Body text",
    )
    .await
    .unwrap();

    let types = repo.list_record_types().await.unwrap();
    assert_eq!(types, vec!["articles".to_string()]);

    let claims = repo.list_slug_claims().await.unwrap();
    assert_eq!(
        claims,
        vec![StoredSlugClaim {
            record_type: "articles".into(),
            scope: ClaimScope::Record,
            locale: String::new(),
            field: "slug".into(),
            value: "hello".into(),
            source: ClaimSource::Draft,
            record_id: article.id.clone(),
        }]
    );

    let search_entries = repo.list_search_index_entries().await.unwrap();
    assert_eq!(
        search_entries,
        vec![StoredSearchEntry {
            record_id: article.id,
            record_type: "articles".into(),
            scope: SearchScope::Draft,
            locale: String::new(),
            title: "Hello".into(),
            body: "Body text".into(),
        }]
    );
}

#[cfg(test)]
pub(crate) async fn verify_migration_lock_and_single_bump(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Lock exclusivity, expiry takeover, and owner-checked release.
    assert!(repo
        .acquire_migration_lock("runner-a", 200, 100)
        .await
        .unwrap());
    assert!(!repo
        .acquire_migration_lock("runner-b", 250, 150)
        .await
        .unwrap());
    // Wrong owner cannot release runner-a's lock.
    repo.release_migration_lock("runner-b").await.unwrap();
    assert!(!repo
        .acquire_migration_lock("runner-b", 250, 150)
        .await
        .unwrap());
    // Expired lock can be taken over by runner-b.
    assert!(repo
        .acquire_migration_lock("runner-b", 300, 200)
        .await
        .unwrap());
    // runner-a releasing must not drop runner-b's lease.
    repo.release_migration_lock("runner-a").await.unwrap();
    assert!(!repo
        .acquire_migration_lock("runner-c", 400, 250)
        .await
        .unwrap());
    repo.release_migration_lock("runner-b").await.unwrap();
    assert!(repo
        .acquire_migration_lock("runner-c", 400, 250)
        .await
        .unwrap());
    repo.release_migration_lock("runner-c").await.unwrap();

    // 2. One record + 2 translations rewritten together bump revision by exactly +1
    //    and update slug_claims atomically.
    let base = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Old", "slug": "old-en"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let pl = repo
        .upsert_translation(
            &base.id,
            "pl",
            &json!({"slug": "stary-pl"}),
            Vec::new(),
            None,
        )
        .await
        .unwrap();
    let de = repo
        .upsert_translation(&base.id, "de", &json!({"slug": "alt-de"}), Vec::new(), None)
        .await
        .unwrap();
    let rev_before = repo.read(&base.id).await.unwrap().unwrap().revision;

    let applied = AppliedMigration {
        id: "0002_single_bump".into(),
        checksum: "sum".into(),
        applied_at: "100".into(),
    };
    let rewrites = vec![
        MigrationRewrite::Record {
            id: base.id.clone(),
            expected_revision: rev_before,
            expected_published: None,
            draft: json!({"title": "New", "slug": "new-en"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "new-en".into(),
                source: ClaimSource::Draft,
            }],
            published_claims: Vec::new(),
        },
        MigrationRewrite::Translation {
            record_id: base.id.clone(),
            locale: "pl".into(),
            expected_revision: pl.revision,
            expected_published: None,
            draft: json!({"slug": "nowy-pl"}),
            published: None,
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Translation,
                field: "slug".into(),
                locale: "pl".into(),
                value: "nowy-pl".into(),
                source: ClaimSource::Draft,
            }],
            published_claims: Vec::new(),
        },
        MigrationRewrite::Translation {
            record_id: base.id.clone(),
            locale: "de".into(),
            expected_revision: de.revision,
            expected_published: None,
            draft: json!({"slug": "neu-de"}),
            published: None,
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Translation,
                field: "slug".into(),
                locale: "de".into(),
                value: "neu-de".into(),
                source: ClaimSource::Draft,
            }],
            published_claims: Vec::new(),
        },
    ];
    assert!(repo.apply_migration(&applied, &rewrites).await.unwrap());
    let rev_after = repo.read(&base.id).await.unwrap().unwrap().revision;
    assert_eq!(
        rev_after,
        rev_before + 1,
        "base + 2 translations must bump revision exactly once"
    );
    let claims = repo.list_slug_claims().await.unwrap();
    assert_eq!(
        claims.len(),
        3,
        "expected 3 updated slug claims: {claims:?}"
    );
}

#[cfg(test)]
pub(crate) async fn verify_roles_bundle_atomicity_and_snapshot(repo: &dyn Repository) {
    let custom_role = |slug: &str, name: &str| RoleDefinition {
        slug: slug.into(),
        name: name.into(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    let perm = |role_slug: &str, record_type: &str| RolePermission {
        role_slug: role_slug.into(),
        record_type: record_type.into(),
        create_scope: AccessScope::All,
        read_scope: AccessScope::All,
        update_scope: AccessScope::Own,
        delete_scope: AccessScope::None,
        publish_scope: AccessScope::None,
        approve_scope: AccessScope::None,
        request_review_scope: AccessScope::None,
        field_rules: std::collections::BTreeMap::new(),
    };

    // 1. Failure on the last permission (unknown role slug) rolls back the entire bundle.
    let bad = repo
        .apply_roles_bundle(
            &[custom_role("writer", "Writer")],
            &[perm("writer", "articles"), perm("ghost_role", "articles")],
            &[],
            &[],
        )
        .await;
    assert!(bad.is_err(), "unknown role permission must fail the bundle");
    assert!(
        repo.get_role("writer").await.unwrap().is_none(),
        "rolled-back bundle must not leave 'writer' behind"
    );

    // 2. Attempting to overwrite a system role ('editor') rolls back the entire bundle.
    let sys_attempt = repo
        .apply_roles_bundle(
            &[
                custom_role("writer", "Writer"),
                custom_role("editor", "Hijacked Editor"),
            ],
            &[],
            &[],
            &[],
        )
        .await;
    assert!(
        sys_attempt.is_err(),
        "mutating built-in system role must fail"
    );
    assert!(repo.get_role("writer").await.unwrap().is_none());

    // 3. Valid bundle commits atomically, and snapshot export reads roles + permissions together.
    repo.apply_roles_bundle(
        &[custom_role("writer", "Writer"), custom_role("old", "Old")],
        &[
            perm("writer", "articles"),
            perm("writer", "pages"),
            perm("old", "articles"),
        ],
        &[],
        &[],
    )
    .await
    .unwrap();

    let snap = repo.export_roles_snapshot().await.unwrap();
    let writer_snap = snap.iter().find(|(r, _)| r.slug == "writer").unwrap();
    assert_eq!(writer_snap.1.len(), 2);

    // 4. Prune revokes omitted permissions and omitted custom roles in one transaction.
    repo.apply_roles_bundle(
        &[custom_role("writer", "Writer Updated")],
        &[perm("writer", "articles")],
        &[("writer".into(), "pages".into())],
        &["old".into()],
    )
    .await
    .unwrap();
    assert!(repo.get_role("old").await.unwrap().is_none());
    let writer_perms = repo.list_role_permissions("writer").await.unwrap();
    assert_eq!(writer_perms.len(), 1);
    assert_eq!(writer_perms[0].record_type, "articles");
}

#[cfg(test)]
pub(crate) async fn verify_content_bundle_atomicity(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Failure on the last item (dangling relation target) rolls back the entire bundle.
    let bad_bundle = vec![
        ImportBundleRecord {
            id: "rec-ok".into(),
            record_type: "articles".into(),
            locale: None,
            draft_data: json!({"title": "First", "slug": "first"}),
            draft_references: Vec::new(),
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "first".into(),
                source: ClaimSource::Draft,
            }],
            published: true,
            published_data: None,
            published_references: Vec::new(),
            published_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "first".into(),
                source: ClaimSource::Published,
            }],
            translations: Vec::new(),
            singleton: false,
        },
        ImportBundleRecord {
            id: "rec-bad".into(),
            record_type: "articles".into(),
            locale: None,
            draft_data: json!({"title": "Second", "author": "missing-author"}),
            draft_references: vec![RelationReference {
                path: "author".into(),
                target_type: "authors".into(),
                target_id: "missing-author".into(),
                filter: serde_json::Map::new(),
            }],
            draft_claims: Vec::new(),
            published: false,
            published_data: None,
            published_references: Vec::new(),
            published_claims: Vec::new(),
            translations: Vec::new(),
            singleton: false,
        },
    ];
    let err = repo.apply_content_bundle(&bad_bundle, &[]).await;
    assert!(
        err.is_err(),
        "broken relation on last item must fail bundle"
    );
    assert!(
        repo.read("rec-ok").await.unwrap().is_none(),
        "first item must be rolled back when last item fails"
    );
    assert!(repo.list_slug_claims().await.unwrap().is_empty());

    // 2. Valid bundle with forward relation + translation + draft/published split commits atomically.
    let good_bundle = vec![
        ImportBundleRecord {
            id: "article-1".into(),
            record_type: "articles".into(),
            locale: None,
            draft_data: json!({"title": "Draft title", "slug": "draft-slug", "author": "author-1"}),
            draft_references: vec![RelationReference {
                path: "author".into(),
                target_type: "authors".into(),
                target_id: "author-1".into(),
                filter: serde_json::Map::new(),
            }],
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "draft-slug".into(),
                source: ClaimSource::Draft,
            }],
            published: true,
            published_data: Some(
                json!({"title": "Live title", "slug": "live-slug", "author": "author-1"}),
            ),
            published_references: vec![RelationReference {
                path: "author".into(),
                target_type: "authors".into(),
                target_id: "author-1".into(),
                filter: serde_json::Map::new(),
            }],
            published_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "live-slug".into(),
                source: ClaimSource::Published,
            }],
            translations: vec![ImportBundleTranslation {
                locale: "pl".into(),
                draft_data: json!({"title": "Szkic", "slug": "szkic"}),
                draft_claims: vec![SlugClaim {
                    scope: ClaimScope::Translation,
                    field: "slug".into(),
                    locale: "pl".into(),
                    value: "szkic".into(),
                    source: ClaimSource::Draft,
                }],
                published: true,
                published_data: None,
                published_claims: vec![SlugClaim {
                    scope: ClaimScope::Translation,
                    field: "slug".into(),
                    locale: "pl".into(),
                    value: "szkic".into(),
                    source: ClaimSource::Published,
                }],
            }],
            singleton: false,
        },
        ImportBundleRecord {
            id: "author-1".into(),
            record_type: "authors".into(),
            locale: None,
            draft_data: json!({"name": "Ada"}),
            draft_references: Vec::new(),
            draft_claims: Vec::new(),
            published: true,
            published_data: None,
            published_references: Vec::new(),
            published_claims: Vec::new(),
            translations: Vec::new(),
            singleton: false,
        },
    ];
    let outcome = repo.apply_content_bundle(&good_bundle, &[]).await.unwrap();
    assert_eq!(outcome.records_written, 2);
    assert_eq!(outcome.records_published, 2);
    assert_eq!(outcome.translations_written, 1);

    let draft = repo.read("article-1").await.unwrap().unwrap();
    let live = repo.read_published("article-1").await.unwrap().unwrap();
    assert_eq!(draft.data["title"], "Draft title");
    assert_eq!(live.data["title"], "Live title");
    let tr = repo
        .get_translation("article-1", "pl")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tr.data["title"], "Szkic");
    assert!(tr.published_data.is_some());
}

/// Serialises an audit event's `details` JSON, substituting a `null` `"revision"` field
/// with `resolved_revision` when the transaction determines the new revision number.
pub(crate) fn resolve_audit_details(
    details: &Value,
    resolved_revision: Option<i64>,
) -> Result<String, serde_json::Error> {
    if let (Some(revision), Some(object)) = (resolved_revision, details.as_object()) {
        if object.get("revision") == Some(&Value::Null) {
            let mut updated = object.clone();
            updated.insert("revision".to_string(), Value::from(revision));
            return serde_json::to_string(&Value::Object(updated));
        }
    }
    serde_json::to_string(details)
}

#[cfg(test)]
pub(crate) async fn verify_audit_commits_with_mutation(repo: &dyn Repository) {
    use serde_json::json;
    let make_event = |id: &str, action: &str, resource_id: &str, details: Value| AuditEvent {
        id: id.to_string(),
        timestamp: "1700000000".to_string(),
        actor_id: Some("user-1".to_string()),
        actor_username: "editor".to_string(),
        action: action.to_string(),
        resource_type: "articles".to_string(),
        resource_id: resource_id.to_string(),
        details,
    };

    // Pre-insert a sentinel audit event so reusing its ID triggers a PRIMARY KEY failure
    // inside the mutation transaction.
    let sentinel_id = "audit-sentinel-collision";
    repo.append_audit_event(&make_event(
        sentinel_id,
        "sentinel",
        "sentinel-resource",
        json!({}),
    ))
    .await
    .unwrap();

    // 1. Create: audit failure rolls back record creation.
    let create_fail = repo
        .create_checked_audited(
            &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Should roll back"}),
                locale: None,
                base_id: None,
                created_by: Some("user-1".into()),
            },
            Vec::new(),
            false,
            None,
            Some("rolled-back-create".into()),
            Some(&make_event(
                sentinel_id,
                "create",
                "",
                json!({"revision": 1}),
            )),
            None,
        )
        .await;
    assert!(
        create_fail.is_err(),
        "audit insert failure must fail create_checked_audited"
    );
    assert!(
        repo.read("rolled-back-create").await.unwrap().is_none(),
        "failed audit insert must roll back the created record"
    );

    // 1b. Create: happy path commits record and populates empty resource_id.
    let created = repo
        .create_checked_audited(
            &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Audited create"}),
                locale: None,
                base_id: None,
                created_by: Some("user-1".into()),
            },
            Vec::new(),
            false,
            None,
            None,
            Some(&make_event(
                "audit-create-ok",
                "create",
                "",
                json!({"revision": 1}),
            )),
            None,
        )
        .await
        .unwrap();
    let events = repo.list_audit_events(50, 0).await.unwrap();
    let create_audit = events
        .iter()
        .find(|e| e.id == "audit-create-ok")
        .expect("create audit event must commit with the record");
    assert_eq!(create_audit.resource_id, created.id);

    // 2. Update: audit failure rolls back the update and revision bump.
    let update_fail = repo
        .update_checked_revision_audited(
            &created.id,
            &UpdateRecord {
                data: json!({"title": "Should not persist"}),
            },
            Vec::new(),
            None,
            Some(1),
            None,
            Some(&make_event(
                sentinel_id,
                "update",
                &created.id,
                json!({"revision": null}),
            )),
        )
        .await;
    assert!(
        update_fail.is_err(),
        "audit insert failure must fail update_checked_revision_audited"
    );
    let after_failed_update = repo.read(&created.id).await.unwrap().unwrap();
    assert_eq!(after_failed_update.revision, 1);
    assert_eq!(after_failed_update.data["title"], "Audited create");

    // 2b. Update: happy path fills null revision with the new revision number.
    let updated = repo
        .update_checked_revision_audited(
            &created.id,
            &UpdateRecord {
                data: json!({"title": "Audited update"}),
            },
            Vec::new(),
            None,
            Some(1),
            None,
            Some(&make_event(
                "audit-update-ok",
                "update",
                &created.id,
                json!({"revision": null}),
            )),
        )
        .await
        .unwrap();
    assert_eq!(updated.revision, 2);
    let events = repo.list_audit_events(50, 0).await.unwrap();
    let update_audit = events
        .iter()
        .find(|e| e.id == "audit-update-ok")
        .expect("update audit event must commit with the revision");
    assert_eq!(update_audit.details["revision"], 2);

    // 3. Publish: audit failure rolls back publication.
    let publish_fail = repo
        .publish_checked_audited(
            &created.id,
            Some(2),
            Vec::new(),
            None,
            Vec::new(),
            false,
            Some(&make_event(
                sentinel_id,
                "publish",
                &created.id,
                json!({"revision": 2}),
            )),
            None,
        )
        .await;
    assert!(
        publish_fail.is_err(),
        "audit insert failure must fail publish_checked_audited"
    );
    assert!(
        repo.read_published(&created.id).await.unwrap().is_none(),
        "failed audit insert must roll back publication"
    );

    // 3b. Publish: happy path commits publication and audit row.
    assert!(repo
        .publish_checked_audited(
            &created.id,
            Some(2),
            Vec::new(),
            None,
            Vec::new(),
            false,
            Some(&make_event(
                "audit-publish-ok",
                "publish",
                &created.id,
                json!({"revision": 2}),
            )),
            None,
        )
        .await
        .unwrap());
    assert!(repo.read_published(&created.id).await.unwrap().is_some());

    // 4. Unpublish: audit failure leaves the record published.
    let unpublish_fail = repo
        .unpublish_with_outbox_audited(
            &created.id,
            Vec::new(),
            Some(&make_event(
                sentinel_id,
                "unpublish",
                &created.id,
                json!({}),
            )),
            None,
        )
        .await;
    assert!(
        unpublish_fail.is_err(),
        "audit insert failure must fail unpublish_with_outbox_audited"
    );
    assert!(
        repo.read_published(&created.id).await.unwrap().is_some(),
        "failed audit insert must roll back unpublish"
    );

    // 4b. Unpublish: happy path commits unpublish and audit row.
    assert!(repo
        .unpublish_with_outbox_audited(
            &created.id,
            Vec::new(),
            Some(&make_event(
                "audit-unpublish-ok",
                "unpublish",
                &created.id,
                json!({}),
            )),
            None,
        )
        .await
        .unwrap());
    assert!(repo.read_published(&created.id).await.unwrap().is_none());

    // 5. Trash: audit failure leaves the record active.
    let trash_fail = repo
        .trash_checked_audited(
            &created.id,
            Some("user-1"),
            None,
            Vec::new(),
            Some(&make_event(sentinel_id, "delete", &created.id, json!({}))),
        )
        .await;
    assert!(
        trash_fail.is_err(),
        "audit insert failure must fail trash_checked_audited"
    );
    assert!(
        repo.read(&created.id).await.unwrap().is_some(),
        "failed audit insert must roll back trash"
    );

    // 5b. Trash: happy path moves record to trash and commits audit row.
    assert!(repo
        .trash_checked_audited(
            &created.id,
            Some("user-1"),
            None,
            Vec::new(),
            Some(&make_event(
                "audit-trash-ok",
                "delete",
                &created.id,
                json!({}),
            )),
        )
        .await
        .unwrap());
    assert!(repo.read(&created.id).await.unwrap().is_none());
    let events = repo.list_audit_events(50, 0).await.unwrap();
    for expected_id in [
        "audit-create-ok",
        "audit-update-ok",
        "audit-publish-ok",
        "audit-unpublish-ok",
        "audit-trash-ok",
    ] {
        assert!(
            events.iter().any(|e| e.id == expected_id),
            "expected audit event {expected_id} to be persisted"
        );
    }
}

#[cfg(test)]
pub(crate) async fn verify_idempotency_keys_and_publish_idempotency(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Idempotency key store/lookup (first writer wins on duplicate scope_key).
    let scope_key = "actor-1:POST:/api/v1/content/articles:key-abc";
    assert!(repo.get_idempotency_key(scope_key).await.unwrap().is_none());
    let first = IdempotencyRecord {
        scope_key: scope_key.to_string(),
        request_hash: "sha256:aaa".to_string(),
        status_code: 201,
        response_body: r#"{"id":"rec-1"}"#.to_string(),
        created_at: "1700000000".to_string(),
    };
    repo.store_idempotency_key(&first).await.unwrap();
    let second = IdempotencyRecord {
        scope_key: scope_key.to_string(),
        request_hash: "sha256:bbb".to_string(),
        status_code: 201,
        response_body: r#"{"id":"rec-2"}"#.to_string(),
        created_at: "1700000001".to_string(),
    };
    repo.store_idempotency_key(&second).await.unwrap();
    let loaded = repo
        .get_idempotency_key(scope_key)
        .await
        .unwrap()
        .expect("stored idempotency key");
    assert_eq!(
        loaded, first,
        "first writer must win on duplicate scope_key"
    );

    // 2. Publishing an already-published revision is idempotent: one webhook, one audit row.
    let created = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Idempotent Publish"}),
            locale: None,
            base_id: None,
            created_by: Some("user-1".into()),
        })
        .await
        .unwrap();
    let delivery = WebhookDelivery {
        id: 0,
        webhook: "rebuild".into(),
        url: "https://example.invalid/hook".into(),
        event: "record.published".into(),
        body: "{}".into(),
        signature: Some("sig".into()),
        signature_v2: Some("sig2".into()),
        signed_at: Some(1_700_000_000),
        status: "pending".into(),
        attempts: 0,
        last_error: None,
        next_attempt_at: 1_700_000_000,
        created_at: 1_700_000_000,
        updated_at: 1_700_000_000,
        subject: Some(created.id.clone()),
    };
    let audit1 = AuditEvent {
        id: "idem-pub-audit-1".into(),
        timestamp: "1700000000".into(),
        actor_id: Some("user-1".into()),
        actor_username: "editor".into(),
        action: "publish".into(),
        resource_type: "articles".into(),
        resource_id: created.id.clone(),
        details: json!({"revision": 1}),
    };
    let audit2 = AuditEvent {
        id: "idem-pub-audit-2".into(),
        ..audit1.clone()
    };

    assert!(repo
        .publish_checked_audited(
            &created.id,
            Some(1),
            Vec::new(),
            None,
            vec![delivery.clone()],
            false,
            Some(&audit1),
            None,
        )
        .await
        .unwrap());
    // Second publish of the exact same live revision succeeds without duplicating side effects.
    assert!(repo
        .publish_checked_audited(
            &created.id,
            Some(1),
            Vec::new(),
            None,
            vec![delivery],
            false,
            Some(&audit2),
            None,
        )
        .await
        .unwrap());

    let deliveries: Vec<_> = repo
        .recent_webhook_deliveries(20)
        .await
        .unwrap()
        .into_iter()
        .filter(|d| d.subject.as_deref() == Some(created.id.as_str()))
        .collect();
    assert_eq!(
        deliveries.len(),
        1,
        "double publish of the same revision must enqueue only one webhook"
    );
    let audits = repo.list_audit_events(50, 0).await.unwrap();
    assert!(audits.iter().any(|e| e.id == "idem-pub-audit-1"));
    assert!(
        !audits.iter().any(|e| e.id == "idem-pub-audit-2"),
        "double publish of the same revision must write only one audit row"
    );
}

#[cfg(test)]
pub(crate) async fn verify_atomic_idempotency_and_concurrency(repo: &dyn Repository) {
    use serde_json::json;

    let scope = "actor-atomic:POST:/api/v1/content/articles:key-race";
    let hash_a = "sha256:aaaa";
    let hash_b = "sha256:bbbb";
    let now = 1_700_000_100;

    // 1. Concurrent claims on the same scope_key admit exactly one Acquired and InProgress for others.
    let (c1, c2, c3) = tokio::join!(
        repo.claim_idempotency_key(scope, hash_a, now),
        repo.claim_idempotency_key(scope, hash_a, now),
        repo.claim_idempotency_key(scope, hash_a, now),
    );
    let results = [c1.unwrap(), c2.unwrap(), c3.unwrap()];
    assert_eq!(
        results
            .iter()
            .filter(|c| matches!(c, IdempotencyClaim::Acquired))
            .count(),
        1,
        "exactly one concurrent caller must acquire the idempotency slot"
    );
    assert_eq!(
        results
            .iter()
            .filter(|c| matches!(c, IdempotencyClaim::InProgress))
            .count(),
        2,
        "competing callers with the same hash must see InProgress"
    );

    // 2. Different request hash on an in-progress key reports Conflict.
    assert_eq!(
        repo.claim_idempotency_key(scope, hash_b, now)
            .await
            .unwrap(),
        IdempotencyClaim::Conflict
    );

    // 3. Releasing an in-progress claim allows a fresh claim.
    repo.release_idempotency_key(scope).await.unwrap();
    assert_eq!(
        repo.claim_idempotency_key(scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Acquired
    );

    // 4. Stale in-progress claims past TTL are reclaimed atomically.
    assert_eq!(
        repo.claim_idempotency_key(scope, hash_a, now + IDEMPOTENCY_IN_PROGRESS_TTL_SECS + 1)
            .await
            .unwrap(),
        IdempotencyClaim::Acquired
    );

    // 5. Atomic completion inside create_checked_audited writes the sentinel ID in the same txn.
    let create_complete = IdempotencyComplete {
        scope_key: scope.to_string(),
        status_code: 201,
        response_body: String::new(),
    };
    let created = repo
        .create_checked_audited(
            &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Atomic Idempotent Create"}),
                locale: None,
                base_id: None,
                created_by: Some("user-1".into()),
            },
            Vec::new(),
            false,
            None,
            None,
            None,
            Some(&create_complete),
        )
        .await
        .unwrap();

    // Release must never delete a completed idempotency record.
    repo.release_idempotency_key(scope).await.unwrap();
    let replay = repo
        .claim_idempotency_key(scope, hash_a, now + 200)
        .await
        .unwrap();
    match replay {
        IdempotencyClaim::Replay(rec) => {
            assert_eq!(rec.status_code, 201);
            let parsed: Value = serde_json::from_str(&rec.response_body).unwrap();
            assert_eq!(parsed[IDEMPOTENCY_CREATED_ID_SENTINEL], created.id);
        }
        other => panic!("expected Replay after atomic create, got {other:?}"),
    }

    // Upgrading the cached envelope via complete_idempotency_key updates the replay body.
    repo.complete_idempotency_key(scope, 201, r#"{"id":"full-envelope"}"#)
        .await
        .unwrap();
    match repo
        .claim_idempotency_key(scope, hash_a, now + 201)
        .await
        .unwrap()
    {
        IdempotencyClaim::Replay(rec) => {
            assert_eq!(rec.response_body, r#"{"id":"full-envelope"}"#);
        }
        other => panic!("expected upgraded Replay, got {other:?}"),
    }

    // 6. Atomic completion inside publish_checked_audited & unpublish_with_outbox_audited.
    let pub_scope = "actor-atomic:POST:/publish:key-1";
    assert_eq!(
        repo.claim_idempotency_key(pub_scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Acquired
    );
    let pub_body = format!(r#"{{"id":"{}","published":true}}"#, created.id);
    assert!(repo
        .publish_checked_audited(
            &created.id,
            Some(1),
            Vec::new(),
            None,
            Vec::new(),
            false,
            None,
            Some(&IdempotencyComplete {
                scope_key: pub_scope.to_string(),
                status_code: 200,
                response_body: pub_body.clone(),
            }),
        )
        .await
        .unwrap());
    assert!(matches!(
        repo.claim_idempotency_key(pub_scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Replay(rec) if rec.status_code == 200 && rec.response_body == pub_body
    ));

    // Re-publish of the same live revision with a fresh key also completes atomically.
    let pub_scope_2 = "actor-atomic:POST:/publish:key-2";
    assert_eq!(
        repo.claim_idempotency_key(pub_scope_2, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Acquired
    );
    assert!(repo
        .publish_checked_audited(
            &created.id,
            Some(1),
            Vec::new(),
            None,
            Vec::new(),
            false,
            None,
            Some(&IdempotencyComplete {
                scope_key: pub_scope_2.to_string(),
                status_code: 200,
                response_body: pub_body.clone(),
            }),
        )
        .await
        .unwrap());
    assert!(matches!(
        repo.claim_idempotency_key(pub_scope_2, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Replay(rec) if rec.status_code == 200 && rec.response_body == pub_body
    ));

    // Unpublish completes atomically inside its transaction too.
    let unpub_scope = "actor-atomic:POST:/unpublish:key-1";
    assert_eq!(
        repo.claim_idempotency_key(unpub_scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Acquired
    );
    let unpub_body = format!(r#"{{"id":"{}","published":false}}"#, created.id);
    assert!(repo
        .unpublish_with_outbox_audited(
            &created.id,
            Vec::new(),
            None,
            Some(&IdempotencyComplete {
                scope_key: unpub_scope.to_string(),
                status_code: 200,
                response_body: unpub_body.clone(),
            }),
        )
        .await
        .unwrap());
    assert!(matches!(
        repo.claim_idempotency_key(unpub_scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Replay(rec) if rec.status_code == 200 && rec.response_body == unpub_body
    ));
}

#[cfg(test)]
pub(crate) async fn verify_published_manifest_snapshot(repo: &dyn Repository) {
    use serde_json::json;

    // Published base record with a published translation.
    let published = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Published Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.publish(&published.id).await.unwrap();
    repo.upsert_translation(
        &published.id,
        "pl",
        &json!({"title": "Opublikowany"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    repo.publish_translation(&published.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap();

    // Draft-only record (must NOT appear in snapshot).
    let draft_only = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Pure Draft"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();

    // Unpublished base with a published translation (document-mode case — MUST appear).
    let trans_only = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Unpublished Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_translation(
        &trans_only.id,
        "de",
        &json!({"title": "Veröffentlicht"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    repo.publish_translation(&trans_only.id, "de", Vec::new(), None, Vec::new())
        .await
        .unwrap();

    let snapshot = repo
        .published_manifest_snapshot(&["articles".to_string()])
        .await
        .unwrap();
    let ids: Vec<&str> = snapshot
        .records
        .iter()
        .map(|row| row.draft.id.as_str())
        .collect();
    assert!(ids.contains(&published.id.as_str()));
    assert!(ids.contains(&trans_only.id.as_str()));
    assert!(!ids.contains(&draft_only.id.as_str()));

    let pub_row = snapshot
        .records
        .iter()
        .find(|row| row.draft.id == published.id)
        .unwrap();
    assert!(pub_row.published.is_some());
    assert!(pub_row.publication.first_published_at.is_some());
    assert_eq!(snapshot.translations[&published.id].len(), 1);
    assert_eq!(snapshot.translations[&published.id][0].locale, "pl");

    let trans_row = snapshot
        .records
        .iter()
        .find(|row| row.draft.id == trans_only.id)
        .unwrap();
    assert!(trans_row.published.is_none());
    assert_eq!(snapshot.translations[&trans_only.id].len(), 1);
    assert_eq!(snapshot.translations[&trans_only.id][0].locale, "de");
}

#[cfg(test)]
pub(crate) async fn verify_migration_replaces_search_atomically(repo: &dyn Repository) {
    use serde_json::json;

    let record = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Before Migration"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_search_document(
        &record.id,
        "articles",
        SearchScope::Draft,
        "",
        "Before Migration",
        "oldbodytoken",
    )
    .await
    .unwrap();

    // 1. A migration whose revision check fails must roll back ReplaceSearch too.
    let stale_migration = AppliedMigration {
        id: "m-fts-rollback".into(),
        checksum: "sha256:stale".into(),
        applied_at: "1700000001".into(),
    };
    let applied = repo
        .apply_migration(
            &stale_migration,
            &[
                MigrationRewrite::ReplaceSearch {
                    record_id: record.id.clone(),
                    entries: vec![StoredSearchEntry {
                        record_id: record.id.clone(),
                        record_type: "articles".into(),
                        scope: SearchScope::Draft,
                        locale: String::new(),
                        title: "Rolled Back Title".into(),
                        body: "rolledbacktoken".into(),
                    }],
                },
                MigrationRewrite::Record {
                    id: record.id.clone(),
                    expected_revision: 999,
                    expected_published: None,
                    draft: json!({"title": "Rolled Back Title"}),
                    published: None,
                    draft_references: Vec::new(),
                    published_references: Vec::new(),
                    draft_claims: Vec::new(),
                    published_claims: Vec::new(),
                },
            ],
        )
        .await
        .unwrap();
    assert!(!applied, "mismatched revision must abort migration");
    let hits_old = repo
        .search_documents(
            "oldbodytoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(hits_old.len(), 1, "rolled-back migration must preserve FTS");
    let hits_rolled = repo
        .search_documents(
            "rolledbacktoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(hits_rolled.is_empty());

    // 2. A valid migration commits ReplaceSearch inside the same transaction.
    let ok_migration = AppliedMigration {
        id: "m-fts-commit".into(),
        checksum: "sha256:ok".into(),
        applied_at: "1700000002".into(),
    };
    let applied = repo
        .apply_migration(
            &ok_migration,
            &[
                MigrationRewrite::Record {
                    id: record.id.clone(),
                    expected_revision: 1,
                    expected_published: None,
                    draft: json!({"title": "After Migration"}),
                    published: None,
                    draft_references: Vec::new(),
                    published_references: Vec::new(),
                    draft_claims: Vec::new(),
                    published_claims: Vec::new(),
                },
                MigrationRewrite::ReplaceSearch {
                    record_id: record.id.clone(),
                    entries: vec![StoredSearchEntry {
                        record_id: record.id.clone(),
                        record_type: "articles".into(),
                        scope: SearchScope::Draft,
                        locale: String::new(),
                        title: "After Migration".into(),
                        body: "migratednewtoken".into(),
                    }],
                },
            ],
        )
        .await
        .unwrap();
    assert!(applied);
    let hits_new = repo
        .search_documents(
            "migratednewtoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(hits_new.len(), 1);
    assert_eq!(hits_new[0].id, record.id);
    let hits_old_after = repo
        .search_documents(
            "oldbodytoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(hits_old_after.is_empty());
}
