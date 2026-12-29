# Seder CMS status

**Last assessed:** 2026-12-29
**Rust toolchain:** 1.100.1 (pinned)
**Release:** 0.66.0

## Verified implementation

The workspace compiles into a single `seder` binary from four crates:
`schema` loads and validates the ordered YAML content and form registry;
`storage` provides SQLite and PostgreSQL repositories; `application`
centralises content lifecycle, localisation, policy evaluation, full-text
search, SMTP mailer, and MiniJinja rendering; `api` serves REST (`/api/v1`),
GraphQL (`/graphql`), native MCP (`/mcp`), authenticated server-rendered
administration (`/admin`), media derivatives (`/media`), and the optional
component catalogue (`/design-system`).

### Content model, fields, and schema evolution

- **Types:** collections, singletons (ADR 0065), reusable components (ADR 0038),
  flat and hierarchical taxonomies (ADRs 0060–0061), and configurable YAML
  forms (ADR 0010), composed from one file or modular YAML imports (ADR 0064).
- **Fields:** `text`, `textarea`, `slug` (with per-type/field/locale uniqueness
  under ADR 0070; former slugs keep leading to their record under ADR 0105), `date`, `datetime`, `number`, `integer`, `boolean`, `email`,
  `url`, single and multiple `select`, `set`, repeatable `collection` (list or
  grid display), typed `block` variants, structured ProseMirror `richtext`
  (library images, merged-cell tables, video/social/map embeds, cards of other
  records under ADR 0103), `table`, navigation `menu` (ADR 0104),
  `relation` (ordered, filtered, deletion-protected), `file`, `image`, `video`,
  `location` with geocoding (ADR 0074), bounded `json`, and read-only
  `constants` (ADR 0073), plus opt-in `seo` preset (ADR 0045) and Mastodon
  oEmbed allowlist (ADR 0076).
- **External sources (ADR 0102):** items of a JSON API are copied into a
  collection on a schedule, with explicit mapping and announced withdrawals. Sign-in by
  bearer token, header, query, HTTP Basic or OAuth 2. Live search is not built.
- **Schema safety & migrations:** semantic schema comparison and stored-data
  validation on startup and via `seder schema-plan` (ADR 0055), strictly
  read-only store inspection (`create_readonly_repository`: zero DDL, WAL
  switch, or backfill) for `seder verify [--json]`, `schema-plan`, dry-run
  migrations/imports, and exports, opt-in development schema editor in
  Settings (ADR 0063), and explicit data migrations (`seder migrate`) for
  renames, conversions, and localisation toggles (ADR 0016) with canonical
  checksums, history/ordering checks, an exclusive migrator lock with background
  lease-renewal heartbeat and transactional owner fencing (`renew_migration_lock`
  + `StorageError::MigrationLockLost`, SQLite and PostgreSQL), cumulative
  multi-file `--dry-run` simulation, single revision bumps across translations,
  atomic `slug_claims` and transactional full-text search index updates inside
  `apply_migration`, lossless/destructive dry-run classification, and pre-apply
  SQLite snapshots (`--backup`).

### Localisation, publishing, and search

- **Multi-language localisation (ADRs 0008, 0013, 0037):** instance `locales`
  and fallback chains (`none`, `default`, `chain`), per-type policies
  (`shared`, `fields` overlay, `document` edition), `record_translations` in
  SQLite and PostgreSQL, independent locale publication, translation
  completeness badges in the editor, and `hreflang` alternates.
- **Editorial lifecycle (ADRs 0043, 0047, 0072):** draft/published/changed
  separation, revision history and restore, optimistic concurrency (`ETag` /
  `If-Match` / `expected_revision`), scheduled publication and expiry, and
  audit logging (`/admin/settings/audit`), and soft delete with a **Trash**
  (`/admin/settings/trash`): restore as draft, permanent purge, slug release
  while trashed, and optional `TRASH_RETENTION_DAYS` purging (ADR 0083).
- **OpenID Connect single sign-on (ADR 0084):** opt-in through `OIDC_*`, Authorization
  Code with PKCE, library-verified ID tokens, accounts matched by verified email,
  optional auto-provisioning (off by default, never `admin`), audited sign-ins, and
  local passwords kept as break-glass. Password reset (SMTP) and TOTP 2FA follow.
- **Native full-text search & autocomplete (ADR 0019):** opt-in
  `searchable: true` fields (including flattened `richtext` AST) indexed in
  SQLite FTS5 (`unicode61 remove_diacritics 2`) and PostgreSQL `tsvector` +
  GIN across `GET /api/v1/search`, `GET /api/v1/search/suggest`, GraphQL
  `searchDocuments`, MCP `search_records`, and Admin `⌘K`.

### APIs, forms, and access control

- **Headless APIs:** REST `/api/v1` (ADRs 0069, 0094, 0095, with RFC 9110 body-hash `ETag` / `304 Not Modified`, `Cache-Control`, persisted `Idempotency-Key` on SQLite and PostgreSQL, `/api/v1/openapi.json`, `/api/v1/schema.json`, `/api/v1/manifest` incremental SSG build manifest, `seder codegen ts|openapi|json-schema|config-schema|graphql`, bounded `?expand=` under ADR 0082, opt-in `CORS_ALLOWED_ORIGINS`, and YAML content lifecycle `webhooks:` under ADR 0018), GraphQL `/graphql` (ADR 0058, with `extensions.code`, `listDocumentsPage`/`searchDocumentsPage`, and batched `assets`/publication preloading),
  native Streamable HTTP MCP `/mcp` (ADR 0077), LLM-friendly delivery
  (`/llms.txt`, `/llms-full.txt`, `Accept: text/markdown` / `?format=markdown`,
  and MCP Resources `seder://llms.txt` & `seder://content/{type}/{slug_or_id}`
  with SHA-256 `content_hash` provenance), and signed consumer draft
  previews (ADR 0079: short-lived HMAC-SHA256 tokens via
  `POST /api/v1/content/{type}/{id}/preview-token`, `GET /api/v1/preview/{token}`,
  and Admin **Live preview ↗** redirects). MCP supports schema introspection,
  live dry-run validation (`validate_document`), search, preview, and
  configurable read-only or draft-authoring policy under **Settings → Agent
  access (MCP)**. Legacy public HTML routes (`/{type}/{id}`) emit
  `Deprecation: true` headers and can be disabled with `ENABLE_PUBLIC_HTML=0`
  (ADR 0071).
- **Forms & SMTP mailer (ADR 0010):** YAML `forms:` sharing the `schema`
  validator, public `GET /api/v1/forms/{key}` and
  `POST /api/v1/forms/{key}/submissions` (rate limit, silent honeypot, RFC 9457
  validation errors), pure-Rust SMTP notifications (`lettre` + MiniJinja
  templates), webhook delivery, and the **Admin Forms Inbox** with drawers and
  CSV export.
- **Identities, custom roles, and field-level permissions (ADRs 0017, 0066,
  0078, 0106):** persisted accounts, revocable sessions, personal API bearer tokens
  under **My account** (`/admin/account`) with an optional role limit and expiry, administrator directory under
  **Users & access** (`/admin/settings/users`), operator recovery via
  `RECOVERY_PASSWORD=... seder reset-admin <username>`, and Directus-style
  **Roles & permissions** (`/admin/settings/roles`) with custom roles,
  record-level ownership scopes (`all` / `own` / `none`), and field-level rules
  (`editable` / `readonly` / `hidden`) enforced across Admin, REST, GraphQL,
  and MCP, plus CLI promotion via `seder roles export` (transactional snapshot
  + atomic file write), `seder roles import` (schema-validated,
  system-role-protected, transactional YAML/JSON import with `--dry-run` and
  `--prune`), and single-transaction `seder content export|import`.

### Media, admin UX, and design system

- **Media library (ADRs 0012, 0048–0052, 0067, 0080, 0081, 0098):** local uploads or
  optional S3-compatible durable storage (`MEDIA_S3_*` via pure-Rust AWS SigV4
  for R2/Hetzner/B2/MinIO/AWS S3, URL-validated endpoints including IPv6
  loopback) with alt text, focal points, and non-destructive master crop boxes
  (single-flight crop generation and bounded crop cache via
  `MEDIA_CROP_CACHE_MAX_BYTES`), replacement of a record's file by one of the same
  type as a draft change, streaming original delivery from disk with
  strong SHA-256 `ETag` / `304 Not Modified` and `Range` (`206` / `416`),
  Office OOXML inspection rejecting macros, embedded OLE/ActiveX parts, and
  non-hyperlink external relationships, drag-and-drop gallery, inline
  upload/picker drawers in editors, and Murklet `0.10.0` derivatives (`thumb`,
  `card`, `large`, blurred `lqip`, and custom TOML presets including
  `grayscale`, `blur`, `dpr`, and `sharpen`).
- **Dates for events (ADR 0099):** range predicates on date, datetime and number
  fields, `not_before` between two dates, `month` and `year` precision, and a
  per-field time zone in the editor. No recurrence or booking.
- **Humanist admin workspace & design system (ADRs 0034, 0035):** self-hosted
  light/dark UI, resizable primary sidebar collapsing to a `68px` icon rail
  with floating hover tooltips, Sanity-style searchable/collapsible records
  pane, configurable editor tabs or collapsible sections (`admin.layout`),
  inline related-record drawers (ADR 0068), `⌘K` command palette, and the
  `/design-system` Atomic Design catalogue (69 specimens across Foundations,
  Atoms, Molecules, Organisms, Layouts, Templates, and Pages).
- **Production observability & OpenTelemetry (ADR 0096):** structured
  `tracing` logs (`LOG_FORMAT=text|json`, `RUST_LOG`), W3C `traceparent` +
  `X-Request-Id` HTTP correlation middleware with bounded route labels,
  opt-in Prometheus/OpenMetrics `/metrics` (`METRICS_ENABLED=1`, optional
  `METRICS_BEARER_TOKEN`, or isolated `METRICS_BIND`), opt-in OTLP/HTTP
  OpenTelemetry trace and metric export over pure-Rust TLS (`rustls` + `ring`,
  zero `openssl-sys`/`aws-lc-sys`), and graceful `SIGINT`/`SIGTERM` telemetry
  flushing.
- **Native SSG integrations (ADR 0097):** HTTP-only incremental `seder pull`
  for Zola (`+++` TOML) and Hugo (`---` YAML) using `/api/v1/manifest`,
  `304 Not Modified`, `content_hash` diffs, and `references` cascade
  invalidation, plus the zero-dependency strict TypeScript Astro 5+ Content
  Layer loader (`integrations/astro/`).

## Verification baseline (`v0.66.0`)

- **`task check`:** `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --locked` (659 passing tests across the workspace, 56 ignored
  live-database/network tests), `cargo doc`, and `task docs:build` (Zola handbook: 39 pages,
  0 orphans). Verified locally on macOS, including the Chromium Playwright suite. The
  PostgreSQL tests (51 `storage` + 3 `application` + 1 `api` `seder verify --json`),
  the container image smoke test, the `tsc --strict --exactOptionalPropertyTypes`
  verification of `seder codegen ts` output and the `@seder-cms/astro-loader` checks run in CI.
- **Lint & supply-chain policy (ADR 0092):** `[workspace.lints]` denies `unsafe_code`,
  `unwrap_used`, `expect_used`, `panic`, `todo`, `dbg_macro` and `clone_on_ref_ptr`; no
  `#[allow]` remains. Each crate root also denies `missing_docs` and `clippy::pedantic`
  on production code (ADR 0092). `crates/api/tests/architecture.rs` guards layering, storage parity,
  and transactional `*_audited` enforcement across all API mutation surfaces;
  `crates/api/tests/guarantees_matrix.rs` verifies every guarantee row in
  `docs-site/content/developer-guide/guarantees.md`; `crates/api/tests/fault_injection.rs`
  verifies fencing races, injected storage/search faults, recovery, and concurrent manifest
  consistency; and `crates/api/src/codegen.rs` validates generated schemas against the
  official Draft 2020-12 meta-schema via `jsonschema` (`[dev-dependencies]` only).
  `task audit` (`cargo deny --locked check`) passes cleanly and gates CI via pinned
  `EmbarkStudios/cargo-deny-action` alongside weekly Dependabot updates
  (`.github/dependabot.yml`).
- **Browser regression suite (`npm --prefix crates/api/frontend run test:browser`):**
  41 Playwright tests in Chromium covering editorial workflows, rich text,
  media & inline drawers, localisation, navigation & icon rail, root welcome
  page, accounts, MCP settings, Forms Inbox, Roles & permissions, and the
  `/design-system` catalogue across light and dark themes.
- **PostgreSQL integration tests:** 50 PostgreSQL tests (48 in `crates/storage`,
  1 query-pushdown parity test in `crates/application`, and 1 compiled `seder verify --json`
  test in `crates/api/tests/guarantees_matrix.rs`) run automatically against a live
  `postgres:16-alpine` service container in GitHub Actions (`.github/workflows/ci.yml`),
  while remaining `#[ignore]` for offline local runs alongside 3 live network/oEmbed tests
  in `crates/application`.

## Remaining work

All planned slices under **ADR 0081** (`seder-aze.62`–`seder-aze.65`) and every
audit epic (`Epic 3`, `Epic 4`, `Epic 5`, `Epic 7`, `Epic 8`) are implemented.
Check `bd ready` for any newly filed tasks or follow-up items.

Operational boundaries to keep in mind:

- **SQLite vs PostgreSQL:** SQLite is supported as a single-writer local WAL
  store; multi-instance deployments require PostgreSQL.
- **Multi-file migrations:** each migration file commits in one transaction
  (updating `slug_claims`, search rows, and revision history atomically under
  an exclusive fenced migrator lock); in a multi-file directory run, files
  applied before a failing file remain applied and the failed file is retried
  as a whole.
- **Webhook delivery:** at-least-once outbox delivery with per-record FIFO
  ordering and lease CAS; every retry carries the same `event_id` and
  `X-Seder-Delivery` header so receivers can deduplicate cleanly.
- **Locale-aware listing:** slug lookups use indexed `slug_claims` prefilters, and
  storage pages localised lists in the default locale, and `fields` lists in any
  locale when filters and sort touch no localised field. Other lists load and resolve
  the whole type before taking a page, so their cost grows with its size: `document`
  types in another locale, filters or sorts on localised fields in another locale,
  reference filters on localised types, and `shared` types given `?locale=`
  (`seder-o9o`).
