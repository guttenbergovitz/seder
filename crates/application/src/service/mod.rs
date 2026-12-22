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
pub use drafts::is_portable_record_id;
pub use review::ReviewDecision;
mod search;
mod trash;
mod verify;
pub use verify::{
    VerificationCategory, VerificationIssue, VerificationReport, VerificationSummary,
};
