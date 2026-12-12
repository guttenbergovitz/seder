# Seder CMS status

**Last assessed:** 2026-12-12

**Rust toolchain:** 1.100.1 (pinned)
**Workspace version:** 0.8.0

## Verified implementation

The workspace has four crates: `schema` loads and validates the ordered YAML
content registry; `storage` provides SQLite and PostgreSQL document
repositories; `application` centralises content lifecycle, validation and
MiniJinja rendering; `api` serves GraphQL, authenticated server-rendered
administration and public article pages.

Slice 1 is implemented for the current constrained workflow. Editors can
create drafts, preview them, publish, and continue editing while the prior
published snapshot remains public. SQLite persistence survives repository
reopen. The capability assessment records the exact boundaries and unverified
PostgreSQL state.

## Verification state

On Rust 1.100.1, `task check` passes formatting, Clippy with warnings denied,
all workspace tests, all-targets compilation and Rust documentation. The run
includes 3 admin tests, 16 GraphQL tests, 1 application test, 10 schema tests
and 6 SQLite tests. Five PostgreSQL tests are explicitly ignored because no
test database is configured; the adapter remains unverified for this release.

ADR 0024, 0026, 0028 and 0029 are accepted and implemented to their stated
scope. ADR 0025 (standalone default deployment) and ADR 0027 (forms API
exception) remain proposals. Semantic schema migration planning, full theme
support, media management, persisted users/roles, durable sessions and
project initialisation remain planned. See the [roadmap](documentation/ROADMAP.md)
and [capability assessment](documentation/product/assessment.md).
