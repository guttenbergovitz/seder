use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, error::Error, fmt};

pub mod auth;
mod commands;
mod error;
mod hierarchy;
pub mod postgres;
mod schedule;
pub mod sqlite;
mod traits;
pub use auth::{
    AccessScope, Action, ApiToken, AuthError, FieldAccess, PasswordReset, Role, RoleDefinition,
    RolePermission, Session, TotpRecord, User,
};
pub use commands::{CreateRecordCommand, PublishRecordCommand, UpdateRecordCommand};
pub use error::{StorageError, StorageResult};
pub use hierarchy::{HierarchyCycle, HierarchyParent};
pub use schedule::{DuePublication, Schedule, ScheduleChange};
pub use traits::{
    ContentRepository, IdentityRepository, MigrationAndMetaRepository, Repository, RoleRepository,
    SearchRepository, WebhookAndFormRepository,
};

/// Re-exports every repository domain trait for convenient method resolution on concrete
/// backends (`SqliteRepository`, `PostgresRepository`).
pub mod prelude {
    pub use crate::traits::{
        ContentRepository, IdentityRepository, MigrationAndMetaRepository, Repository,
        RoleRepository, SearchRepository, WebhookAndFormRepository,
    };
}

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

/// Aggregate editorial counts for one content type, computed in storage without
/// scanning every record into application memory (`seder-4os.3`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionDashboardStats {
    pub total: usize,
    pub published: usize,
    pub pending: usize,
    pub scheduled: usize,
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
///
/// # Ranking contract (`seder-4os.7`)
///
/// - Higher `rank` values always indicate a better match on every backend (SQLite negates FTS5
///   `bm25`, PostgreSQL uses `ts_rank`).
/// - Title matches are weighted higher than body matches on every backend (4:1 on SQLite FTS5,
///   weight `A` vs `B` on PostgreSQL `tsvector`).
/// - Equal ranks always break ties deterministically by `record_id ASC, locale ASC`.
/// - Absolute `rank` magnitudes are backend-specific and should only be compared within one
///   query response, never across backends or persisted as scores.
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

/// Maximum number of search index rows returned in a single `search_documents` call.
///
/// Sized above `MAX_SEARCH_OFFSET` plus a full page so offset pagination and post-filtering
/// of stale search rows never silently truncate at a small storage clamp.
pub const MAX_SEARCH_FETCH: usize = 2000;

/// Folds Unicode text into a deterministic, diacritic-insensitive lowercase form shared by
/// both SQLite FTS5 and PostgreSQL `tsvector` indexing and querying (`seder-4os.6`).
///
/// Decomposes characters to Unicode NFD, strips combining diacritical marks, and folds
/// non-decomposing Latin letters (`ł` → `l`, `đ`/`ð` → `d`, `ø` → `o`, `ß` → `ss`,
/// `æ` → `ae`, `œ` → `oe`, `ħ` → `h`, `ŧ` → `t`, `ı` → `i`, `þ` → `th`).
pub fn fold_search_text(input: &str) -> String {
    use unicode_normalization::UnicodeNormalization;

    let mut folded = String::with_capacity(input.len());
    for ch in input.nfd() {
        if matches!(
            ch,
            '\u{0300}'..='\u{036F}'
                | '\u{1AB0}'..='\u{1AFF}'
                | '\u{1DC0}'..='\u{1DFF}'
                | '\u{20D0}'..='\u{20FF}'
                | '\u{FE20}'..='\u{FE2F}'
        ) {
            continue;
        }
        for lower in ch.to_lowercase() {
            match lower {
                'ł' => folded.push('l'),
                'đ' | 'ð' => folded.push('d'),
                'ø' => folded.push('o'),
                'ß' => folded.push_str("ss"),
                'æ' => folded.push_str("ae"),
                'œ' => folded.push_str("oe"),
                'ħ' => folded.push('h'),
                'ŧ' => folded.push('t'),
                'ı' => folded.push('i'),
                'þ' => folded.push_str("th"),
                other => folded.push(other),
            }
        }
    }
    folded
}

/// Extracts safe, diacritic-folded Unicode alphanumeric tokens from a raw user search string.
/// Every token is returned; callers that accept user input check the count against
/// `MAX_SEARCH_TOKENS`.
pub fn search_tokens(raw: &str) -> Vec<String> {
    fold_search_text(raw)
        .split(|ch: char| !ch.is_alphanumeric())
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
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
) -> StorageResult<()> {
    for (published, data) in [(false, Some(draft)), (true, published)] {
        if let Some(data) = data {
            let data = serde_json::from_str(data)?;
            if let Some(field_path) = inspect(target_type, record_type, &data) {
                return Err(StorageError::from(InboundReference {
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
    /// Parent field name when `record_type` is a hierarchical taxonomy; `apply_content_bundle`
    /// verifies that the resulting vocabulary graph is acyclic inside the same transaction.
    pub hierarchy_field: Option<String>,
}

/// Counts returned by [`MigrationAndMetaRepository::apply_content_bundle`].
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
    /// Monotonic per-claim fencing token owned by the active request.
    pub claim_token: String,
}

/// Time-to-live (in seconds) before an abandoned in-flight idempotency claim (`status_code = 0`)
/// can be reclaimed by a retried request.
pub const IDEMPOTENCY_IN_PROGRESS_TTL_SECS: i64 = 60;

/// JSON field written by `create_record` when `IdempotencyComplete::response_body` is
/// empty, recording the created record ID inside the same database transaction as the insert.
pub const IDEMPOTENCY_CREATED_ID_SENTINEL: &str = "__seder_created_id";

/// JSON boolean field recorded alongside [`IDEMPOTENCY_CREATED_ID_SENTINEL`] when `create`
/// requested `publish: true`, so a crash between draft commit and publish finishes publishing
/// on retry instead of replaying an unpublished `201 Created`.
pub const IDEMPOTENCY_PENDING_PUBLISH_SENTINEL: &str = "__seder_pending_publish";

/// Outcome of atomically claiming an `Idempotency-Key` slot before executing a mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyClaim {
    /// This caller acquired the key with `claim_token` and must pass it to transaction
    /// completion or release so a stale request cannot overwrite a reclaimed slot.
    Acquired { claim_token: String },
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
    /// Fencing token returned by [`WebhookAndFormRepository::claim_idempotency_key`].
    pub claim_token: String,
    pub status_code: u16,
    /// Serialised JSON response body. When empty on record creation, storage records a sentinel
    /// containing the created record ID so retries never duplicate the record after a crash.
    pub response_body: String,
    /// When `true` and `response_body` is empty on record creation, storage marks the sentinel
    /// with [`IDEMPOTENCY_PENDING_PUBLISH_SENTINEL`] so a crash before publish completes safely.
    pub pending_publish: bool,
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

/// Complete point-in-time read-only snapshot of store state used by `seder verify` so checks
/// never observe torn writes across concurrent requests or pooled connections.
#[derive(Debug, Clone)]
pub struct StoreVerificationSnapshot {
    pub record_types: Vec<String>,
    pub live_records: Vec<Record>,
    pub published_records: Vec<Record>,
    /// `(record_id, record_type)` pairs whose `published_revision` is set but missing from `record_revisions`.
    pub published_missing_revision_ids: Vec<(String, String)>,
    pub trashed_records: Vec<TrashedRecord>,
    pub translations: HashMap<String, Vec<RecordTranslation>>,
    pub slug_claims: Vec<StoredSlugClaim>,
    /// Orphaned or mismatched rows between `slug_claim_owners` and `slug_claims`.
    pub slug_claim_owner_anomalies: Vec<String>,
    pub search_entries: Vec<StoredSearchEntry>,
    /// Backend-level structural integrity errors (e.g. SQLite `quick_check` / `foreign_key_check`).
    pub storage_integrity_errors: Vec<String>,
}

pub async fn create_repository(database_url: &str) -> StorageResult<Box<dyn Repository>> {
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
pub async fn create_readonly_repository(database_url: &str) -> StorageResult<Box<dyn Repository>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let repo = postgres::PostgresRepository::connect_readonly(database_url).await?;
        Ok(Box::new(repo))
    } else {
        let repo = sqlite::SqliteRepository::connect_readonly(database_url).await?;
        Ok(Box::new(repo))
    }
}

/// Opens the configured database for offline maintenance CLI commands (`migrate`, `verify`,
/// `schema-plan`, `content export|import`, `roles export|import`, `reindex-search`).
///
/// On PostgreSQL, disables the 30-second HTTP `statement_timeout` by default (unless the
/// operator explicitly set `SEDER_POSTGRES_STATEMENT_TIMEOUT_MS`) so large offline
/// migrations, bundle imports, or verifications do not time out prematurely.
pub async fn create_maintenance_repository(
    database_url: &str,
    readonly: bool,
) -> StorageResult<Box<dyn Repository>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let config = postgres::PoolConfig::for_maintenance_from_env()?;
        let repo = if readonly {
            postgres::PostgresRepository::connect_readonly_with_config(database_url, config).await?
        } else {
            postgres::PostgresRepository::connect_with_config(database_url, config).await?
        };
        Ok(Box::new(repo))
    } else if readonly {
        let repo = sqlite::SqliteRepository::connect_readonly(database_url).await?;
        Ok(Box::new(repo))
    } else {
        let repo = sqlite::SqliteRepository::connect(database_url).await?;
        Ok(Box::new(repo))
    }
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
mod parity_tests;
