+++
title = "System guarantees"
description = "What Seder guarantees today across schema evolution, migrations, concurrency, visibility, delivery and recovery — and where the explicit boundaries lie."
weight = 1
+++

Seder treats content models and stored data as an engineered contract rather than
best-effort configuration. This page states what the current release guarantees,
how each guarantee is enforced, and which limits remain your operational
responsibility.

Every guarantee below describes implemented behaviour. Planned extensions are
tracked separately in the repository roadmap and ADRs.

## Content lifecycle in practice

Seder separates inspection, data migration, backup and recovery into distinct
commands so changes can be checked before they reach production:

```sh
seder schema-plan                                          # 1. Plan schema impact without writing
seder migrate --dir ./migrations --dry-run                 # 2. Preview transforms & lossless/destructive safety
seder migrate --dir ./migrations --backup ./before-mig.db  # 3. Verified SQLite backup + locked transactional apply
seder verify                                               # 4. Verify full store integrity read-only
seder                                                      # 5. Start (rechecks schema & data)
```

For full command flags and exit codes, see [Command line](@/reference/cli.md) and
[Upgrading and migrations](@/getting-started/upgrading.md).

## Guarantee summary

| Area | Implemented guarantee | Enforcement mechanism |
| --- | --- | --- |
| Schema drift | Incompatible stored data never starts silently | Startup compares normalised `SCHEMA_PATH` against the stored schema and validates every draft and published snapshot before binding traffic. |
| Offline verification | Store integrity can be verified strictly read-only from one consistent snapshot before cutover | `seder verify [--json]` (and `schema-plan`, exports, and `--dry-run` commands) open storage read-only (`SQLITE_OPEN_READ_ONLY` + `query_only = ON` on SQLite; `default_transaction_read_only = on` without `INIT_LOCK` on PostgreSQL) with zero DDL or backfill. `verify_store_snapshot` reads inside one consistent transaction (`DEFERRED` + `PRAGMA quick_check`/`foreign_key_check` on SQLite; `REPEATABLE READ READ ONLY` on PostgreSQL), validating drafts, published snapshots, translations, `slug_claims` + `slug_claim_owners`, relation/media references and full-text search rows; exits `0` when clean, `1` on drift, and `2` (emitting `{"ok":false,"error":"..."}` with `--json`) on CLI or runtime errors. |
| Multi-instance schema | Two instances cannot silently overwrite each other's schema checkpoint | Schema checkpoint writes use compare-and-swap against the previously read checkpoint. |
| Data migrations | Each migration file commits atomically, holds a fenced exclusive lock, respects `ACCEPT_SCHEMA_CHANGE=1`, preserves history order and leaves live indexes consistent | Exclusive migrator lock with background lease-renewal heartbeat (`renew_migration_lock`) and transactional owner fencing inside `apply_migration` (`StorageError::MigrationLockLost`) across SQLite and PostgreSQL; per-file cumulative `--dry-run` simulation matching apply validation (including intra-stage slug-claim collisions); refuses empty `operations: []` and `rename_field.from` typos; honours `ACCEPT_SCHEMA_CHANGE=1` from the environment instead of accepting dropped fields silently; canonical checksums ignore YAML reformatting while refusing tampered, missing or back-inserted files; one revision bump per touched record; atomic `slug_claims` and full-text search updates inside `apply_migration`; optional `--backup <path>` verified SQLite snapshot taken after acquiring the lock when pending migrations exist. |
| Atomic bundle imports | Role and content imports commit all-or-nothing, clear stale schedules, check hierarchy cycles, and protect system role definitions | `seder roles import` validates against `SCHEMA_PATH`, checks in-use roles identically in dry-run and apply, allows customised `editor`/`viewer` permission matrices to round-trip while keeping system role definitions immutable, and commits in one transaction; `seder content import` checks bundle-wide slug clashes, duplicate singletons, filtered relations, translation references, and taxonomy cycles identically in dry-run and apply, clears stale schedules on promoted records, fails on search reindex errors, and commits in one transaction on SQLite and PostgreSQL. See [Environment promotion](@/developer-guide/promotion.md). |
| Draft isolation | Saving a draft never alters the live published snapshot | Draft and published snapshots are stored separately; publishing is explicit on Admin, REST and GraphQL, and disabled on MCP. |
| Concurrency | Stale writes, stale publishes, and retried mutations are handled safely | Revision-based optimistic concurrency via `If-Match` (accepting `"<rev>"` or verbatim draft ETags `"<rev>-<hex>"`, comparing the leading revision) and `expected_revision`; revision-pinned publishing on REST and GraphQL; fenced (`claim_token`) atomic claim-and-transactional-commit `Idempotency-Key` replay/conflict/in-progress/crash-recovery checks on REST create (including `publish: true`), publish, and unpublish (`SQLite` & `PostgreSQL`); strong body-hash `ETag` headers across public reads, lists, and drafts for `If-None-Match`. |
| Slug uniqueness | Duplicate slugs cannot slip through under concurrent writes | Record and translation slugs are enforced by literal `UNIQUE` / `PRIMARY KEY` constraints (`slug_claims` + `slug_claim_owners`) inside the write transaction without table-wide locking. Database triggers on `slug_claims` remember a published slug that changes in the same transaction (`former_slugs`), and remove it when any record publishes it again. |
| Referential integrity | Referenced records cannot be deleted silently | SQLite foreign keys are enabled; deletion protection checks relation references; `seder content import --prune` refuses to trash records still referenced by the bundle. |
| Visibility & access | Hidden fields and role rules hold across every interface | `hidden_from_public` and custom `TypePolicy` rules (`all`/`own`/`none`, `editable`/`readonly`/`hidden`) live in `application` and apply to Admin, REST, GraphQL, MCP, webhooks and exports. An API token limited to a role never exceeds that role or its owner. |
| Transactional audit trail | Core content mutations, scheduled publications, and content bundle imports never succeed without an audit row | Create, update, publish, unpublish, restore-revision and trash writes across Admin, REST, GraphQL and MCP, background scheduled publishes/expiries (`scheduled.publish` / `scheduled.unpublish`), and `seder content import` bundles (`content.import`) persist their `audit_events` row inside the same database transaction; an audit insert failure rolls back the mutation. |
| Outbox durability | Refused changes never queue webhooks or form e-mails | Webhook and form-notification deliveries are written in the same transaction as the triggering change; retries reuse `X-Seder-Delivery`. |
| SQLite backup & restore | Backups and restores are integrity-checked before replacing files | `seder backup` uses `VACUUM INTO` to a temp file, verifies integrity, renames atomically and sets mode `0600`; `seder restore` checks integrity and clears old `-wal`/`-shm` files. |
| Storage parity | SQLite and PostgreSQL expose matching repository semantics | Shared six-trait `Repository` contract guarded by `crates/api/tests/architecture.rs`, the 1:1 guarantees suite (`crates/api/tests/guarantees_matrix.rs`), the fault-injection and concurrency suite (`crates/api/tests/fault_injection.rs`), and live PostgreSQL integration tests in CI (including fencing, lock timeouts and dead-connection pool recovery). |

## Schema evolution and migrations

- **Dry-run before start:** `seder schema-plan` reads `SCHEMA_PATH` and the
  database without writing. It exits `0` when startup would proceed, `2` when
  startup requires `ACCEPT_SCHEMA_CHANGE=1`, and non-zero when startup would be
  refused.
- **No override for invalid data:** `ACCEPT_SCHEMA_CHANGE=1` only acknowledges
  removed fields or types that still hold stored values, record kinds moved
  between collection, singleton, taxonomy and component, removed or changed
  locales, or changed forms. Stored values that fail the new validation rules
  always block startup.
- **Explicit data transforms:** `seder migrate --dry-run` validates migration
  files, checks history order and checksums, and classifies every planned
  operation as `lossless` or `destructive` without writing. During apply,
  `seder migrate` takes an exclusive database lock, commits each file's data
  writes, `slug_claims` and migration record in one transaction, bumps each
  touched record's revision once, and refreshes the live full-text search index
  so `seder verify` passes immediately. Pass `--backup <path>` on SQLite to take
  a verified snapshot before writing.

See [Upgrading and migrations](@/getting-started/upgrading.md) for the exact
classification table and YAML migration syntax.

## Concurrency, publishing and visibility

- **Explicit publishing:** omitting `publish` saves a draft; publishing requires
  an explicit action. Scheduled publications recheck approval status and slug
  constraints before going live.
- **Partial updates:** writes update only the fields included in the payload;
  omitted fields keep their stored values, and `null` clears a field.
- **Soft delete and recovery:** deleting a record moves it to the Trash, hiding
  it from public and admin read paths while releasing its slug. Restoring a
  trashed record brings it back as a draft, never directly live.
- **Guarded agent access:** `/mcp` defaults to read-only. Even when draft
  authoring is enabled in Admin, MCP cannot publish records. See
  [MCP agent server](@/developer-guide/mcp-agent-server.md).
- **Private fields:** fields marked `hidden_from_public` are excluded from
  anonymous API responses, derived values, translations, webhook payloads,
  `--published-only` exports, Markdown views, and MCP schema views. Full
  `seder content export` (without `--published-only`) intentionally carries
  drafts and private fields for backup/environment promotion, writes canonical
  files with mode `0600` on Unix, and prints a notice when `hidden_from_public`
  fields are present.

## Delivery, backups and code safety

- **At-least-once webhooks:** queued deliveries survive restarts because they
  are committed with the triggering write. Receivers should deduplicate on the
  `X-Seder-Delivery` header. See [Webhooks](@/developer-guide/webhooks.md).
- **Consistent SQLite recovery:** take backups online with `seder backup`. Stop
  the server before running `seder restore`. See
  [Deployment](@/developer-guide/deployment.md#backups).
- **Compile-time & supply-chain safety baseline:** the Rust workspace forbids
  `unsafe_code` and denies `unwrap_used`, `expect_used`, `panic`, `todo`,
  `dbg_macro` and `clone_on_ref_ptr` in production code. CI gates every pull
  request and branch push on `cargo-deny` (`deny.toml`) covering advisories,
  licences, bans and sources.
- **PostgreSQL TLS, keepalives, pool bounds and recovery:** PostgreSQL
  connections support `sslmode=disable`, `prefer`, and `require` via pure-Rust
  `rustls` (with optional custom CA bundle `SEDER_POSTGRES_CA_CERT`), enable TCP
  keepalives, validate pool size (`SEDER_POSTGRES_POOL_SIZE`, 1..=128) and
  per-session timeouts (`SEDER_POSTGRES_CONNECT_TIMEOUT_MS`,
  `SEDER_POSTGRES_LOCK_TIMEOUT_MS`, `SEDER_POSTGRES_STATEMENT_TIMEOUT_MS`) at
  startup, probe stale idle connections before reuse, replace closed or dropped
  connections automatically on checkout, and disable the 30-second HTTP
  `statement_timeout` by default for offline maintenance CLI commands.

## Explicit boundaries and non-guarantees

Knowing where a guarantee stops is as important as knowing what is guaranteed:

- **No automatic migration rollback:** Seder does not reverse applied data
  migrations. Rolling back a migration or destructive schema change requires
  restoring a pre-change backup (`seder restore` on SQLite, or your database
  backup tool on PostgreSQL).
- **Multi-file migrations are not atomic across files:** each migration file
  commits in its own transaction. If the second file in a directory fails, the
  first remains applied and the failed file is retried as a whole.
- **PostgreSQL backups:** `seder backup`, `seder restore` and
  `seder migrate --backup` apply to SQLite only; use standard PostgreSQL tools
  (`pg_dump` or database snapshots) for PostgreSQL backups before migrating.
- **Transactional audit scope:** per-mutation transactional `audit_events` cover
  Admin, REST, GraphQL and MCP core content mutations (`create`, `update`,
  `publish`, `unpublish`, `restore-revision` and `trash`), background scheduled
  publications/expiries (`scheduled.publish`, `scheduled.unpublish`), and
  bundle-level `seder content import` runs (`content.import`). Individual
  translation edits do not currently write separate per-locale `audit_events` rows.
- **Verification after acknowledged schema drops:** accepting removed fields or
  types with `ACCEPT_SCHEMA_CHANGE=1` lets the server start while keeping legacy
  values in storage, whereas `seder verify` checks every stored record strictly
  against the current `SCHEMA_PATH`. Migrate or clean orphaned values before
  expecting `seder verify` to exit `0`; run `seder reindex-search` to rebuild
  the search index and purge orphaned search rows.
- **Two-factor scope:** TOTP two-factor sign-in applies to local password
  sign-in only; OpenID Connect SSO sessions and personal API tokens are not
  covered by TOTP. See [Security](@/developer-guide/security.md).

{% notice() %}
Treat this page as a contract for the current release. Before relying on any
workflow in production, test your backup, schema plan and migration sequence
against a copy of your database.
{% end %}
