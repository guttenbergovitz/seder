# Slice 0: capability assessment baseline

**Assessment date:** 2026-12-12

**Branch:** `feature/project-direction`
**Toolchain:** Rust 1.100.1, pinned by `rust-toolchain.toml`

For the current release scope and verification, see [STATUS.md](../../STATUS.md)
and the [changelog](../../CHANGELOG.md). This document records the repository
state inspected for the original product mandate.
Code presence alone is not treated as proof: the evidence column describes
what was exercised. The scope was README/STATUS, workspace manifests, current
architecture and ADRs, schema, storage, API and integration tests.

## Summary

Seder currently provides four Rust crates: YAML schema parsing, SQLite and
PostgreSQL repository implementations, shared application services with
MiniJinja rendering, and an API with GraphQL plus a server-rendered editorial
workflow. Slice 1 now provides bootstrap administrator authentication,
registry-driven article forms, drafts, preview, publication snapshots and
public article rendering. Theme installation, media management, persisted
users and `seder init` remain future work.

Several documents described planned features as implemented. README, STATUS,
ROADMAP and architecture pages need to be read as historical planning until
reconciled with code. Current verification also finds formatting and lint
failures, two failing GraphQL filter tests, and unexercised PostgreSQL paths.

## Capability matrix

| Capability | Classification | Evidence and limits |
| --- | --- | --- |
| YAML schema parsing into ordered collection, singleton and taxonomy maps | Implemented and verified | `crates/schema`; schema tests pass. Runtime grammar currently supports a small field enum. |
| Scalar validation for text, integer and boolean, plus set/relation forms | Implemented and verified, incomplete | Schema validation suite passes; limited field kinds and no complete registry-wide semantic validation. |
| Repeatable `collection` field | Implemented and verified, incomplete | Ordered arrays of typed nested entries, bounded by a configurable limit; admin supports add, remove and reordering. Nested collection fields are rejected, and other field kinds remain planned. |
| `textarea` and `select` fields | Implemented and verified | Multiline strings and ordered option maps use shared validation, application defaults and native editor controls. |
| Publishing scalar fields | Implemented | Slugs, dates, datetimes and numbers share validation and write preparation across GraphQL and admin. Datetimes are stored in UTC and slugs can be generated from a declared source. See [ADR 0032](../adr/0032-publishing-scalar-fields.md). |
| SQLite document CRUD | Implemented and verified | SQLite storage tests pass. |
| PostgreSQL repository | Implemented but incomplete verification | Implementation and tests exist. Tests are reported as ignored by default; explicitly running them requires `TEST_POSTGRES=1` and a test database, and a connection failure fails the suite. This follow-up did not verify PostgreSQL. |
| GraphQL health, reads, lists and CRUD mutations | Implemented and verified for current tests | At initial assessment, 2 filter tests failed with `malformed JSON`; the SQLite filter parameter index was corrected in the follow-up, and all 16 GraphQL integration tests now pass. |
| Locale and base record fields with basic localized lookup | Implemented but incomplete | API/store paths exist. Lookup caps candidate reads at 100; locale filtering after paginated storage results can underfill or omit expected list results. No field-level translation model is implemented. |
| Schema hash drift gate | Implemented but incomplete | Raw YAML hash and `ACCEPT_SCHEMA_CHANGE`; not semantic diff, dry-run planning or data compatibility validation. |
| Dynamic forms and registry-driven admin navigation | Implemented and verified, incomplete | Slice 1 article forms and collection navigation are server-rendered by the API; field coverage is limited. |
| Authentication, sessions, permissions and CSRF | Implemented and verified, incomplete | Bootstrap credentials, Argon2id password hash, in-memory sessions and CSRF checks are exercised. Persisted users, roles and granular capabilities are absent. |
| Drafts, publication and preview | Implemented and verified, incomplete | Revision snapshots preserve the published copy while a newer draft is edited. Records report draft, published or changed status with publication times, and editors can publish unsaved changes, discard draft changes or unpublish. Editors can schedule publication and expiry of a saved revision. Older revisions can be restored, and writes carry optimistic concurrency: a stale `expected_revision` or `If-Match` returns 409. |
| Structured rich text | Implemented and verified, incomplete | A text-only ProseMirror subset is validated on every write and returned as JSON. Media and embed nodes are planned. See [ADR 0041](../adr/0041-text-only-rich-text.md). |
| Public routing, templates and site rendering | Implemented and verified, incomplete | MiniJinja renders the public article route with autoescaping. Theme discovery, inheritance, route configuration and template reload are absent. |
| Media uploads and library | Implemented and verified, incomplete | A built-in media type stores uploaded originals with title, alt text, focal point and file facts, serves published originals and works with relation fields. `file` and `image` fields reference media with resolved assets. Embedded Murklet serves focal-point variants. S3 storage and file replacement are absent. See [ADR 0049](../adr/0049-media-uploads-and-original-delivery.md). |
| `seder init` and starter project | Missing | There is no CLI; startup reads environment configuration and serves the API. |
| Shared query/application service layer | Implemented and verified, incomplete | GraphQL, admin and public rendering use `crates/application`; query filtering currently scans a capped in-memory result set. |
| Production error policy | Improved, residual audit needed | New Slice 1 paths use fallible handling; existing code should continue to be audited for panic-oriented paths. |

## Verification record

Commands were run on the pinned Rust 1.100.1 toolchain. Results reflect the
workspace at assessment time; known failures were retained, not waived.

| Command | Result |
| --- | --- |
| `task --list` | Available project commands enumerated. |
| `task check` | Failed at `cargo fmt --check`; existing Rust source is not fully rustfmt-formatted. |
| `task lint` | Failed: Clippy `get_first` at `crates/storage/src/postgres.rs` lines 110, 134 and 189; unused `schema` dependency warning in `crates/storage/Cargo.toml`. |
| `task test` | 11/13 GraphQL integration tests pass; `test_graphql_filter` and `test_graphql_filter_and_sort` fail with `malformed JSON`. |
| `cargo test --workspace --locked --no-fail-fast` | Schema 10/10 pass; API 11/13 pass; storage reports 10 tests but 5 PostgreSQL cases are no-ops without a configured database. |
| `cargo check --workspace --all-targets --locked` | Passes with unused `schema` dependency warning. |
| `task doc` | Passes after correcting rustdoc warning flag forwarding in Taskfile and CI. |

The Docker daemon was unavailable in the assessment environment, so no image
build or container deployment was verified. The PostgreSQL suite must be run
against an explicitly configured test database before claiming backend parity.

## Baseline repair follow-up

After the initial assessment, the whole workspace was formatted. The SQLite
filter SQL now binds the filter JSON at parameter 2, after the record type at
parameter 1. The filter and filter-plus-sort GraphQL tests now pass. Clippy's
`get_first` findings were changed to `rows.first()`, and the unused `schema`
dependency was removed from the storage manifest and lockfile.

PostgreSQL integration tests are `#[ignore]` by default, so Cargo reports
their status instead of counting silent early returns as passes. An explicit
run requires `TEST_POSTGRES=1`, `DATABASE_URL` and `task test-postgres`;
connection failure fails the suite. No PostgreSQL test database was
available for this follow-up.

ADR 0028 was accepted and implemented. `listDocuments` keeps `type` as a
required argument and groups filter, locale, sorting and pagination under the
`options` input object. Integration tests cover the input type, defaults,
filters, sorting, locale and pagination.

`task check` now passes formatting, Clippy with warnings denied, all workspace
tests, `cargo check` and Rust documentation. All 16 GraphQL integration tests
pass. Five PostgreSQL tests are
reported as ignored by default; a configured PostgreSQL database was not
available for this follow-up. See `STATUS.md` for current gate state.

## Project tracking baseline

Seder did not previously have a Beads workspace. Beads 1.3.4 is now
initialised locally with prefix `seder`; the product evolution epic is
`seder-aze`, and its child issues track Slice 0, verification repair, and
Slices 1-8 with dependencies. Slice 0 (`seder-aze.1`), API contract decision
(`seder-aze.11`) and verification repair (`seder-aze.2`) are closed. The first
editorial workflow (`seder-aze.3`) is now ready. Issue data is in the local
Dolt database and is not included in the source working tree.

| Practice in `../idavoll` and `../ravner` | Seder adoption |
| --- | --- |
| `bd` is the durable issue tracker; Markdown records roadmap intent, not the live task list. | Adopted in `documentation/ROADMAP.md`, `AGENTS.md` and the Beads guide. |
| Agent instructions point to `bd prime`; issues have dependencies and acceptance criteria. | Adopted; the `seder-aze` epic has staged child issues with blockers. |
| Dolt history syncs over `refs/dolt/data`; JSONL is only an export. | Configured to the GitHub origin but not synced; see the network limitation below. |
| Beads skill, agent instructions, configuration, ignore rules and hooks are versioned. | Configuration, ignore rules, hooks, AGENTS, Claude and Cursor guidance are present. The Beads skill itself could not be installed under `.agents/skills/` because that directory is read-only in this workspace; equivalent project guidance is in `documentation/guides/beads.md`. |

Initialisation found the configured `origin` but could not verify or fetch
`refs/dolt/data` because DNS/network access to GitHub was unavailable. No
remote Beads sync was performed. Versioned Beads hooks exist under
`.beads/hooks/`, but the local Git hooks path could not be configured because
this environment grants read-only access to `.git/config`. Therefore hooks
are not active in this checkout unless the maintainer configures them.

## Build and runtime baselines

Measured on the available Apple Silicon macOS host, Rust/Cargo 1.100.1, with
locked dependencies and a fresh isolated Cargo target directory. These are
local reference measurements, not release acceptance budgets.

| Measure | Result | Method and limit |
| --- | ---: | --- |
| Clean release workspace build | 59.82 s | `cargo build --workspace --release --locked`; fresh isolated target directory. |
| Warm no-op release build | 0.43 s | Same command after build cache was populated. |
| Release API executable | 8,102,672 bytes | Native macOS arm64 binary, not a Linux/musl release size. |
| Dependency graph | 453 nodes / 229 package versions | `cargo tree --workspace --locked --edges normal`; includes target-specific transitive packages. Manifests name 14 distinct direct runtime crates, including two local workspace crates. |
| External runtime services by default | 0 | SQLite local file path; PostgreSQL is optional. |
| Startup to successful `/health` | 0.356 s | Fresh temporary SQLite DB, local process and HTTP request; one run. |
| Idle resident memory | ~9,728 KiB | Process RSS after one idle second; one run. |

Startup and memory are single-run observations, not statistically stable
budgets. The repository has no production distribution artifact yet, so release
size, startup and memory should be remeasured on supported release targets.

## Documentation and architectural conflicts

1. **Headless-only versus rendered CMS.** ADR 0002 and the old architecture
   overview excluded public rendering; the product mandate asks for themes and
   public templates. Proposed ADR 0026 supersedes the renderer exclusion if
   accepted and retains headless access.
2. **GraphQL-only versus forms contract.** ADR 0005 says GraphQL is the only
   API for v1. ADR 0010 specifies public REST form-definition and submission
   endpoints. Proposed ADR 0027 treats those form routes as a narrow
   exception; none of those endpoints exists today.
3. **GraphQL as application boundary.** ADR 0005 says the admin uses GraphQL
   for all data. The mandate asks to avoid internal HTTP and share application
   services. ADR 0024 proposes the service boundary while keeping GraphQL an
   external transport.
4. **Container-first operation versus standalone default.** ADR 0021 makes
   containerised development and production the default. The mandate makes a
   directly runnable executable plus SQLite the default. ADR 0025 proposes
   superseding only the default deployment choice.
5. **Hash-only drift versus semantic migration planning.** ADR 0016 defines
   hash mismatch maintenance mode and explicit Rust migrations. The mandate
   adds semantic classification, data inspection and dry-run planning. These
   can extend ADR 0016; they are not yet implemented.
6. **Status and roadmap are stale.** STATUS claims `develop`, Phase 8 readiness
   and calls the two failing filter tests syntax issues. Current branch and
   test evidence contradict those claims. ROADMAP repeats completed setup work
   and plans revisions before the mandated editorial workflow.
7. **Architecture docs describe absent modules and APIs.** They include REST,
   OpenAPI, MySQL, media and admin as if present. Current workspace contains
   only schema, storage and API crates, and API routes are health and GraphQL.

## Proposed target architecture

The proposal preserves the existing schema, storage and GraphQL transport,
while moving shared rules into application services before adding admin and
rendering entry points. Registry validation must complete before activation;
failed reloads should retain the last valid registry.

```mermaid
flowchart TD
  Config[Configuration] --> Registry[Validated schema registry]
  Registry --> Services[Application services and typed queries]
  GraphQL[GraphQL transport] --> Services
  Admin[Server-rendered admin] --> Services
  Templates[Template renderer and explicit render context] --> Services
  Services --> Storage[Storage interface]
  Storage --> SQLite
  Storage --> PostgreSQL
```

The current application service and render boundary is implemented under
ADRs 0024 and 0026. ADR 0025 (standalone default deployment) and ADR 0027
(forms API exception) remain proposals.

## Prioritised implementation sequence

The ordered work items and live blockers are tracked in the `seder-aze` Beads
epic. This summary records their dependency order for the requested Slice 0
assessment; use `bd ready` and `bd show` for current status and acceptance
criteria.

1. **Foundation and evidence.** Reconcile product charter, current docs and
   ADR scope. Repair formatting, lint, filter tests and PostgreSQL test
   visibility before using the checks as a reliable gate.
2. **First editorial workflow.** Build a shared application boundary; add
   minimum administrator authentication; derive navigation and forms from the
   registry; persist draft and published states; preview authorised drafts;
   render public published content; retain it after restart.
3. **Schema evolution.** Compare normalised registry semantics, report
   diagnostics and compatibility, and dry-run migration plans without data
   loss.
4. **Themes and querying.** Add a constrained template system, typed shared
   queries, deterministic template fallback, routes, listings and
   pagination.
5. **Relationships and taxonomies.** Complete integrity, editing and
   classification semantics.
6. **Localisation.** Add field-level translations, locale-aware publication,
   fallback and routing.
7. **Media and rich content.** Add local media management and safe structured
   rich text.
8. **Editorial maturity.** Add revisions, restore, scheduling, optimistic
   concurrency, permissions and audit events.
9. **Distribution.** Ship direct binaries, starter project, backup/restore and
   upgrade documentation; keep frontend build tooling optional for operators.

Dependencies: the first editorial workflow needs the shared application
boundary, auth/session policy, lifecycle model, storage support and a minimum
rendering route. Themes and arbitrary content queries can remain constrained
for that slice; they must not be implied to be complete.

## First executable vertical slice

The Slice 1 workflow is implemented for the current repository configuration:
an administrator signs in, creates and edits an article draft, previews it
through an authorised route, publishes it, views its public URL, and retains
the published snapshot across later draft edits and repository reopen. The
same application service serves GraphQL, admin and public rendering. The API
workflow and GraphQL regression tests pass. Initialising a fresh project and
PostgreSQL execution remain outside the verified workflow.

ADR 0024, 0026 and 0029 record the accepted shared-service, rendering,
authentication and lifecycle decisions. The exact project directory layout
and minimum `init` experience remain open design questions; preserve current
repository conventions while investigating them.
