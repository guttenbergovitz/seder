//! `ContentService` operations, split by concern. Each submodule adds one `impl` block.

mod access;
mod audit;
mod core;
mod drafts;
mod media;
mod publication;
#[cfg(test)]
pub(crate) mod read;
#[cfg(not(test))]
mod read;
mod review;
pub use access::ApiActor;
pub use drafts::{extract_slug_claims, is_portable_record_id};
pub use review::ReviewDecision;
mod search;
pub use search::{expected_search_entries_for_record, reindex_migrated_record};
mod sources;
pub use sources::{SourceReport, WithdrawnItem};
mod trash;
mod verify;
pub use verify::{
    VerificationCategory, VerificationIssue, VerificationReport, VerificationSummary,
};
mod workspace;
