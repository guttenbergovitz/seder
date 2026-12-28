//! Storage traits, domain data transfer types, SQLite and PostgreSQL backends for Seder.

// Production code only: ADR 0092 excludes `cfg(test)` code from the ratchet.
#![cfg_attr(not(test), deny(missing_docs, clippy::pedantic))]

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
pub use commands::{
    CreateRecordCommand, PublishRecordCommand, SourceItem, SourceRun, SourceUpdateCommand,
    SourceVersion, UpdateRecordCommand,
};
pub use error::{StorageError, StorageResult};
pub use hierarchy::{HierarchyCycle, HierarchyParent};
pub use schedule::{DuePublication, Schedule, ScheduleChange};
pub use traits::{
    ContentRepository, IdentityRepository, MigrationAndMetaRepository, Repository, RoleRepository,
    SearchRepository, SourceRepository, WebhookAndFormRepository,
};

/// Re-exports every repository domain trait for convenient method resolution on concrete
/// backends (`SqliteRepository`, `PostgresRepository`).
pub mod prelude {
    pub use crate::traits::{
        ContentRepository, IdentityRepository, MigrationAndMetaRepository, Repository,
        RoleRepository, SearchRepository, SourceRepository, WebhookAndFormRepository,
    };
}

/// Order comparison of a stored number, date or time with a bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// The stored value is above the bound.
    Greater,
    /// The stored value is the bound or above it.
    GreaterOrEqual,
    /// The stored value is below the bound.
    Less,
    /// The stored value is the bound or below it.
    LessOrEqual,
}

impl Comparison {
    /// The SQL operator, the same in every supported engine.
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
        }
    }

    /// Whether a stored value ordered this way against the bound matches.
    #[must_use]
    pub fn accepts(self, ordering: std::cmp::Ordering) -> bool {
        match self {
            Self::Greater => ordering.is_gt(),
            Self::GreaterOrEqual => ordering.is_ge(),
            Self::Less => ordering.is_lt(),
            Self::LessOrEqual => ordering.is_le(),
        }
    }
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
    /// Bounds a number, date or time field must satisfy. A string bound is a date, or a UTC
    /// time without its `Z`; stored times are compared without theirs.
    pub ranges: Vec<(String, Comparison, Value)>,
    /// Locale the record must have, compared with the record's locale column.
    pub locale: Option<String>,
    /// The record this one must be a linked translation of.
    pub base_id: Option<String>,
    /// `(target type, target id)`: the published revision must hold a relation to it.
    pub references_to: Option<(String, String)>,
    /// Optional sort field and direction applied before paging.
    pub sort: Option<PublishedSort>,
    /// Maximum number of published records to return.
    pub limit: usize,
    /// Number of matching records to skip before collecting a page.
    pub offset: usize,
}

/// One stored revision of a record, as the reference index backfill reads it.
#[derive(Debug, Clone)]
pub struct RevisionRow {
    /// Owning record identifier.
    pub record_id: String,
    /// Content type key of the owning record.
    pub record_type: String,
    /// Monotonic revision number.
    pub revision: i64,
    /// Stored JSON payload for this revision.
    pub data: Value,
}

/// Sort on one stored field. A record without the field sorts first when ascending, last when
/// descending; ties keep ascending id order.
#[derive(Debug, Clone)]
pub struct PublishedSort {
    /// Top-level field name to sort by.
    pub field: String,
    /// `true` for ascending order, `false` for descending.
    pub ascending: bool,
    /// Numbers compare as numbers; everything else compares as text in byte order.
    pub numeric: bool,
}

/// A persisted content record returned by storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    /// Stable unique record identifier.
    pub id: String,
    /// Content type key declared in the schema registry.
    #[serde(rename = "type")]
    pub record_type: String,
    /// Stored JSON field payload for the record.
    pub data: Value,
    /// Creation timestamp in Unix seconds.
    pub created_at: String,
    /// Last modification timestamp in Unix seconds.
    pub updated_at: String,
    /// Current draft revision number (omitted from public JSON serialisation).
    #[serde(skip)]
    pub revision: i64,
    /// Locale tag for document-localised records (`localisation.mode: document`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Shared identifier linking document-localised editions of the same logical item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
    /// Identifier of the user who created the record, if known.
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

/// Publication status, revision metadata and active schedule for a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    /// Whether the record is a draft, published cleanly, or published with newer draft edits.
    pub status: PublicationStatus,
    /// Current draft revision number.
    pub draft_revision: i64,
    /// Scheduled publish and unpublish timestamps and version.
    pub schedule: Schedule,
    /// Unix seconds, like the other record timestamps.
    pub first_published_at: Option<String>,
    /// Timestamp of the most recent publication in Unix seconds.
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

/// Input payload for creating a new record in storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRecord {
    /// Content type key for the new record.
    #[serde(rename = "type")]
    pub record_type: String,
    /// Initial JSON field data.
    pub data: Value,
    /// Optional locale tag for document-localised editions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Optional base record identifier linking document-localised editions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
    /// Optional user identifier of the creator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
}

/// Input payload for replacing a record's draft data in storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRecord {
    /// Replacement JSON field payload.
    pub data: Value,
}

/// A stored non-default locale overlay (ADR 0013) or complete edition (ADR 0037).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordTranslation {
    /// Owning record identifier.
    pub record_id: String,
    /// Locale tag of this translation.
    pub locale: String,
    /// Current draft translation JSON data.
    pub data: Value,
    /// Current draft translation revision number.
    pub revision: i64,
    /// Revision number currently published live, if any.
    pub published_revision: Option<i64>,
    /// Snapshot of the published translation data, if published.
    pub published_data: Option<Value>,
    /// Last modification timestamp in Unix seconds.
    pub updated_at: String,
}

impl RecordTranslation {
    /// Derives the publication status of this translation from its draft and published revisions.
    #[must_use]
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
    /// Owning record identifier.
    pub record_id: String,
    /// Monotonic revision number.
    pub revision: i64,
    /// JSON snapshot saved at this revision.
    pub data: Value,
    /// Snapshot creation timestamp in Unix seconds.
    pub created_at: String,
}

/// Raised when an update's `expected_revision` does not match the stored revision (ADR 0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevisionConflict {
    /// Revision number expected by the caller.
    pub expected: i64,
    /// Revision number currently stored in the database.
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
    /// Unique submission identifier.
    pub id: String,
    /// Schema key of the form that received this submission.
    pub form_key: String,
    /// Validated submission JSON payload.
    pub data: Value,
    /// Editorial triage status (for example, `"new"`, `"read"` or `"archived"`).
    pub status: String,
    /// Submission timestamp in Unix seconds.
    pub submitted_at: String,
    /// Optional salted hash of the submitter IP address.
    pub ip_hash: Option<String>,
}

/// Search visibility scope for full-text search indexes (ADR 0019).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SearchScope {
    /// Published live snapshots visible to public surfaces.
    Published,
    /// Current editorial drafts visible only to authenticated editors.
    Draft,
}

impl SearchScope {
    /// Returns the stored database representation of this search scope.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Published => "published",
            Self::Draft => "draft",
        }
    }

    /// Parses a stored scope string (`"published"` or `"draft"`).
    #[must_use]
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
    /// Total active (non-trashed) records of this type.
    pub total: usize,
    /// Active records with a currently published revision.
    pub published: usize,
    /// Active records with a pending review request on the current draft revision.
    pub pending: usize,
    /// Active records with an active publish or unpublish schedule.
    pub scheduled: usize,
}

/// One row stored in the full-text search index (`records_fts` / `records_search`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSearchEntry {
    /// Owning record identifier.
    pub record_id: String,
    /// Content type key of the owning record.
    pub record_type: String,
    /// Visibility scope (`Published` or `Draft`).
    pub scope: SearchScope,
    /// Locale tag (or empty string for shared/default records).
    pub locale: String,
    /// Indexed record title text.
    pub title: String,
    /// Indexed record body text.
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
    /// Matched record identifier.
    pub id: String,
    /// Content type key of the matched record.
    pub record_type: String,
    /// Locale of the matched translation or edition, if applicable.
    pub locale: Option<String>,
    /// Backend-relative relevance score where higher means a stronger match.
    pub rank: f64,
    /// Optional highlighted excerpt returned by the search engine.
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
#[must_use]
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
#[must_use]
pub fn search_tokens(raw: &str) -> Vec<String> {
    fold_search_text(raw)
        .split(|ch: char| !ch.is_alphanumeric())
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Formats a safe SQLite FTS5 `MATCH` expression from user input.
#[must_use]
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
#[must_use]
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
    /// Migration file identifier (for example, `"0001_rename_title"`).
    pub id: String,
    /// SHA-256 hex digest of the canonical migration file contents.
    pub checksum: String,
    /// Timestamp when the migration was applied in Unix seconds.
    pub applied_at: String,
}

/// One snapshot write of a schema data migration, committed with the rest of that migration.
#[derive(Debug, Clone)]
pub enum MigrationRewrite {
    /// A translation's draft and, when present, published data. The record's revision moves
    /// once per migration even when several translations and the base record change together.
    /// Refused unless the translation still has `expected_revision` and `expected_published`.
    Translation {
        /// Identifier of the owning record.
        record_id: String,
        /// Locale tag of the translation being rewritten.
        locale: String,
        /// Optimistic concurrency precondition for the translation draft revision.
        expected_revision: i64,
        /// Optimistic concurrency precondition for the published translation revision.
        expected_published: Option<i64>,
        /// Rewritten draft JSON payload.
        draft: Value,
        /// Rewritten published JSON payload, if the translation is published.
        published: Option<Value>,
        /// Slug claims derived from the rewritten draft payload.
        draft_claims: Vec<SlugClaim>,
        /// Slug claims derived from the rewritten published payload.
        published_claims: Vec<SlugClaim>,
    },
    /// A record's draft and, when present, published snapshot. Refused unless the record still
    /// has `expected_revision` and `expected_published`.
    Record {
        /// Identifier of the record being rewritten.
        id: String,
        /// Optimistic concurrency precondition for the draft revision.
        expected_revision: i64,
        /// Optimistic concurrency precondition for the published revision.
        expected_published: Option<i64>,
        /// Rewritten draft JSON payload.
        draft: Value,
        /// Rewritten published JSON payload, if the record is published.
        published: Option<Value>,
        /// Relation references of the rewritten draft and published data, as the application
        /// reads them from those values.
        draft_references: Vec<RelationReference>,
        /// Relation references extracted from the rewritten published snapshot.
        published_references: Vec<RelationReference>,
        /// Slug claims derived from the rewritten draft payload.
        draft_claims: Vec<SlugClaim>,
        /// Slug claims derived from the rewritten published payload.
        published_claims: Vec<SlugClaim>,
    },
    /// Every stored record of a type, trashed ones included, as the migration read them. A record
    /// created or removed since then would be missed by the migration, so it is refused.
    TypeCount {
        /// Content type key whose total record count is checked.
        record_type: String,
        /// Expected number of rows (including trashed records) for `record_type`.
        expected: i64,
    },
    /// Replaces all full-text search index entries for `record_id` inside the migration
    /// transaction so search state commits or rolls back atomically with the migration.
    ReplaceSearch {
        /// Owning record identifier whose search rows are replaced.
        record_id: String,
        /// Replacement search entries for draft and published scopes.
        entries: Vec<StoredSearchEntry>,
    },
    /// Moves the former slugs of a renamed slug field to its new name (ADR 0105). Applied after
    /// the slug claims of the migration, in the order given.
    RenameFormerSlugs {
        /// Content type key whose field is renamed.
        record_type: String,
        /// Field name before the migration.
        from: String,
        /// Field name after the migration.
        to: String,
    },
}

/// An append-only editorial or administrative audit event (ADR 0072).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    /// Unique audit event identifier.
    pub id: String,
    /// Event timestamp in Unix seconds.
    pub timestamp: String,
    /// Optional user ID of the actor who performed the action.
    pub actor_id: Option<String>,
    /// Username or principal label of the actor.
    pub actor_username: String,
    /// Machine-readable action name (for example, `"record.published"`).
    pub action: String,
    /// Resource kind or content type affected by the action.
    pub resource_type: String,
    /// Identifier of the affected resource.
    pub resource_id: String,
    /// Structured JSON metadata associated with the event.
    pub details: Value,
}

/// A typed outbound relation or media reference extracted from a record payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationReference {
    /// Field path where the reference occurs.
    pub path: String,
    /// Required target content type key.
    pub target_type: String,
    /// Referenced target record identifier.
    pub target_id: String,
    /// Optional scalar equality filter that the target record must satisfy.
    pub filter: serde_json::Map<String, Value>,
}

impl RelationReference {
    /// Returns whether `data` satisfies every scalar equality predicate in `self.filter`.
    #[must_use]
    pub fn matches_filter(&self, data: &Value) -> bool {
        self.filter
            .iter()
            .all(|(field, expected)| data.get(field) == Some(expected))
    }
}

/// Error raised when a record references a missing, trashed, wrong-type or filter-mismatched target.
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

/// Error raised when deleting or trashing a record still referenced by another active record.
#[derive(Debug)]
pub struct InboundReference {
    /// Identifier of the referencing record.
    pub record_id: String,
    /// Content type key of the referencing record.
    pub record_type: String,
    /// Whether the inbound reference comes from the published snapshot rather than the draft.
    pub published: bool,
    /// Field path holding the reference.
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

/// Callback used by storage to inspect a candidate record payload for references to a target type.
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
    /// Whether the claim belongs to the base record or a translation.
    pub scope: ClaimScope,
    /// Schema name of the slug field.
    pub field: String,
    /// Locale tag (or empty string for shared/default records).
    pub locale: String,
    /// Canonical slug string value.
    pub value: String,
    /// Whether the claim comes from the draft or published revision.
    pub source: ClaimSource,
}

/// Whose slug a claim is: the record's own fields, or one of its translations.
/// The two never conflict with each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClaimScope {
    /// Base record field.
    Record,
    /// Translation overlay field.
    Translation,
}

impl ClaimScope {
    /// Returns the stored database representation of this claim scope.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Translation => "translation",
        }
    }

    /// Parses a stored claim scope string (`"record"` or `"translation"`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "record" => Some(Self::Record),
            "translation" => Some(Self::Translation),
            _ => None,
        }
    }
}

/// Revision source of a slug claim (`draft` or `published`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClaimSource {
    /// Claim held by the current draft revision.
    Draft,
    /// Claim held by the live published revision.
    Published,
}

impl ClaimSource {
    /// Returns the stored database representation of this claim source.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
        }
    }

    /// Parses a stored claim source string (`"draft"` or `"published"`).
    #[must_use]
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
    /// Content type key of the owning record.
    pub record_type: String,
    /// Base record or translation claim scope.
    pub scope: ClaimScope,
    /// Locale tag (or empty string for shared records).
    pub locale: String,
    /// Schema name of the slug field.
    pub field: String,
    /// Claimed canonical slug value.
    pub value: String,
    /// Draft or published source.
    pub source: ClaimSource,
    /// Owning record identifier.
    pub record_id: String,
}

/// A slug that a record had while published and no longer has (ADR 0105).
///
/// The database keeps these rows itself: triggers on `slug_claims` add one when a published
/// claim goes away and remove it when any record publishes that slug again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormerSlug {
    /// Content type key of the owning record.
    pub record_type: String,
    /// Base record or translation scope the slug belonged to.
    pub scope: ClaimScope,
    /// Locale tag (or empty string for shared records).
    pub locale: String,
    /// Schema name of the slug field.
    pub field: String,
    /// The former slug.
    pub value: String,
    /// Record the slug leads to.
    pub record_id: String,
    /// Slug the record now has published in the same scope, language and field, if any.
    pub current: Option<String>,
}

/// Selects former slugs for [`ContentRepository::former_slugs`].
#[derive(Debug, Clone, Copy)]
pub enum FormerSlugQuery<'a> {
    /// Every language in which `value` was a slug of a record of the type.
    Value {
        /// Content type key.
        record_type: &'a str,
        /// Schema name of the slug field.
        field: &'a str,
        /// The former slug.
        value: &'a str,
    },
    /// Every former slug of a content type.
    Type(&'a str),
    /// Every former slug of one record.
    Record(&'a str),
}

/// Raised when a slug claim is already held by another record. The write that
/// asked for it is rolled back in the same transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlugConflict {
    /// Name of the conflicting slug field.
    pub field: String,
    /// Conflicting slug value already held by another record.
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

/// Error raised when creating a second active record for a singleton content type.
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
    /// Snapshot of the trashed record metadata and draft data.
    pub record: Record,
    /// Unix seconds, like the other record timestamps.
    pub deleted_at: String,
    /// Optional user identifier of the actor who trashed the record.
    pub deleted_by: Option<String>,
}

/// Status of a review request (ADR 0085).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    /// Waiting for reviewer decision.
    InReview,
    /// Approved for publication on the matching revision.
    Approved,
    /// Sent back to the author with feedback.
    Rejected,
}

impl ReviewStatus {
    /// Returns the stored database representation of this review status.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InReview => "in_review",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    /// Parses a stored review status string (`"in_review"`, `"approved"` or `"rejected"`).
    #[must_use]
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
    /// Owning record identifier.
    pub record_id: String,
    /// Exact draft revision covered by this review state.
    pub revision: i64,
    /// Current review status (`InReview`, `Approved` or `Rejected`).
    pub status: ReviewStatus,
    /// User identifier of the author who requested review.
    pub requested_by: Option<String>,
    /// User identifier of the reviewer who approved or rejected the revision.
    pub decided_by: Option<String>,
    /// Optional editorial review note or rejection reason.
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
    /// Auto-assigned delivery row identifier.
    pub id: i64,
    /// Configured webhook name (or form webhook identifier).
    pub webhook: String,
    /// Destination HTTP or HTTPS URL.
    pub url: String,
    /// Event name delivered in `X-Seder-Event`.
    pub event: String,
    /// Serialised JSON request body.
    pub body: String,
    /// Legacy `X-Seder-Signature` HMAC-SHA256 digest over `body`.
    pub signature: Option<String>,
    /// `X-Seder-Signature-V2`: HMAC over `signed_at` and the body, so a receiver can reject a
    /// replayed delivery. Set together with `signed_at` when the delivery is queued.
    pub signature_v2: Option<String>,
    /// Unix seconds at which `signature_v2` was made.
    pub signed_at: Option<i64>,
    /// `pending`, `delivered` or `failed`.
    pub status: String,
    /// Number of delivery attempts executed so far.
    pub attempts: i64,
    /// Error summary from the latest failed delivery attempt, if any.
    pub last_error: Option<String>,
    /// Unix seconds when the next retry is eligible.
    pub next_attempt_at: i64,
    /// Creation timestamp in Unix seconds.
    pub created_at: i64,
    /// Last modification timestamp in Unix seconds.
    pub updated_at: i64,
}

/// One translation entry in a transactional content bundle import (`seder content import`).
#[derive(Debug, Clone)]
pub struct ImportBundleTranslation {
    /// Locale tag for this translation.
    pub locale: String,
    /// Draft translation JSON payload.
    pub draft_data: Value,
    /// Slug claims extracted from `draft_data`.
    pub draft_claims: Vec<SlugClaim>,
    /// Whether this translation should be marked published after import.
    pub published: bool,
    /// Published translation payload when distinct from `draft_data`.
    pub published_data: Option<Value>,
    /// Slug claims extracted from the published translation payload.
    pub published_claims: Vec<SlugClaim>,
}

/// One record entry in a transactional content bundle import (`seder content import`).
#[derive(Debug, Clone)]
pub struct ImportBundleRecord {
    /// Stable record identifier to upsert.
    pub id: String,
    /// Content type key of the record.
    pub record_type: String,
    /// Optional locale tag for document-localised records.
    pub locale: Option<String>,
    /// Draft JSON payload to store.
    pub draft_data: Value,
    /// Outbound relation references in `draft_data`.
    pub draft_references: Vec<RelationReference>,
    /// Slug claims extracted from `draft_data`.
    pub draft_claims: Vec<SlugClaim>,
    /// Whether the record should be published after import.
    pub published: bool,
    /// When `published` is true and the live snapshot differs from `draft_data`.
    pub published_data: Option<Value>,
    /// Outbound relation references in the published snapshot.
    pub published_references: Vec<RelationReference>,
    /// Slug claims extracted from the published snapshot.
    pub published_claims: Vec<SlugClaim>,
    /// Per-locale translations imported alongside the base record.
    pub translations: Vec<ImportBundleTranslation>,
    /// Whether the record type is a singleton.
    pub singleton: bool,
    /// Parent field name when `record_type` is a hierarchical taxonomy; `apply_content_bundle`
    /// verifies that the resulting vocabulary graph is acyclic inside the same transaction.
    pub hierarchy_field: Option<String>,
}

/// Counts returned by [`MigrationAndMetaRepository::apply_content_bundle`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportBundleOutcome {
    /// Number of base records created or updated.
    pub records_written: usize,
    /// Number of base records published live.
    pub records_published: usize,
    /// Number of per-locale translations written.
    pub translations_written: usize,
    /// Number of stale records removed because `--prune` was enabled.
    pub records_pruned: usize,
}

/// Persisted outcome of an idempotent REST mutation keyed by `Idempotency-Key` (ADR 0094).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    /// Scoped key combining endpoint/actor namespace and caller `Idempotency-Key`.
    pub scope_key: String,
    /// SHA-256 hex digest of the canonical request payload.
    pub request_hash: String,
    /// HTTP status code persisted on completion (`0` while in flight).
    pub status_code: u16,
    /// Serialised JSON response body (or crash-recovery sentinel).
    pub response_body: String,
    /// Creation timestamp in Unix seconds.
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
    Acquired {
        /// Unique fencing token owned by this in-flight request.
        claim_token: String,
    },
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
    /// Scoped idempotency key previously claimed by the caller.
    pub scope_key: String,
    /// Fencing token returned by [`WebhookAndFormRepository::claim_idempotency_key`].
    pub claim_token: String,
    /// Final HTTP status code to persist for replay.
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
    /// Current draft record row.
    pub draft: Record,
    /// Live published record snapshot, if published.
    pub published: Option<Record>,
    /// Publication state and schedule metadata.
    pub publication: Publication,
}

/// Point-in-time snapshot of all published records, publication metadata, and translations
/// for a set of content types, read in a single database transaction.
#[derive(Debug, Clone)]
pub struct PublishedManifestSnapshot {
    /// Published records and their publication metadata.
    pub records: Vec<PublishedManifestRow>,
    /// Per-record translations keyed by base record identifier.
    pub translations: HashMap<String, Vec<RecordTranslation>>,
}

/// Complete point-in-time read-only snapshot of store state used by `seder verify` so checks
/// never observe torn writes across concurrent requests or pooled connections.
#[derive(Debug, Clone)]
pub struct StoreVerificationSnapshot {
    /// Distinct content type keys present in `records`.
    pub record_types: Vec<String>,
    /// All active (non-trashed) draft records.
    pub live_records: Vec<Record>,
    /// All live published snapshots.
    pub published_records: Vec<Record>,
    /// `(record_id, record_type)` pairs whose `published_revision` is set but missing from `record_revisions`.
    pub published_missing_revision_ids: Vec<(String, String)>,
    /// All trashed records currently in the trash.
    pub trashed_records: Vec<TrashedRecord>,
    /// All stored translations grouped by owning record identifier.
    pub translations: HashMap<String, Vec<RecordTranslation>>,
    /// All rows persisted in `slug_claims`.
    pub slug_claims: Vec<StoredSlugClaim>,
    /// Orphaned or mismatched rows between `slug_claim_owners` and `slug_claims`.
    pub slug_claim_owner_anomalies: Vec<String>,
    /// All entries currently indexed in full-text search.
    pub search_entries: Vec<StoredSearchEntry>,
    /// Backend-level structural integrity errors (e.g. SQLite `quick_check` / `foreign_key_check`).
    pub storage_integrity_errors: Vec<String>,
}

/// Opens a read-write repository for `database_url` (PostgreSQL or SQLite) and ensures
/// tables, indexes and startup maintenance invariants are initialised.
///
/// # Errors
///
/// Returns a [`StorageError`] if connecting to the database or running startup DDL fails.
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
///
/// # Errors
///
/// Returns a [`StorageError`] if the database cannot be opened read-only or connected to.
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
///
/// # Errors
///
/// Returns a [`StorageError`] if pool configuration parsing fails or the database cannot be opened.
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
