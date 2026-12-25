# Seder CMS roadmap

This document records product slices and their outcomes. Durable tasks,
dependencies, and priorities live in [Beads](guides/beads.md) (`bd ready`).
The current verified state is in [STATUS.md](../STATUS.md); the historical
Slice 0 baseline is preserved in the [capability assessment](product/assessment.md).

## Completed slices (`v0.1.0` – `v0.39.0`)

- **Slice 0 — Repository assessment:** baseline audit, Bolt 5.2 research,
  [product charter](product/charter.md), and initial architecture ADRs.
- **Slice 1 — First editorial workflow ([ADR 0029](adr/0029-slice-1-authentication-and-lifecycle.md)):**
  YAML content model, draft/preview/publish lifecycle, SQLite default +
  PostgreSQL adapter, GraphQL, and authenticated admin.
- **Slice 2 — Safe schema evolution & migrations ([ADR 0055](adr/0055-semantic-schema-change-checks.md), [ADR 0016](adr/0016-schema-evolution.md), [ADR 0063](adr/0063-development-schema-editor.md), [ADR 0064](adr/0064-modular-schema-files.md)):**
  semantic schema checks (`seder schema-plan`), modular YAML imports, opt-in
  development schema editor, and explicit data migrations (`seder migrate`).
- **Slice 3 — Headless content delivery & identities ([ADR 0057](adr/0057-headless-content-delivery.md), [ADR 0058](adr/0058-shared-typed-content-queries.md), [ADR 0066](adr/0066-persistent-admin-identities.md), [ADR 0069](adr/0069-rest-content-api.md), [ADR 0070](adr/0070-slug-uniqueness-and-lookup.md), [ADR 0071](adr/0071-public-html-transition.md)):**
  REST `/api/v1`, typed GraphQL queries, slug uniqueness and lookup, persisted
  users/sessions/personal API tokens, `seder reset-admin`, and public HTML
  deprecation (`ENABLE_PUBLIC_HTML=0`).
- **Slice 4 — Relations, components, and taxonomies ([ADRs 0038–0040](adr/0038-reusable-content-components.md), [ADRs 0060–0062](adr/0060-optional-vocabulary-hierarchy.md), [ADR 0068](adr/0068-inline-related-record-editing.md)):**
  ordered and filtered relations, deletion protection, reusable components,
  flat and hierarchical vocabularies, inverse reference lookups, and inline
  related-record drawers.
- **Slice 5 — Multi-language localisation ([ADR 0008](adr/0008-localisation.md), [ADR 0013](adr/0013-localisation-storage.md), [ADR 0037](adr/0037-localisation-policy-per-content-type.md)):**
  instance `locales` and fallback chains, per-type `shared` / `fields` /
  `document` policies, `record_translations` storage, locale-aware publication,
  editor completeness switcher, and `hreflang` alternates.
- **Slice 6 — Media library & rich content ([ADR 0012](adr/0012-media.md), [ADRs 0041, 0048–0053, 0056, 0067, 0073–0076](adr/README.md)):**
  local media uploads with focal points, embedded Murklet image derivatives,
  inline media drawers, structured ProseMirror rich text (images, merged-cell
  tables, video/social/map/Mastodon embeds), `table`, `video`, `location` with
  geocoding, bounded `json`, `constants`, and the `seo` preset.
- **Slice 7 — Editorial maturity ([ADR 0043](adr/0043-system-publication-metadata.md), [ADR 0047](adr/0047-scheduled-publication.md), [ADR 0072](adr/0072-editorial-maturity.md)):**
  publication timestamps, scheduled publication and expiry, revision history
  and restore, optimistic concurrency, and audit logging.
- **Slice 8 — Distribution & CLI:** single `seder` binary, `seder init`,
  starter schema, Docker Compose dev environment, and deployment guide.
- **Humanist Admin UX & Design System (`v0.28.0` – `v0.30.0`, `v0.34.1`, [ADR 0034](adr/0034-development-component-catalogue.md), [ADR 0035](adr/0035-shared-admin-ui-primitives.md)):**
  collapsible `68px` icon rail with floating tooltips, Sanity-style searchable
  records pane, editorial workbench dashboard, separated **My account** vs
  **Users & access**, drag-and-drop media gallery, `⌘K` command palette,
  configurable editor tabs/collapsible sections, and the 69-specimen
  `/design-system` Atomic Design catalogue.
- **Native MCP Agent Server (`v0.31.0`, [ADR 0077](adr/0077-mcp-agent-server.md)):**
  Streamable HTTP JSON-RPC 2.0 server at `POST /mcp` with schema introspection,
  live dry-run validation (`validate_document`), search, preview, and
  admin-configurable read-only vs draft-authoring policy.
- **Native Full-Text Search & Autocomplete (`v0.32.0`, [ADR 0019](adr/0019-search.md)):**
  `searchable: true` fields (including flattened `richtext`) backed by SQLite
  FTS5 and PostgreSQL `tsvector` + GIN across REST, GraphQL, MCP, and `⌘K`.
- **Configurable Forms & SMTP Mailer (`v0.33.0`, [ADR 0010](adr/0010-forms.md)):**
  YAML `forms:`, public REST submission API (rate limit, honeypot, RFC 9457),
  pure-Rust SMTP notifications (`lettre`) + webhooks, and Admin Forms Inbox
  with drawers and CSV export.
- **Custom Roles, Ownership Conditions & Field-Level Permissions (`v0.34.0`, [ADR 0078](adr/0078-custom-roles-and-field-permissions.md)):**
  Directus-style **Settings → Roles & permissions** matrix with `all` / `own` /
  `none` record scopes and `editable` / `readonly` / `hidden` field rules
  enforced across Admin, REST, GraphQL, and MCP.
- **Locale-aware Full-Text Search & Zola Handbook (`v0.35.0`, [ADR 0019](adr/0019-search.md)):**
  per-locale indexing of `record_translations` in SQLite FTS5 and PostgreSQL
  `tsvector` with `?locale=` filtering across REST, GraphQL, MCP, and Admin
  `⌘K`, plus the Zola user and developer handbook (`docs-site/`).
- **Signed Consumer Draft Previews (`v0.36.0`, [ADR 0079](adr/0079-signed-consumer-draft-preview.md)):**
  short-lived HMAC-SHA256 preview tokens (`POST /api/v1/content/{type}/{id}/preview-token`,
  `GET /api/v1/preview/{token}`), per-type `preview_url` or global
  `PREVIEW_URL_TEMPLATE` expansion, and Admin **Live preview ↗** redirects for
  decoupled frontends.
- **Non-Destructive Media Crop Box & Built-In LQIP Preset (`v0.37.0`, [ADR 0080](adr/0080-media-crop-box-and-lqip-presets.md)):**
  optional normalised master crop box (`crop_x`, `crop_y`, `crop_w`, `crop_h`)
  composing with focal-point gravity, interactive **Focal point** / **Crop box**
  controls in Admin Media, built-in blurred `lqip` placeholder preset, and full
  Murklet preset transform documentation (`grayscale`, `blur`, `dpr`, `sharpen`).
- **PostgreSQL CI Verification & Roles CLI Promotion (`v0.38.0`, `seder-aze.60`, `seder-aze.58`):**
  live PostgreSQL `16` service container job in `.github/workflows/ci.yml`
  running all 13 `storage` integration tests, plus `seder roles export` and
  `seder roles import` (YAML/JSON, `--dry-run`) for promoting custom role
  matrices between environments.
- **LLM-Friendly Canonical Delivery (`seder-aze.62`, [ADR 0081](adr/0081-frugal-cloud-git-s3-and-llm-native-cms.md)):**
  `/llms.txt` and `/llms-full.txt` published indexes, deterministic
  ProseMirror-to-Markdown + YAML frontmatter projection via
  `Accept: text/markdown` or `?format=markdown` with `X-Seder-Revision` and
  `X-Seder-Content-Hash` headers, and MCP Resources (`seder://llms.txt` and
  `seder://content/{type}/{slug_or_id}`).
- **Canonical Git Export/Import & Frugal Flat-File Boot (`seder-aze.63`, [ADR 0081](adr/0081-frugal-cloud-git-s3-and-llm-native-cms.md)):**
  deterministic `seder content export` / `import` (key-sorted YAML/JSON +
  optional `.md` views), frugal Git-only boot (`DATABASE_URL=:memory:` +
  `CONTENT_DIR`), and optional one-way post-publish Git mirror (`GIT_MIRROR_DIR`,
  `GIT_AUTO_COMMIT`, `GIT_AUTO_PUSH`).
- **S3-Compatible Media Storage & Frugal Cloud Guide (`seder-aze.64`, [ADR 0081](adr/0081-frugal-cloud-git-s3-and-llm-native-cms.md)):**
  optional pure-Rust AWS SigV4 S3 backend (`MEDIA_S3_*` for R2/Hetzner/B2/MinIO/S3)
  in `MediaStore` with transparent local hydration for Murklet, plus Litestream
  SQLite-to-R2 and flat-file cloud deployment patterns in the handbook.
- **Optional BYOK AI Editorial Assistant (`seder-aze.65`, [ADR 0081](adr/0081-frugal-cloud-git-s3-and-llm-native-cms.md)):**
  opt-in **Settings → AI assistant** (`/admin/settings/ai` or `AI_*` env vars)
  supporting OpenAI-compatible/Ollama, Anthropic, and Google Gemini, plus a
  schema-aware **Draft with AI** modal in the record editor that populates
  unsaved fields under full human review and `TypePolicy` field enforcement.
- **Production Readiness & Headless DX (`v0.40.0`, [ADR 0018](adr/0018-webhooks.md), [ADR 0082](adr/0082-openapi-typescript-codegen-and-rest-expand.md)):**
  YAML content lifecycle `webhooks:` with HMAC-SHA256 signing and retries,
  opt-in `CORS_ALLOWED_ORIGINS` for headless surfaces, `/admin/login`
  brute-force rate limiting, live `GET /api/v1/openapi.json`, database-free
  `seder codegen ts|openapi`, and bounded `?expand=` relation/media hydration
  in REST.
- **Editorial Ergonomics & Operational Readiness (`v0.41.0`):**
  Admin bulk actions (publish/unpublish/delete) and one-click record
  **Duplicate**, collapsible field-by-field visual revision diff, Media &
  component **Used in** reference panel, `GET /ready` database probe, and
  WAL-safe online SQLite backups via `seder backup` (`VACUUM INTO`).
- **Soft Delete (Trash) & Retention (`v0.42.0`, `seder-aze.73`, [ADR 0083](adr/0083-soft-delete-trash-and-retention.md)):**
  deletes move records to a restorable Trash that hides them from every
  public and admin read path, with Admin restore as draft, permanent purge
  guarded by a confirmation, and optional `TRASH_RETENTION_DAYS` purging.
- **OpenID Connect single sign-on (`v0.43.1`, `seder-aze.75`, ADR 0084):** opt-in OIDC
  login with verified-email account matching. Password reset by SMTP and TOTP 2FA
  follow under their own ADR.
- **Password reset and TOTP two-factor sign-in (`v0.44.0`, `seder-aze.78`, ADR 0087):**
  e-mail reset links that work once and expire after 30 minutes, and optional authenticator
  codes with single-use recovery codes. Secrets are sealed with `TOTP_ENCRYPTION_KEY`.
  Two-factor applies to password sign-in only; SSO and API tokens are not covered.
- **Downloadable documents and media folders (`v0.44.0`, ADR 0086):** DOCX, XLSX, PPTX,
  CSV and TXT as attachments, `accept` lists on file and image fields, optional ClamAV
  scanning (`MEDIA_SCAN`) and a separate origin for documents (`MEDIA_PUBLIC_URL`).
- **Editorial approval and scheduled revisions (`v0.44.0`, ADR 0085):** per-type approval
  workflow, with scheduled publication through REST and GraphQL.
- **Publish contract, partial updates and field visibility (`v0.45.0`, ADR 0088):** revision-pinned
  publishing, saved-revision reporting when a publish fails, partial updates that keep omitted fields,
  `hidden_from_public` enforced on every anonymous surface, GraphQL review and unpublish mutations,
  durable form e-mails and webhook claims, and a bounded set of integrity fixes from two audit rounds.
- **Slug claims in the database (`v0.46.0`, ADR 0089):** record and translation slugs are
  claimed in the same transaction as each write, with startup backfill. GraphQL publish is
  explicit by default, as ADR 0088 planned.
- **Integrity and visibility fixes (`v0.47.0`):** scheduled publish rechecks approval and slugs,
  SQLite enforces foreign keys, audit IDs are unique across processes, and hidden fields stay out
  of translations, derived values, webhook payloads, exports and MCP schema views.
- **Transactional and complete (`v0.48.0`):** migrations commit per migration in one transaction,
  webhook and form deliveries are stored with the change, PostgreSQL uses a connection pool, and
  pickers, exports and translation slug checks read every record. Operator switches and overwrites
  are checked, API tokens end with a password reset, and list responses report `has_next` (ADR 0090).

## Next horizons

Open work is tracked in [Beads](guides/beads.md) as individual issues. Known operational
boundaries: SSO sign-ins and personal API tokens bypass TOTP two-factor checks;
multi-file migrations commit one transaction per file; some localised lists, notably
`document` types outside the default locale, load the whole type before taking a page
(`seder-o9o`; slug lookups use indexed `slug_claims` prefilters).

All four pillars of [ADR 0081](adr/0081-frugal-cloud-git-s3-and-llm-native-cms.md)
are implemented.

### Horizon — Content Engineering & verifiable guarantees ([ADR 0093](adr/0093-content-engineering-guarantees-contract.md))

- **Implemented (Wave 1 — closed-loop `Plan → Validate → Apply → Verify → Rollback`):**
  read-only `seder verify [--json]` across schema, `slug_claims`, relations,
  media rules, and FTS parity (`seder-msq.1`); canonical migration checksums
  and history/ordering checks (`seder-9nx.13`); exclusive SQLite/PostgreSQL
  migrator lock (`seder-9nx.18`); single revision bump per record across
  translations with atomic `slug_claims` and live search refresh (`seder-9nx.20`);
  and pre-apply SQLite snapshots (`seder migrate --backup <path>`) with
  lossless/destructive dry-run classification (`seder-msq.2`).
- **Implemented (Wave 2 — atomic environment promotion `dev → staging → prod`):**
  schema-validated, duplicate-checked, system-role-protected, transactional
  `seder roles import [--dry-run] [--prune]` and snapshot-atomic `seder roles export`
  (`seder-9nx.26`–`.30`); file-context errors, unknown-entry/symlink refusal,
  collision-free/stale-cleaned `seder content export`, and single-transaction
  `seder content import` on SQLite and PostgreSQL (`seder-9nx.4`, `.9`, `.10`);
  plus the handbook promotion guide (`docs-site/content/developer-guide/promotion.md`)
  and end-to-end promotion + `verify_store` test (`seder-msq.4`).
- **Implemented (Wave 3 — operational resilience, transactional audit, supply-chain gate & proof suite):**
  validated PostgreSQL pool size and session timeouts (`SEDER_POSTGRES_POOL_SIZE`,
  `SEDER_POSTGRES_*_TIMEOUT_MS`, `seder-l58.12`) with automatic dead-connection
  recovery (`seder-l58.13`); literal `UNIQUE`/`PRIMARY KEY` enforcement on
  `slug_claims` + `slug_claim_owners` removing table-wide PostgreSQL locks
  (`seder-l58.3`); transactional audit events written inside content mutation
  transactions on SQLite and PostgreSQL (`seder-l58.17`); resolved `cargo-deny`
  advisories (`tokio`, `serde_json`, `rusqlite 0.41`), gated CI on `cargo-deny`,
  and added Dependabot (`seder-ykn.13`, `seder-k9s.18`); and added the 1:1
  guarantees verification matrix (`crates/api/tests/guarantees_matrix.rs`,
  `seder-msq.3`).
- **Implemented (API contract & standards — Wave 1, [ADR 0094](adr/0094-api-contract-idempotency-and-standards-alignment.md), `seder-gri`):**
  strong body-hash `ETag` / `304` on REST lists and drafts (`seder-gri.3`);
  `Idempotency-Key` persistence on SQLite and PostgreSQL plus idempotent publish
  without duplicate webhooks/audits (`seder-gri.11`); full OpenAPI 3.1.0 parity
  against `rest::router()` guarded by automated contract tests (`seder-gri.12`);
  honest `/llms.txt` and `/llms-full.txt` error propagation (`seder-gri.13`);
  consistent `locale` / `resolvedLocale` / explicit-`null` fields-mode
  localisation, write/read envelope parity, and strict query parameters
  (`seder-gri.14`–`.17`); and GraphQL `extensions.code` error codes,
  `listDocumentsPage` / `searchDocumentsPage` (`hasNext`), and batched
  `assets`/`publication` preloading (`seder-gri.7`, `.19`, `.20`).
- **Implemented (API standards & SSG primitives — Wave 2, [ADR 0095](adr/0095-json-schema-graphql-sdl-and-incremental-manifest.md), `seder-zn7`):**
  standalone **JSON Schema Draft 2020-12** generation (`seder codegen json-schema`
  and live `GET /api/v1/schema.json`), `contenttypes.yaml` editor schema
  (`seder codegen config-schema`), deterministic offline **GraphQL SDL** export
  (`seder codegen graphql`), and incremental build manifest endpoint
  (`GET /api/v1/manifest` with `schema_version`, public `content_hash`,
  outbound `references`, and `304` ETags for Hugo, Zola, and Astro).
- **Implemented (Guarantee Drift Remediation — Wave 1, `seder-drn`):**
  strictly read-only DB opening (`create_readonly_repository`) for `verify`,
  `schema-plan`, exports, and dry-run commands (`seder-drn.1`); atomic
  claim-and-transactional-commit REST `Idempotency-Key` with crash-recovery
  sentinel (`seder-drn.2`); block/component codegen and `config-schema` parity
  with differential tests (`seder-drn.3`); transactional `*_audited` GraphQL
  mutations (`seder-drn.4`); single-snapshot transactional `/api/v1/manifest`
  (`seder-drn.5`); verbatim draft `ETag` (`"<rev>-<hex>"`) ↔ `If-Match`
  alignment (`seder-drn.6`); and transactional FTS inside `apply_migration`
  plus fast `validate_record` without per-record registry re-validation
  (`seder-drn.7`).
- **Implemented (Structural Hygiene — Wave 2, `seder-4os.12`, `seder-4os.13`):**
  split the monolithic `Repository` trait into six domain traits
  (`ContentRepository`, `IdentityRepository`, `RoleRepository`,
  `SearchRepository`, `WebhookAndFormRepository`, `MigrationAndMetaRepository`)
  and split `sqlite` / `postgres` into matching domain modules guarded by
  `crates/api/tests/architecture.rs`; replaced `Box<dyn Error + Send + Sync>`
  on repository methods with typed `StorageError` (`StorageResult<T>`) and
  exhaustive matching in `application` and `api`; replaced 7–8 argument write
  methods with typed command structs (`CreateRecordCommand`,
  `UpdateRecordCommand`, `PublishRecordCommand`); and replaced error-masking
  `unwrap_or_default()` sites in persisted `AccessScope` parsing, REST JSON
  serialisation, and Admin dashboard queries with explicit error propagation.
- **Implemented (Fencing, Fault-Injection & Contract Hardening — Wave 3, `seder-hf5`):**
  fencing tokens (`claim_token`) on `idempotency_keys` (`StorageError::IdempotencyFenced`
  with full SQL rollback when a stale worker races past the 60s TTL) plus
  crash-safe `create` + `publish: true` recovery and honest error caching
  (`seder-hf5.1`); background migration lock renewal heartbeat
  (`renew_migration_lock`), transactional lock-owner fencing inside
  `apply_migration` (`StorageError::MigrationLockLost`), and cumulative
  multi-file `--dry-run` simulation (`seder-hf5.2`); independent Draft 2020-12
  `jsonschema` validation (dev-dependency only) across generated JSON Schema,
  OpenAPI 3.1 components, and `config-schema` plus explicit revision-based
  `If-Match` vs representation-hash `If-None-Match` documentation (`seder-hf5.3`);
  dedicated fault-injection, concurrency, and recovery test suite
  (`crates/api/tests/fault_injection.rs`, `seder-hf5.4`); and internal storage
  `StorageResult` helper cleanup, narrowed `&dyn IdentityRepository` /
  `&dyn RoleRepository` API modules, transactional audit on Admin create/drawer
  writes, and static architecture guardrails banning unaudited API mutations
  (`seder-hf5.5`).
- **Implemented (Phase 0 Regressions & Promotion Integrity — Wave 4, `seder-dm3`):**
  eliminated the scheduled-publish draft leak to webhook outbox and published
  search (`seder-dm3.1`); fixed cross-form webhook deletion in
  `delete_form_submission` (SQLite + PG) and eliminated the PostgreSQL
  `create_password_reset` vs `consume_password_reset` lock-order deadlock
  (`seder-dm3.2`); enabled customised `editor`/`viewer` permission round-trips
  and faithful `--dry-run --prune` in-use role checks (`seder-dm3.3`); cleared
  stale schedules/reviews and enforced transactional taxonomy cycle checks in
  `apply_content_bundle` (`seder-dm3.4`); and hardened `content_sync` dry-run
  parity (intra-bundle slug clashes, duplicate singletons, filtered forward
  relations, translation `--prune` checks, hierarchy cycles), propagated
  `reindex_search` errors, preserved unrelated operator files during stale
  cleanup, and enforced `0600` file permissions on full exports (`seder-dm3.5`).
- **Implemented (Migrate, Verify, CLI & Search Pushdown Hardening — Wave 5, `seder-0ky`):**
  made `seder migrate` honour `ACCEPT_SCHEMA_CHANGE=1`, validate each pending
  file sequentially in `--dry-run` identically to apply (including slug-claim
  collisions), refuse empty `operations: []` and `rename_field.from` typos, and
  take SQLite `--backup` after acquiring the lock when pending migrations exist
  (`seder-0ky.1`); moved `seder verify` onto a single consistent read-only
  snapshot (`verify_store_snapshot` with `slug_claim_owners` parity, SQLite
  `PRAGMA quick_check`/`foreign_key_check`, PostgreSQL `REPEATABLE READ READ ONLY`),
  added exit code `2` + JSON error reporting on operational errors, and made
  `seder reindex-search` purge orphaned search rows (`seder-0ky.2`); rejected
  unknown CLI flags on `schema-plan`, `reindex-search`, `reset-totp`, and
  `reset-admin` (`seder-0ky.3`); fixed search tie-breaking, post-filter
  `has_next` + `MAX_SEARCH_FETCH`, `null`-as-missing parity, numeric `1 == 1.0`
  in-memory matching, and safe PostgreSQL `jsonb_typeof` numeric sorting
  (`seder-0ky.4`); and exercised `fail_apply_migration` (`fi06`), upgraded
  `guarantees_matrix.rs` (`g02`, `g04`, `g07`, `g14`), and tightened scope
  boundaries in `guarantees.md` (`seder-0ky.5`).
- **Implemented (Runtime Resilience, PostgreSQL TLS, Security & Docs — Wave 6, `seder-rmc`):**
  added pure-Rust PostgreSQL TLS (`sslmode=disable|prefer|require` via `rustls`
  + `tokio-rustls` + `webpki-roots`, optional `SEDER_POSTGRES_CA_CERT`), TCP
  keepalives, idle-connection health pings, and unbounded default
  `statement_timeout` for offline maintenance CLI commands (`seder-rmc.1`);
  calibrated GraphQL complexity (`MAX_QUERY_COMPLEXITY = 4000`, explicit weights
  on `status`/`firstPublishedAt`/`lastPublishedAt`), added `GRAPHQL_TIMEOUT_SECS`
  (default `15`), bounded `POST`/write concurrency via `MAX_CONCURRENT_WRITES`
  (default `128`), and added `purge_expired_idempotency_keys` with hourly
  retention cleanup (`IDEMPOTENCY_RETENTION_SECS`, `seder-rmc.2`); closed Office
  `macro&#69;nabled` XML entity and ZIP-comment EOCD spoofing vectors, added
  ZIP64 EOCD support, and added `MAX_YAML_EXPANDED_BYTES` (`32 MiB`) to YAML
  alias expansion checks (`seder-rmc.3`); and aligned `docs-site` quick-start,
  install, CLI, and configuration pages (`seder-rmc.4`).
- **Implemented (PostgreSQL Verify CI, Transactional Audit Closure & Hardening — Wave 7, `seder-aai`):**
  added live PostgreSQL integration testing for the compiled `seder verify --json`
  binary (`g02c_postgres_verify_passes_clean_and_detects_drift_read_only`) and
  `application` query-pushdown parity in `.github/workflows/ci.yml` (`seder-aai.1`);
  extended transactional `audit_events` to background scheduled publications/expiries
  (`scheduled.publish`, `scheduled.unpublish`) and atomic `content.import` bundles
  on SQLite and PostgreSQL (`seder-aai.2`); and masked internal storage errors in
  GraphQL and `/llms*.txt`, prioritised live `published` claims during startup
  legacy `slug_claims` deduplication, and purged legacy webhook secrets from
  existing `schema_metadata` checkpoints on unchanged startup (`seder-aai.3`).
- **Implemented (Scheduler, Webhooks, Forms & Reindex Hardening — Epic 3, `seder-59k`):**
  isolated transient per-item scheduler errors and added `scheduled.rejected`
  auditing (`seder-59k.10`, `.11`); guarded `reindex_search` against overwriting
  fresher concurrent writes (`seder-59k.6`); added `event_id` and `revision` to
  webhook payloads, per-record `(webhook, subject)` FIFO delivery ordering,
  pre-send `attempts` persistence and lease CAS (`complete_webhook_delivery`),
  media upload webhook emission, duplicate translation publish guards, startup
  unresolved-secret errors, HMAC-SHA256 form `webhook_secret` signing, and
  deterministic SMTP `Message-ID`s (`seder-59k.15`–`.24`).
- **Implemented (Scale, Queries, Search Parity & Clean Service Boundaries — Epic 7, `seder-4os`, `seder-5lw`):**
  indexed O(log N) slug lookup via `slug_claims` (`idx_slug_claims_lookup` +
  `find_record_ids_by_slug_claim`) with exact value verification (`seder-4os.4`);
  storage-level dashboard aggregates (`collection_dashboard_stats`,
  `recent_dashboard_records`) replacing per-collection 200-row scans (`seder-4os.3`);
  removed silent `2000`/`1000`/`200` caps in Admin record lists, navigation pane,
  and Forms Inbox pagination (`seder-4os.2`); batched storage and application reads
  (`read_batch`, `read_published_batch`, `list_translations_batch`,
  `public_record_views_localized_batch`, `expand_rest_records_batch`) giving
  constant query counts for 100-record pages with `?expand=` and localisation
  (`seder-4os.5`); shared Unicode NFD + Latin-stroke (`ł`/`đ`/`ø`/`ß`) search
  folding across SQLite FTS5 and PostgreSQL `tsvector` with documented rank
  tiebreaker contract (`seder-4os.6`, `.7`) and transactional SQLite FTS upserts
  (`seder-4os.8`); removed public `ContentService::repository()` enforced by
  `crates/api/tests/architecture.rs` (`seder-4os.10`, `.11`); and embedded the
  default public HTML template fallback for standalone binaries (`seder-5lw`).
- **Implemented (Storage & Multi-Instance Closure, Perf & Admin Table Fix — Epic 5 `seder-l58`, Epic 4 tail `seder-9nx.22`/`.25`, `seder-a7k`, `seder-1l3`):**
  switched `create_draft` slug disambiguation and uniqueness checks to indexed
  `slug_claims` lookups eliminating O(N²) slowdowns (`seder-a7k`); fixed Admin
  collection table flex truncation preventing Status badge overlap (`seder-1l3`);
  purged legacy operator secrets from stored checkpoints even on refused startup
  (`seder-9nx.22`) and added parent-directory `fsync` + byte-check TOCTOU guard
  to schema editor saves (`seder-9nx.25`); guarded `list_trashed` against
  malformed `deleted_at` values (`seder-l58.10`); upgraded PostgreSQL revision
  columns to `BIGINT` with deterministic `COLLATE "C"` ordering (`seder-l58.11`);
  narrowed PostgreSQL singleton/hierarchy locks to per-type advisory xact locks
  (`seder-l58.14`); bound `confirm_totp` to the verified pending secret
  (`seder-l58.20`); added configurable retention sweeps for expired sessions,
  revoked API tokens, and audit events (`seder-l58.18`); and documented the
  explicit SQLite single-writer WAL model (`seder-l58.15`).
- **Implemented (Surfaces & Hygiene — Epic 8, `seder-k9s`, `v0.54.0`):**
  single-flight crop generation and bounded crop-cache eviction
  (`MEDIA_CROP_CACHE_MAX_BYTES`), streaming media original delivery with
  strong SHA-256 `ETag`/`304` and `Range` (`206`/`416`), Office OLE/ActiveX
  and external `.rels` rejection, `url::Url` S3 endpoint validation, redacted
  `Debug` for webhook/form/TOTP secrets, strict duplicate-key JSON parsing,
  pure-Rust `serde-saphyr` migration, non-root Docker image + CI smoke test,
  verified release gate with CycloneDX 1.5 SBOM and build provenance
  attestations, `LICENSE` + `THIRD-PARTY-NOTICES.md`, and handbook hygiene.
- **Implemented (Production Observability & OpenTelemetry — [ADR 0096](adr/0096-production-observability-and-opentelemetry.md), `seder-avl`):**
  structured `tracing` logs (`LOG_FORMAT=text|json`, `RUST_LOG`), W3C
  `traceparent` + `X-Request-Id` HTTP middleware with low-cardinality route
  normalisation, opt-in Prometheus/OpenMetrics `/metrics` (`METRICS_ENABLED`,
  `METRICS_BEARER_TOKEN`, `METRICS_BIND`), worker instrumentation (webhooks,
  scheduler, search, idempotency replays), opt-in OTLP/HTTP OpenTelemetry
  trace and metric export over `rustls` + `ring`, and graceful shutdown flushing.
- **Implemented (API Standards Hardening — `seder-77m`, `v0.56.0`):**
  RFC 8288 `Link` headers (`rel="first"`, `rel="prev"`, `rel="next"`, and
  `rel="describedby"` on `/api/v1/manifest`), OpenAPI 3.1.0 `jsonSchemaDialect`,
  structural OpenAPI + live REST `jsonschema` validation, GraphQL SDL parser
  verification, and CI `tsc --strict` verification of `seder codegen ts`.
- **Implemented (Native SSG Integrations — [ADR 0097](adr/0097-native-ssg-integrations-and-incremental-pull.md), `seder-dof`):**
  HTTP-only incremental `seder pull --target zola|hugo` (`304` ETag,
  `content_hash` diffs, `references` invalidation, atomic writes, tracked-only
  cleanup) and zero-dependency strict TypeScript Astro 5+ Content Layer loader
  (`integrations/astro/`) with CI type-checking and tests.

Future tasks and priorities are tracked in [Beads](guides/beads.md) (`bd ready`).

## Governance

Decisions that alter a system boundary, dependency, data model, API contract,
or operational requirement must be recorded in an accepted ADR before
implementation (see [ADR process](adr/README.md)).
