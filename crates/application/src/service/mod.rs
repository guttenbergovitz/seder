//! `ContentService` operations, split by concern. Each submodule adds one `impl` block.

mod access;
mod audit;
mod core;
mod drafts;
mod media;
mod publication;
mod read;
mod review;
pub use review::ReviewDecision;
mod search;
mod trash;
