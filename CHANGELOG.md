# Changelog

All notable changes to Seder are documented here. This project follows
Semantic Versioning while it is pre-1.0; minor releases may include changes
to the product contract.

## [Unreleased]

## [0.66.0] - 2026-12-29

### Added
- **API tokens with an expiry date and narrower rights (`seder-955`, ADR 0106):** a new personal API
  token can be limited to a role and can expire after 30 or 90 days, after a year, or on a chosen
  date. The form suggests *Viewer* and 90 days. A token never exceeds its owner. The owner sees a
  notice on the start page two weeks before a token expires. Administrators see and revoke the
  tokens of every account under *Users & access*. Creating and revoking a token is recorded in the
  audit log. Existing tokens keep all rights and do not expire. After a downgrade, an earlier
  release refuses tokens with a limit or an expiry.

### Changed
- A custom role cannot be deleted while an active API token is limited to it.
- `REVOKED_TOKEN_RETENTION_DAYS` also removes tokens that expired that long ago.

### Fixed
- **Custom roles in GraphQL and MCP:** `publicationSchedule` refused every custom role, and the MCP tool
  list left out the write tools for them, although their rules allowed the action.

## [0.65.0] - 2026-12-29

### Added
- **Former slugs (`seder-8x6`, ADR 0105):** a published slug that changes keeps leading to its
  record. `GET /api/v1/content/{type}/by-slug/{old}` answers `307` with the present address instead of
  `404`, and GraphQL `getDocumentBySlug` returns the record. `GET /api/v1/redirects` lists all pairs
  for sites that are built in advance. The editor shows the former slugs of a record, and a person
  who may publish can remove one. The history starts with the upgrade and needs no setting.

## [0.64.0] - 2026-12-28

### Added
- **Navigation menus (`seder-wln`, ADR 0104):** the new field type `menu` holds a tree of links to
  records, addresses and headings, edited in the admin with buttons or the keyboard. All languages share
  one tree: labels may be translated, and an item may be limited to some languages or hidden in
  some. `?expand=` returns the finished menu of one language without unpublished records. A
  record used in a menu cannot be deleted. An earlier release refuses a schema with a `menu`
  field.
- **OAuth 2 for external sources (`seder-0xl`, ADR 0102):** `auth: { type: oauth2, … }` gets an
  access token with the client credentials grant, or with the password grant when a user name is
  set, and renews it during a run. `scope` is optional. The token never reaches the logs, the
  database or the browser.

### Fixed
- **GraphQL `getLocalizedDocument` (`seder-ara.7`):** it returned the text in the default language
  although a published translation existed, when the translation was saved in the admin or over REST.
  It found only separate records linked by `baseId`. In `document` mode it now also returns a
  translation published without the default language.

## [0.63.0] - 2026-12-28

### Changed
- **Smaller release binaries (`seder-78g`):** the release archives are built with full link-time
  optimisation. The binaries are 19 to 25 per cent smaller, for example 30 MB instead of 39 MB on
  macOS, and as fast as before.
- **Shorter releases (`seder-78g`):** the container image now holds the binary from the Linux
  archive, so it is not compiled a second time.

### Removed
- **Archive for Macs with an Intel processor (`seder-78g`):** releases no longer include
  `x86_64-apple-darwin`. Use the container image there, or build from source. Archives of earlier
  releases stay available.

### Fixed
- **Linux archive on Debian 12 (`seder-095`):** the binary needed glibc 2.39 and did not start on
  Debian 12. It is now built there and needs glibc 2.36 or later.

## [0.62.0] - 2026-12-28

### Added
- **Record cards in rich text (`seder-54i`, ADR 0103):** a `richtext` field with
  `records: [starships, authors]` lets editors place any record of those types between two
  paragraphs, including items copied from an external source. The card stores a reference, counts
  as usage and protects the record from deletion. `?expand=body` returns the published records.
  HTML, Markdown and `seder pull` show their names. Existing fields refuse cards until `records`
  is set.
- **Thumbnails in record pickers:** relation fields show a thumbnail for records whose type has an
  `image` field.

### Fixed
- **Rich text panels:** in a narrow column the image and embed panels no longer run out of the
  editor.
- **Images in Markdown (`seder-5dl`):** `format=markdown`, `llms-full.txt`, MCP resources,
  `seder pull` and the Markdown export left out every image in rich text. Published images now
  appear with their address, alternative text and caption. `seder pull` writes absolute addresses.
  Records that have not changed are not fetched again, so delete its state file once to add the
  images to existing pages.

## [0.61.0] - 2026-12-28

### Added
- **External sources (`seder-k14`, ADR 0102):** a `sources` section copies the items of a PIM, a
  shop or any JSON API into a collection, on a schedule. Fields are mapped explicitly and
  credentials come from the environment. Items that leave the source are unpublished and announced
  on the dashboard, in relation fields, by email and in the audit log. More than a fifth at once
  waits for an administrator. New commands `seder source preview` and `seder source sync`, a page in
  Settings, and a Star Wars example in `examples/external-source/`.

### Fixed
- **SQLite slug lookups:** finding a record by its slug read every slug of the type. It now uses the
  index, so saving a record and reading one by slug no longer slow down as a collection grows.
- **Admin:** a collection's list no longer offers "New" to roles that may not create records.

## [0.60.1] - 2026-12-27

### Changed
- **Start-up no longer waits for the search index (`seder-ara.6`, ADR 0101):** the server
  listens first and rebuilds the index in the background.

### Fixed
- **SQLite search indexing (`seder-ara.6`):** saving, publishing and rebuilding no longer scan
  the whole index for each row. The index is recreated once on upgrade, so search results are
  incomplete until that rebuild ends.
- **GraphQL `getLocalizedDocument` (`seder-ara.1`):** a linked translation is now found however
  many records the type has. It was looked for among the first 50 published records, and the
  base record was returned past that.

## [0.60.0] - 2026-12-27

### Added
- **Totals in content lists (`seder-ary`, ADR 0100):** `?total=true` adds `meta.total` in REST,
  and `listDocumentsPage` has a `total` field in GraphQL. It is counted only when asked for.

## [0.59.0] - 2026-12-27

### Added
- **Range predicates (`seder-67i.1`, ADR 0099):** `gt`, `gte`, `lt` and `lte` in REST, and
  `GREATER_THAN`, `GREATER_OR_EQUAL`, `LESS_THAN` and `LESS_OR_EQUAL` in GraphQL, for `date`,
  `datetime`, `integer` and `number` fields.
- **`not_before` (`seder-67i.2`, ADR 0099):** a `date` or `datetime` field can name an earlier
  field that it must not precede, such as an end and its start.
- **Date precision (`seder-67i.3`, ADR 0099):** `precision: month` or `year` on a `date` field
  records `YYYY-MM` or `YYYY`.
- **Time zones (`seder-67i.4`, ADR 0099):** `timezone` on a `datetime` field lets editors read
  and write local time, including summer time; values stay UTC.
- **Container image and Linux ARM64 (`seder-72l`):** releases publish a multi-architecture
  image to `ghcr.io/guttenbergovitz/seder` and an `aarch64-unknown-linux-gnu` archive.

### Fixed
- The deployment guide gave the wrong default media directory for the container image; it is
  `/data/data/media`.

## [0.58.0] - 2026-12-26

### Added
- **Replace a media file (`seder-jkz`, ADR 0098):** editors can replace the file of a media
  record with one of the same type. The record, references and public address are kept, the
  change reaches the public only on publication, and discarding or restoring a revision brings
  the earlier file back.

### Changed
- An original stored on local disk is served only while its content matches the recorded
  checksum. A file edited outside Seder is no longer served.

## [0.57.4] - 2026-12-25

### Fixed
- **Localised public lists (`seder-o9o`):** storage now pages lists in the default locale, and
  `fields` lists in any locale when filters and sort touch no localised field, so only the
  returned records are resolved. With 50,000 records on SQLite a ten-record page fell from
  about 500 ms to under 1 ms. Results are unchanged.

## [0.57.3] - 2026-12-25

### Changed
- **Dependencies (`seder-hic`):** updated `aes-gcm` 0.11, `sha1` 0.11, `sha2` 0.11, `hmac` 0.13,
  `base64` 0.23, `indexmap` 2.15, `data-encoding` 2.11.1, `async-trait` 0.1.92, Tiptap 3.35.3,
  Playwright 1.66.1 and the `checkout`, `setup-node` and `download-artifact` GitHub Actions.
  Stored data is unaffected: tests pin the sealed TOTP secret, token digest and schema digest
  formats written by earlier releases.

## [0.57.2] - 2026-12-25

### Changed

- Enforced `missing_docs` and `clippy::pedantic` on production code in the `storage`, `application` and `api` crates (ADR 0092, `seder-ykn.7` to `seder-ykn.12`). No intended behaviour change.

### Fixed

- Reading a whole content type no longer grows quadratically with its size (`seder-auk`). Such reads (localised and other in-memory public lists, `llms.txt`, admin record lists, reference and option lookups, search reindex, slug backfill, content migrations and the schema check at startup) now page by the last id seen instead of an offset, and `records` is indexed on `(type, id)`. `llms.txt` also reads each type once instead of once per hundred records. A row removed while a type is being read no longer makes the read skip another one.
- On first start the `idx_records_type` index is replaced by `idx_records_type_id` in both backends. On a large PostgreSQL table, building it blocks writes to `records` until it finishes.

## [0.57.1] - 2026-12-24

Never tagged or published; these changes ship in 0.57.2.

### Changed

- Enforced `#![deny(missing_docs, clippy::pedantic)]` in the `schema` crate (ADR 0092, `seder-ykn.5`, `seder-ykn.6`), documenting every public item and resolving all pedantic warnings across `crates/schema`.
- Documented public items across the `storage` crate and replaced glob imports in the PostgreSQL backend with explicit ones. No behaviour change.

## [0.57.0] - 2026-12-24

### Added

- Native SSG integrations with incremental builds (ADR 0097, `seder-dof`):
  - `seder pull --url <url> --target zola|hugo --out <dir>` HTTP-only incremental sync subcommand consuming `GET /api/v1/manifest` with `If-None-Match` (`304 Not Modified`), `content_hash` diffs, cross-type `references` cascade invalidation, atomic Zola (`+++` TOML + non-destructive `_index.md`) and Hugo (`---` YAML) Markdown rendering, tracked-only stale deletion, `--dry-run`, and `--json`.
  - Zero-dependency, strict TypeScript (zero `any`) Astro 5+ Content Layer loader under `integrations/astro/` (`@seder-cms/astro-loader`), verified in CI with `tsc --strict --exactOptionalPropertyTypes --noUncheckedIndexedAccess` and `node --test`.
  - Developer handbook guide (`docs-site/content/developer-guide/ssg-integrations.md`) and CLI reference for `seder pull`.

## [0.56.0] - 2026-12-23

### Added

- RFC 8288 (`Link` HTTP header) compliance across REST pagination (`rel="first"`, `rel="prev"`, `rel="next"` preserving non-pagination query parameters on `GET /api/v1/content/{type}`, `GET /api/v1/search`, and `GET /api/v1/audit`) and schema discovery (`rel="describedby"` pointing to `/api/v1/schema.json` on `GET /api/v1/manifest`, `seder-77m`).
- Full OpenAPI 3.1.0 `jsonSchemaDialect` (`https://json-schema.org/draft/2020-12/schema`), typed `SederSearchResponse` and `SederAuditListResponse` schemas, RFC 8288 `Link` header declarations, structural OpenAPI 3.1 + dangling-`$ref` + Draft 2020-12 meta-schema validation, GraphQL SDL parser verification, live REST response validation against generated OpenAPI schemas via `jsonschema`, and CI strict TypeScript compilation (`tsc --strict --noEmit --exactOptionalPropertyTypes --noUncheckedIndexedAccess`) of `seder codegen ts` output (`seder-77m`).

## [0.55.0] - 2026-12-23

### Added

- Production observability and OpenTelemetry support (ADR 0096, `seder-avl`):
  - Structured `tracing` logging (`LOG_FORMAT=text|json`, `RUST_LOG`) replacing unstructured server and background-worker `eprintln!` calls without logging secrets.
  - HTTP observability middleware propagating W3C `traceparent`/`tracestate` and `X-Request-Id` with bounded low-cardinality route labels.
  - Opt-in Prometheus / OpenMetrics endpoint (`GET /metrics`, disabled by default; enabled via `METRICS_ENABLED=1` with optional constant-time `METRICS_BEARER_TOKEN`, or isolated on a dedicated listener via `METRICS_BIND`) exposing HTTP, uptime, idempotency replay, webhook delivery, scheduled publication, and search query metrics.
  - Opt-in OpenTelemetry OTLP/HTTP protobuf export for traces and metrics (`OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_SERVICE_NAME`, `OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_TRACES_SAMPLER_ARG`) over pure-Rust TLS (`rustls` + `ring`, zero `openssl-sys` or `aws-lc-sys`), with graceful `SIGINT`/`SIGTERM` shutdown flushing.
  - Developer handbook page (`docs-site/content/developer-guide/observability.md`) and configuration reference.

## [0.54.0] - 2026-12-23

### Added

- Single-flight crop source generation (`MediaStore::ensure_cropped_source`) and periodic crop-cache size enforcement (`MEDIA_CROP_CACHE_MAX_BYTES`, default 256 MiB, `seder-k9s.3`).
- Streaming media original delivery from disk (64 KiB chunks) with strong SHA-256 `ETag`, `If-None-Match` (`304 Not Modified` without opening the file), `Accept-Ranges: bytes`, and single-range `Range` (`206 Partial Content` / `416 Range Not Satisfiable`, `seder-k9s.4`).
- Root `LICENSE` pointing to dual `MIT OR Apache-2.0`, generated `THIRD-PARTY-NOTICES.md` (covering Rust crates, TipTap frontend packages, and DM OFL 1.1 fonts), and deterministic CycloneDX 1.5 SBOM script (`scripts/generate-sbom.py`, `seder-k9s.21`, `seder-k9s.24`).
- Release workflow (`release.yml`) now runs a `verify` gate (tag-to-`Cargo.toml` version check, `fmt`, `cargo-deny`, `clippy -D warnings`, workspace tests) before building, packages licence notices and OFL texts into every tarball, publishes a CycloneDX SBOM, and attaches GitHub build provenance attestations (`actions/attest-build-provenance`, `seder-k9s.20`).
- CI (`ci.yml`) now builds `docker/Dockerfile` and runs a container smoke test asserting non-root execution, `seder --version`, and bundled licence notices (`seder-k9s.19`).
- Configurable background retention sweeps for expired browser sessions (hourly automatic), revoked personal API tokens (`REVOKED_TOKEN_RETENTION_DAYS`, default `30`, `0` disables), and optional audit event retention (`AUDIT_RETENTION_DAYS`, default `0` = retain indefinitely); active sessions and unrevoked tokens are never removed (`seder-l58.18`).
- Documented Seder's explicit SQLite single-writer WAL model vs PostgreSQL multi-instance guidance in `docs-site/content/developer-guide/deployment.md` (`seder-l58.15`).

### Changed

- Migrated YAML parsing and serialisation off deprecated `serde_yaml` (`unsafe-libyaml`) to pure-Rust, `#![forbid(unsafe_code)]` `serde-saphyr 3.1` with duplicate-key refusal and alias/byte budgets (`seder-k9s.16`).
- `docker/Dockerfile` now copies `themes/` for compile-time embedding, installs licence notices under `/usr/share/doc/seder/`, owns `/data` by a dedicated system user, and runs as non-root `USER seder` (`seder-k9s.19`).
- Office upload inspection (`crates/application/src/media/office.rs`) now refuses embedded OLE/ActiveX parts and non-hyperlink external `.rels` targets (such as `attachedTemplate` or `externalLink`) while still permitting ordinary clickable web hyperlinks (`seder-k9s.6`).
- `MEDIA_S3_ENDPOINT` is now parsed with `url::Url` (supporting IPv6 loopback `http://[::1]:9000` while strictly rejecting empty hosts, credentials, queries, and fragments) and `MEDIA_S3_FORCE_PATH_STYLE` uses strict boolean parsing (`seder-k9s.8`).
- `WebhookDefinition`, `FormDefinition`, and `TotpRecord` now implement redacted `Debug` formatting so secrets never appear in debug logs (`seder-k9s.11`).
- JSON imports (`seder content import` and `seder roles import`) now reject duplicate object keys at every nesting depth via `schema::parse_json_strict`, matching YAML strictness (`seder-k9s.15`).
- Refreshed `STATUS.md`, removed stale `locales:` known-issue banners across `docs-site`, repaired the broken MCP resources table, clarified role `hidden` vs YAML `hidden_from_public` in both Admin UI and docs, and deduplicated `0.47.0` changelog entries (`seder-k9s.23`, `seder-k9s.24`).
- PostgreSQL revision columns (`records.revision`, `published_revision`, `scheduled_revision`, `record_revisions.revision`, `record_reviews.revision`, `record_revision_references.revision`) are now `BIGINT` (with idempotent startup `ALTER COLUMN` upgrade from `INTEGER`), and PostgreSQL text/ID ordering uses `COLLATE "C"` so sorting (`Zebra`/`abc`/`ąbc`) matches SQLite identically (`seder-l58.11`).
- Narrowed PostgreSQL singleton and taxonomy hierarchy write locks from table-wide `LOCK TABLE records IN SHARE ROW EXCLUSIVE MODE` to per-type / per-vocabulary transaction-scoped advisory locks (`pg_advisory_xact_lock`) so unrelated collections never serialise (`seder-l58.14`).
- `confirm_totp` now binds confirmation to the verified pending secret (`WHERE user_id = ? AND confirmed = FALSE AND secret = ?`), refusing confirmation if another session rotated the pending secret in between (`seder-l58.20`).
- Schema editor saves (`POST /admin/settings/schema`) now verify target file bytes before atomic rename and `fsync` the parent directory entry afterwards (`seder-9nx.25`).

### Fixed

- `ContentService::create_draft` and `update_draft` now check and disambiguate slugs via indexed `slug_claims` lookups (`find_record_ids_by_slug_claim`) instead of full collection scans, eliminating quadratic slowdowns on large collections (`seder-a7k`).
- Fixed Admin collection table flex truncation so long record titles ellipsis cleanly instead of overlapping Status badges (`seder-1l3`).
- `list_trashed` on SQLite and PostgreSQL now guards `deleted_at` numeric sorting against malformed values so non-numeric strings never raise PostgreSQL `22P02` errors or block Trash purge (`seder-l58.10`).
- Legacy operator secrets in stored `schema_definition`/`schema_forms` checkpoints are now purged on startup even when schema validation stops with `NeedsAcknowledgement` or `Refuse` (`seder-9nx.22`).

## [0.53.0] - 2026-12-23

### Added

- Indexed slug lookup via `slug_claims` (`idx_slug_claims_lookup` + `find_record_ids_by_slug_claim`) with exact value verification replacing linear scans in `public_record_by_slug` (`seder-4os.4`).
- Storage-level dashboard editorial aggregates (`collection_dashboard_stats` and `recent_dashboard_records` on SQLite and PostgreSQL) replacing the 200-record per-collection scan on `/admin/dashboard` (`seder-4os.3`).
- Batched storage and application reads (`read_batch`, `read_published_batch`, `list_translations_batch`, `public_record_views_localized_batch`, `preview_record_views_localized_batch`, `expand_rest_records_batch`) so pages of up to 100 records with `?expand=` and localisation resolve in a constant number of storage queries (`seder-4os.5`).
- Form webhooks now support optional HMAC-SHA256 signing via `webhook_secret` (literal or `${ENV_VAR}`, stripped from `schema_forms` checkpoints and MCP schema views), sending `X-Seder-Signature`, `X-Seder-Timestamp`, and `X-Seder-Signature-V2` alongside content webhooks (`seder-59k.21`).
- Content and form webhook payloads now carry a unique `event_id` (plus `revision` on content lifecycle events) for receiver-side deduplication and ordering (`seder-59k.16`).
- Per-record FIFO webhook delivery ordering on SQLite and PostgreSQL (`due_webhook_deliveries` holds back later pending deliveries for the same `(webhook, subject)` until earlier ones reach `delivered` or `failed`, `seder-59k.17`).

### Changed

- Removed public `ContentService::repository()` so `crates/api` accesses only domain use-cases and narrow `.identity()` (enforced by `api_never_reaches_for_raw_service_repository` in `crates/api/tests/architecture.rs`, `seder-4os.10`, `seder-4os.11`).
- Documented the full-text search diacritic folding and ranking tiebreaker contract (`ORDER BY rank DESC, record_id ASC, locale ASC`) in `docs-site/content/developer-guide/rest-api.md` and `storage::SearchHit` (`seder-4os.7`).
- `claim_webhook_delivery` now persists `attempts = attempts + 1` atomically before sending, and `complete_webhook_delivery` enforces compare-and-swap against the acquired lease so worker crashes stay bounded by the retry budget and stale workers cannot clobber newer outcomes (`seder-59k.19`).
- Unresolved `${ENV_VAR}` webhook or form `webhook_secret` values are now rejected as configuration errors at server startup and enqueue time rather than silently skipped (`seder-59k.23`).
- Media upload publication (`upload_media`) now publishes through the transactional outbox so matching `record.published` webhooks fire consistently (`seder-59k.15`).
- Form notification e-mails now carry a deterministic RFC 5322 `Message-ID` (`<seder-form-<submission_id>@<domain>>`) across retries and are queued only when SMTP is configured with at least one recipient (`seder-59k.22`).
- Updated `docs-site/content/developer-guide/webhooks.md` and `forms-and-mailer.md` to match exact outbox, ordering, lease-CAS, and form-signing semantics (`seder-59k.24`).

### Fixed

- Full-text search now folds Unicode diacritics identically on SQLite FTS5 and PostgreSQL `tsvector` — including Polish `ł`/`Ł`, `đ`/`Đ`, `ø`/`Ø`, `ß` → `ss`, and prefix queries — while preserving original verbatim text for `seder verify` snapshots (`seder-4os.6`).
- SQLite `upsert_search_document` now wraps `DELETE` + `INSERT` inside a transaction so a failed insert rolls back without losing the previous search index row (`seder-4os.8`).
- Removed silent `2000`/`1000`/`200` caps in Admin record lists, navigation pane, and Forms Inbox (adding `?page=` pagination on Forms Inbox and explicit truncation notice on the Audit Log 500-event window, `seder-4os.2`).
- Embedded `themes/default/templates/record.html` as a compile-time fallback so standalone `seder` binaries without a `themes/` directory render deprecated public HTML routes with `200 OK` instead of `500` (`seder-5lw`).
- `apply_due_schedules` now isolates transient per-item errors so healthy due records in the same batch still publish, and logs + audits permanent schedule rejections (`scheduled.rejected` in `audit_events`, `seder-59k.10`, `seder-59k.11`).
- `reindex_search` now re-checks each record's and translation's live revision before writing so concurrent fresher edits are not overwritten with stale text (`seder-59k.6`).
- Republishing an already-live translation revision (`publish_translation`) is now an idempotent no-op without enqueuing duplicate `translation.published` webhooks (`seder-59k.18`).
- SQLite `enqueue_webhook_delivery` now persists the `subject` column consistently with PostgreSQL.

## [0.52.0] - 2026-12-23

### Added

- Live PostgreSQL CI now also runs the `application` query-pushdown parity test (`pushed_down_published_queries_match_the_in_memory_path_on_postgres`) and the compiled `seder verify --json` binary integration test (`g02c_postgres_verify_passes_clean_and_detects_drift_read_only`) against PostgreSQL 16 (`seder-aai.1`).
- Scheduled publications/expiries (`apply_due_publication`) and atomic content bundle imports (`apply_content_bundle`) now persist transactional `audit_events` rows (`scheduled.publish`, `scheduled.unpublish`, `content.import`) inside the same database transaction on SQLite and PostgreSQL (`seder-aai.2`).
- Pure-Rust PostgreSQL TLS (`sslmode=disable|prefer|require` via `rustls` + `tokio-rustls` + `webpki-roots`, optional `SEDER_POSTGRES_CA_CERT` PEM bundle), TCP keepalives (`30s` idle), lightweight idle-connection health pings before reuse, and unbounded default `statement_timeout` (`0`) for offline maintenance CLI commands (`seder migrate`, `verify`, `content`, `roles`, `reindex-search`) while preserving the 30-second HTTP server default (`seder-rmc.1`).
- Hourly `idempotency_keys` retention sweep (`IDEMPOTENCY_RETENTION_SECS`, default `86400`, `0` to disable) via `purge_expired_idempotency_keys` on SQLite and PostgreSQL, separate `MAX_CONCURRENT_WRITES` concurrency limit (default `128`) covering `POST` (including `/graphql` and `/mcp`) without blocking reads, dedicated `GRAPHQL_TIMEOUT_SECS` execution budget (default `15`), and calibrated GraphQL complexity (`MAX_QUERY_COMPLEXITY = 4000` with explicit weights on `status`, `firstPublishedAt`, and `lastPublishedAt` so full 100-row document pages succeed while alias amplification remains blocked, `seder-rmc.2`).
- `seder verify [--json]` verifies the entire store read-only against `SCHEMA_PATH` without mutating storage. It checks schema and structure (drafts, published snapshots, translations, singleton counts, hierarchy cycles, missing published revisions, live records of removed types), `slug_claims` parity, relation targets, media reference rules, and full-text search index consistency. Exits `0` when clean and `1` on drift (ADR 0093).
- `seder migrate --backup <path>` takes a verified pre-apply SQLite backup before running migrations and aborts before writing if the backup fails. On PostgreSQL, `--backup` is refused with instructions to use `pg_dump` or database snapshots.
- `seder migrate --dry-run` classifies every planned operation as `[lossless]` or `[destructive]` with a rollback note, warning operators to take a verified backup before destructive transforms.
- System guarantees reference in the developer handbook (`docs-site/content/developer-guide/guarantees.md`), environment promotion guide (`docs-site/content/developer-guide/promotion.md`), and ADR 0093 documenting the Content Engineering contract.
- `seder roles import --prune` revokes custom role permissions and deletes unused custom roles absent from the bundle inside one transaction; omitting `--prune` reports leftover grants, and legacy bundles omitting `approve_scope` or `request_review_scope` emit an explicit warning.
- Guarantees parity test matrix (`crates/api/tests/guarantees_matrix.rs`) mapped 1:1 to `docs-site/content/developer-guide/guarantees.md`, plus a dedicated fault-injection, concurrency, and recovery suite (`crates/api/tests/fault_injection.rs`, `seder-hf5.4`) verifying TTL-expiry idempotency fencing rollback, lost migration-lock fencing rollback, injected search-index drift detection and `reindex_search` recovery, injected publish/bundle storage faults, and consistent concurrent `GET /api/v1/manifest` snapshots under parallel writes.
- Startup-validated PostgreSQL pool bounds and timeouts (`SEDER_POSTGRES_POOL_SIZE` 1–128, `SEDER_POSTGRES_CONNECT_TIMEOUT_MS`, `SEDER_POSTGRES_LOCK_TIMEOUT_MS`, `SEDER_POSTGRES_STATEMENT_TIMEOUT_MS`) with automatic dead-connection replacement on checkout.
- Weekly Dependabot configuration (`.github/dependabot.yml`) for Cargo, Admin frontend npm, and GitHub Actions, plus a pinned `EmbarkStudios/cargo-deny-action` gate in `.github/workflows/ci.yml`.
- REST `Idempotency-Key` support (persisted in `idempotency_keys` on SQLite and PostgreSQL, ADR 0094) for `POST /api/v1/content/{type}`, `POST .../publish`, and `POST .../unpublish` with `Idempotency-Replayed: true` on exact replay and `409 Conflict` (`idempotency_conflict`) on mismatched payload; publishing an already-live revision is also idempotent without duplicating webhooks or audit entries.
- Paginated GraphQL queries `listDocumentsPage` (`DocumentPage { items, hasNext }`) and `searchDocumentsPage` (`SearchDocumentPage { items, hasNext }`), plus stable `extensions.code` values (`BAD_USER_INPUT`, `UNAUTHENTICATED`, `FORBIDDEN`, `NOT_FOUND`, `CONFLICT`, `INTERNAL_SERVER_ERROR`) on every GraphQL error (ADR 0094).
- Authorised `GET /api/v1/content/{type}?draft=true` draft listing with `TypePolicy` enforcement, `expand` support on draft reads, and `400 Bad Request` rejection of unknown query parameters or `expand` with Markdown responses.
- Standalone **JSON Schema Draft 2020-12** generation (`seder codegen json-schema` and live `GET /api/v1/schema.json` with `application/schema+json` and `304` ETag), `contenttypes.yaml` editor schema (`seder codegen config-schema`), and offline deterministic **GraphQL SDL** export (`seder codegen graphql`) (ADR 0095).
- Incremental SSG build manifest endpoint (`GET /api/v1/manifest`, optional `?type=` and `?locale=`) returning `schema_version`, per-record public `content_hash`, `revision`, and outbound `references` with strong body-hash `ETag` and `304 Not Modified` for Hugo, Zola, Astro, and custom consumers (ADR 0095).

### Changed

- `seder roles export` reads roles and permissions from one consistent snapshot transaction (`export_roles_snapshot`) and writes `--output` files atomically via `fsync` + rename. `seder roles import` validates every record type and `field_rules` field against `SCHEMA_PATH` in both dry-run and apply, rejects duplicate slugs/permissions, checks in-use roles (`count_users_with_role`) identically in dry-run and apply, preserves immutable built-in system role definitions while allowing customised `editor`/`viewer` permission matrices to round-trip cleanly, and commits the whole bundle in one transaction (`apply_roles_bundle`, SQLite and PostgreSQL, `seder-dm3.3`).
- `seder content export` avoids filename collisions when records share a slug across locales, removes only stale Seder-exported files (preserving unrelated operator files such as `README.md`), writes atomically with `fsync` (using mode `0600` on Unix for full exports containing drafts/private fields and printing a notice when `hidden_from_public` fields are present), and refuses symlinks escaping the export root (`seder-dm3.5`).
- `seder content import` refuses unknown type directories, stray files and escaping symlinks, includes the offending file path in parse and validation errors, checks bundle-wide slug collisions, duplicate singletons, filtered forward relations, translation `--prune` references, and taxonomy hierarchy cycles identically in `--dry-run` and apply, clears pending publication schedules and stale reviews on updated records inside `apply_content_bundle`, propagates `reindex_search` errors instead of ignoring them, and commits the entire bundle in one database transaction (SQLite and PostgreSQL, `seder-dm3.4`, `seder-dm3.5`).
- `seder migrate` now computes canonical formatting-independent SHA-256 checksums over parsed migration specs (while still accepting legacy raw-file checksums for previously applied migrations), refuses missing applied migration files, and refuses out-of-order pending migrations inserted before an already-applied ID.
- `seder migrate` now honours `ACCEPT_SCHEMA_CHANGE=1` from the environment on its post-migration schema check instead of accepting dropped fields unconditionally, validates each pending migration file sequentially in `--dry-run` identically to apply (including intra-stage `slug_claims` collisions), refuses empty `operations: []` files and `rename_field.from` typos against the stored schema, and takes SQLite `--backup` only after acquiring the migrator lock when pending migrations exist (`seder-0ky.1`).
- `seder verify [--json]` now reads from one consistent read-only snapshot transaction (`verify_store_snapshot`: SQLite `DEFERRED` + `PRAGMA quick_check`/`foreign_key_check`; PostgreSQL `REPEATABLE READ READ ONLY`), checks `slug_claim_owners` parity, and exits `2` (emitting `{"ok":false,"error":"..."}` under `--json`) on CLI or runtime errors so operational failures are distinct from exit `1` store drift; `seder reindex-search` also purges orphaned search rows and indexes published translations from their published base (`seder-0ky.2`).
- `seder schema-plan`, `seder reindex-search`, `seder reset-totp`, and `seder reset-admin` now reject unknown or extra CLI arguments instead of silently ignoring them (`seder-0ky.3`).
- `crates/api/tests/fault_injection.rs` now exercises `fail_apply_migration` (`fi06`), `crates/api/tests/guarantees_matrix.rs` exercises a real `rename_field` migration in `g04`, `Idempotency-Key` fencing/replay in `g07`, exit-code-`2` JSON error handling in `g02`, and strict bidirectional `Guarantee summary` table verification in `g14`; `docs-site/content/developer-guide/guarantees.md` states the exact boundaries of transactional auditing and acknowledged schema drops (`seder-0ky.5`).
- `seder migrate` acquires an exclusive database-backed migrator lock (`acquire_migration_lock` / `release_migration_lock` with SQLite and PostgreSQL parity) for the whole apply run, refusing concurrent runners explicitly.
- `seder migrate` bumps each touched record's revision at most once per migration even when the base record and multiple translations change together, updates `slug_claims` atomically inside the migration transaction, and refreshes the live full-text search index for every touched live record so `seder verify` passes immediately without restarting.
- OpenAPI 3.1.0 generation (`GET /api/v1/openapi.json` and `seder codegen openapi`) now covers every route registered in `rest::router()`, accurate query defaults/bounds (`limit` default `10`, `1..=100`), `SederProblemDetails` with `code`, `SederRecordEnvelope` with `revision`/`status`/localisation metadata, `Idempotency-Key`/`If-Match` headers, and `meta.has_next`, guarded by automated spec-vs-implementation contract tests (ADR 0094).
- REST list responses and authenticated draft reads (`?draft=true`) now emit strong SHA-256 body-hash `ETag` headers and honour `If-None-Match` (`304 Not Modified`), so distinct locales, roles, and formats never share an ETag.
- `POST` and `PUT` content write responses now return the full resolved draft envelope matching a subsequent `GET /api/v1/content/{type}/{id}?draft=true`.
- GraphQL `listDocuments` and `listDocumentsPage` batch publication metadata and referenced media assets in a constant number of storage queries when `assets`, `firstPublishedAt`, `lastPublishedAt`, or `status` are selected.
- Localisation in `fields` mode now resolves `resolved_locale` strictly by fallback candidate priority (rather than alphabetical field order) and treats an explicit `null` in a locale overlay as clearing an optional field instead of falling back; `shared` types validate and resolve `?locale=` consistently across `list`, `get`, and `by-slug`.
- `/llms.txt` and `/llms-full.txt` now return `500 Internal Server Error` if reading any content type fails instead of silently returning `200 OK` with omitted types.
- Core content mutations (create, update, publish, unpublish, restore revision, and trash across REST, Admin, and MCP) now write their `audit_events` row inside the storage mutation transaction (`*_audited` repository and service methods on SQLite and PostgreSQL) so an audit insert failure rolls back the mutation rather than succeeding unaudited.
- `slug_claims` uniqueness on SQLite and PostgreSQL is now enforced by literal `PRIMARY KEY` / `UNIQUE` constraints (`slug_claim_owners` + `idx_slug_claims_unique_source` with `AFTER DELETE` owner cleanup trigger and startup legacy duplicate cleanup), removing the table-wide `LOCK TABLE slug_claims IN SHARE ROW EXCLUSIVE MODE` bottleneck on PostgreSQL.
- Internal tooling and builds: a workspace lint policy (ADR 0092) denies `unwrap`, `expect`, `panic`, `todo`, `dbg!`, unsafe code and `Arc` method-call clones; `#[allow]` is replaced by `#[expect]` with a reason; `crates/api/tests/architecture.rs` guards crate layering, storage backend parity across all six domain traits (`ContentRepository`, `IdentityRepository`, `RoleRepository`, `SearchRepository`, `WebhookAndFormRepository`, `MigrationAndMetaRepository`), and enforces that no production REST, GraphQL, MCP, or Admin content handler calls an unaudited write wrapper (`seder-hf5.5`); `Repository` is composed of those six domain sub-traits with `crates/storage/src/sqlite/` and `crates/storage/src/postgres/` split into matching domain modules (`seder-4os.12`), single-domain API helpers (`auth.rs`, `roles_cli.rs`) narrowed to `&dyn IdentityRepository` / `&dyn RoleRepository` (`seder-hf5.5`), and internal storage transaction helpers returning typed `StorageError` (`StorageResult<T>`) directly without boxing (`seder-4os.13`, `seder-hf5.5`); 7–8 argument record write methods are replaced by typed command structs (`CreateRecordCommand`, `UpdateRecordCommand`, `PublishRecordCommand`); corrupt persisted `AccessScope` values return `StorageError::CorruptData` instead of defaulting silently, and REST JSON serialisation / Admin dashboard storage failures propagate errors instead of masking them with `unwrap_or_default()`; codegen differential tests now validate generated JSON Schema, OpenAPI 3.1 components, and `config-schema` with the independent Draft 2020-12 `jsonschema` validator (`[dev-dependencies]` only, zero production binary footprint, `seder-hf5.3`); `task audit` (`cargo deny --locked check`) passes cleanly (upgraded `tokio` 1.54.2, `serde_json` 1.0.157, `serde` 1.0.230, `rusqlite` 0.41 / `libsqlite3-sys` 0.39.x, `chacha20` 0.10.2, `pin-project-lite` 0.2.19, with a documented ignore for transitive `RUSTSEC-2023-0071` in `deny.toml`) and gates CI; `task lint:ratchet` counts documentation and pedantic debt; Cargo dev/release profiles, narrowed `tokio` features, `CARGO_INCREMENTAL=0` in CI, and removed redundant `cargo check` trim build artefacts and CI time.

### Fixed

- Read-only CLI commands (`seder verify`, `seder schema-plan`, `seder migrate --dry-run`, `seder roles export`, `seder roles import --dry-run`, `seder content export`, `seder content import --dry-run`) now open storage via `create_readonly_repository` (`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON` on SQLite; `default_transaction_read_only = on` without `INIT_LOCK` on PostgreSQL) and never run DDL, WAL changes, or startup backfills before inspecting a store (`seder-drn.1`).
- REST `Idempotency-Key` handling is now atomic and fenced across concurrent requests, TTL expiry takeovers, and crashes: `claim_idempotency_key` issues a unique `claim_token` fencing token (preventing a slow superseded worker from committing or deleting a reclaimed slot; stale commits fail with `StorageError::IdempotencyFenced` / `409 Conflict` `idempotency_fenced` and roll back the SQL transaction), `create` with `publish: true` writes `__seder_pending_publish: true` alongside the created-ID sentinel so a mid-flight crash finishes publishing on retry and synchronous publish failures (such as `409 ReviewRequired`) are cached and replayed honestly instead of returning a false `201 Created` (`seder-drn.2`, `seder-hf5.1`).
- `seder migrate` now renews its exclusive database migrator lock on a background heartbeat (`renew_migration_lock`), enforces transactional lock-owner fencing inside `apply_migration` on SQLite and PostgreSQL (rolling back with `StorageError::MigrationLockLost` if the lease was lost or superseded), and chains simulated state cumulatively across multiple pending migration files during `--dry-run` (`seder-hf5.2`).
- Admin record creation and inline drawer create/update/publish handlers (`crates/api/src/admin/records.rs`) now write transactional `audit_events` rows via `*_audited` service methods, closing the last unaudited content mutation surface across REST, GraphQL, MCP, and Admin (`seder-hf5.5`).
- Generated OpenAPI, JSON Schema Draft 2020-12, and TypeScript block/component definitions now match the runtime validator (`{ type, data: { ... } }` for inline blocks and `{ type, ref }` for component references), and `seder codegen config-schema` now matches every real `crates/schema` Rust struct (`singular_name` required, `workflow: "approval"`, top-level `publish_on_approve`, `taxonomies`, `versioning`, `CollectionPermissions`, `FieldAdmin`, `AssetField.folder`, `TableField` options, `FormDefinition` fields, `WebhookEvent::ReviewDecided`, and `WebhookTypes` `"*"` or list), guarded by differential tests (`seder-drn.3`).
- Core GraphQL mutations (`createDocument`, `updateDocument`, `publishDocument`, `unpublishDocument`, `deleteDocument`) now write their `audit_events` rows inside the storage mutation transaction via `*_audited` service methods, matching REST, Admin, and MCP (`seder-drn.4`).
- `GET /api/v1/manifest` now reads all published records, publication metadata, and translations in a single consistent database snapshot transaction (`published_manifest_snapshot`: SQLite `DEFERRED`, PostgreSQL `REPEATABLE READ READ ONLY`), preventing torn reads across concurrent publishes and eliminating per-page localisation scans (`seder-drn.5`).
- Draft `GET ?draft=true` responses now emit `"<revision>-<sha256_prefix>"` `ETag` headers and `If-Match` accepts both bare/quoted `"<revision>"` and verbatim `"<revision>-<hex>"` draft ETags (`seder-drn.6`).
- `seder migrate` now stages `MigrationRewrite::ReplaceSearch` entries and commits or rolls back full-text search index updates inside the `apply_migration` transaction on SQLite and PostgreSQL; hot record validation paths now call `schema::validate::validate_record` instead of re-validating the entire schema registry on every record (`seder-drn.7`).
- GraphQL (`map_app_error`) and `/llms.txt` / `/llms-full.txt` now log internal storage errors server-side and return `"Internal server error."` instead of leaking raw database error strings; startup legacy `slug_claims` deduplication prefers keeping live `published` claims over lexicographically smaller `draft` IDs on SQLite and PostgreSQL; and unchanged startups re-normalise legacy `schema_definition` / `schema_forms` checkpoints so historical webhook secrets or preview URLs are purged from `schema_metadata` (`seder-aai.3`).
- Office upload inspection (`crates/application/src/media/office.rs`) now rejects DTD/entity declarations and decodes XML character references in `[Content_Types].xml` before checking for `macroEnabled` (closing `macro&#69;nabled` bypasses), validates the EOCD comment length against exact trailing bytes so forged `PK\x05\x06` signatures in ZIP comments cannot hide duplicate entries, and supports legitimate ZIP64 EOCD records; YAML parsing (`crates/schema`) now enforces an expanded byte budget (`MAX_YAML_EXPANDED_BYTES = 32 MiB`) alongside `MAX_YAML_NODES` to stop small-node-count large-scalar alias amplification (`seder-rmc.3`).
- Updated `docs-site` onboarding pages (`quick-start.md` scaffolds into `./my-site` with explicit environment export, `install.md` notes post-`v0.51.0` CLI additions, `cli.md` removes the stale `locales:` known issue, and `configuration.md` documents the new PostgreSQL TLS, GraphQL timeout, write concurrency, and idempotency retention variables, `seder-rmc.4`).
- Full-text search and query pushdown parity (`seder-0ky.4`): `search_documents` on SQLite and PostgreSQL now breaks equal-rank ties deterministically (`ORDER BY rank DESC, record_id ASC, locale ASC`) and lifts the internal 50-row clamp to `MAX_SEARCH_FETCH` (2,000); `search_page` expands its fetch window past dropped/stale rows so pages stay full and `has_next` is accurate after filtering; in-memory sorting (`compare_json_values`) and equality filtering (`Predicate::matches` / `legacy_filter`) now treat explicit JSON `null` identically to missing fields and compare numbers numerically (`1 == 1.0`), matching SQLite and PostgreSQL pushdown; and PostgreSQL `list_published_matching` guards numeric `ORDER BY` casts with `jsonb_typeof(...) = 'number'` so non-numeric values yield `NULL` instead of raising a `22P02` `500` error.
- Scheduled publication of a pinned revision (`apply_due_schedules`) now builds its `record.published` webhook payload from the exact scheduled revision and indexes `SearchScope::Published` from `read_published`, eliminating the draft leak where a newer unpublished draft saved after scheduling could appear in webhook payloads or public search results (`seder-dm3.1`).
- `delete_form_submission` on SQLite and PostgreSQL now deletes the submission row scoped by `(id, form_key)` first and removes `webhook_deliveries` only when a matching submission was deleted, preventing a mismatched `form_key` from wiping another form's queued deliveries (`seder-dm3.2`).
- PostgreSQL `consume_password_reset` now locks `users` before `password_resets` (matching `create_password_reset`), eliminating the AB/BA deadlock under concurrent password-reset creation and consumption (`seder-dm3.2`).
- Uploading a media item now indexes its published full-text search row immediately after publishing, matching `seder reindex-search` and `seder verify`.
- PostgreSQL `rewrite_translation_in` reads `record_translations.published_revision` as `BIGINT` (`i64`) rather than `i32`, fixing a deserialisation panic when rewriting translations during a migration on PostgreSQL.

## [0.51.0] - 2026-12-20

### Added

- `seder restore <backup.db> [--force]` restores a backup over `DATABASE_URL`. The backup is checked first: a damaged or non-SQLite file is refused and nothing is written. An existing database is replaced only with `--force`, and its WAL and shared-memory files are removed so they cannot corrupt the restored file. Stop the server first.
- Webhook deliveries carry `X-Seder-Timestamp` and `X-Seder-Signature-V2`, an HMAC over the time and the body, so a receiver can reject a replayed delivery. The receiver guide shows the check and the window. `X-Seder-Signature` is kept for existing receivers and will be removed in a later release.
- `REQUEST_TIMEOUT_SECS` (default 30) bounds each request; a request over budget gets `503` with `Retry-After`. `MAX_CONCURRENT_READS` (default 256) bounds in-flight reads; reads beyond it get `429` with `Retry-After`.
- GraphQL documents expose `status` (`draft`, `published` or `changed`) to callers who can read the draft, and `null` to everyone else, so public reads cannot see that unpublished changes exist.
- REST record responses (create, update, authenticated read) include `revision` and `status` (`draft`, `published` or `changed`), so an update can send back the `expected_revision` it was given. Public responses keep `revision` and omit `status`.
- Webhook events `translation.published` and `translation.unpublished`. Each publish or withdrawal of a translation queues one delivery per matching endpoint, in the same transaction as the change, and carries the `locale`. A withdrawal of a translation that is not live queues nothing.

### Changed

- A published list filtered by `references_id` is answered by storage too, from a relation reference index kept with each revision. The index is filled once at startup for revisions written before it existed; if that fails, startup stops rather than serve a partial answer. Types with hidden fields or fallbacks keep this filter in memory, as the public view can differ from the stored data there.
- A published list filtered, sorted or paged by plain fields is answered by storage: one page is read, not the whole type. On 100,000 published records, one page of 101 sorted, filtered rows took 83 ms in storage and 56 s in memory (release build, SQLite). A condition on a field hidden from the public view matches nothing, and a sort on one orders by id, both without reading the type. Lists that use fallback fields, `references_id`, or a localisation policy still read the type into memory.

### Fixed

- The git mirror gives each git command a deadline (120 seconds, then the process is killed) and disables credential prompts, so a hung push no longer stops later exports. After a schema reload the mirror exports the new schema, not the one it started with.
- `seder backup` syncs the backup directory after the rename, so a completed backup survives a crash right after it.
- A custom role granted create on the media type can upload. The upload gate used the built-in role rule, which refused every custom role.
- The admin sidebar names only the collections the role may read.
- Command search no longer offers a collection, its "New" entry or its records to a role without read access to it.
- `llms.txt` and `llms-full.txt` list every published record of each type. They used to stop at 101 records per type without saying so, although the code named a cap of 500.
- The "used in" list of a media file or component counts references from every draft of the type, not from the first 200.
- The unused storage query `list_filtered` is removed. Its SQLite version put filter keys into the SQL text, which is unsafe for any key that is not a plain name. Nothing called it.
- CI actions are pinned to commit SHAs. The docs workflow checks the Zola 0.22.1 archive against its SHA-256 before it unpacks it. Pages and OIDC permissions now belong only to the deploy job, so pull requests no longer receive them. Pull request runs no longer save the Rust cache over the one main uses.
- A schema document whose YAML aliases expand past 2,000,000 nodes is refused before the copies are built. One large anchor referenced a thousand times used to expand to millions of nodes. Ordinary aliases and tags still parse.
- A schema import chain deeper than 64 files, or a schema loading more than 512 files, is refused with an error. A chain of a thousand imports used to overflow the stack and stop the server process. A file over 16 MiB is refused from its size, before it is read.
- Office uploads with a macro project are refused whatever the letter case of `vbaProject.bin` or the content type. Packages that list one entry name twice are refused too, since a reader could take either copy.
- An upload from an image picker that is not an image (for example a PDF) is refused before anything is stored. It used to be stored and then moved to the trash, leaving the original on disk.
- A raster image whose header cannot be read is refused at upload, instead of being stored with its size unchecked. The 50-megapixel budget now applies to crops and to Murklet derivatives as well as uploads. Previously a crop was refused above 20,000 pixels on one side, even for images that uploads accept.
- Media originals in S3 are checked against a SHA-256 recorded at upload before they are served or cached, so an object replaced with another image of the same type is refused. Media uploaded before this release has no recorded checksum and is served as before.
- A permanent delete of a media item deletes the S3 original first. If S3 refuses, the error is returned and the item stays in the trash for a retry, instead of being removed with its original left behind.
- AI assistant endpoint is checked: `https://` (or `http://` for localhost only) with a host and no user information. A stored key is cleared when the host changes, so it is never sent to a new host. Redirects are not followed, and prompts longer than 8,000 characters are refused before any request.
- Webhook deliveries refuse loopback, private, link-local, shared and unspecified targets, checked on each connection, so a webhook URL cannot reach internal services. Receivers on the same machine or network need `WEBHOOK_ALLOW_PRIVATE_HOSTS=1`.
- Webhook deliveries no longer follow redirects. A redirect response is a delivery failure, so a receiver cannot send Seder to an address that was never checked.
- REST problems carry a stable `code` (the title in lower snake case), and errors the server raises before a handler, such as a malformed query value, are returned as `application/problem+json` instead of text. MCP `update_draft` refuses a non-integer `expected_revision` such as `"3"` instead of ignoring it and writing unconditionally; MCP `search_records` refuses a non-integer or out-of-range `limit`.
- Search pages: REST `GET /api/v1/search` and GraphQL `searchDocuments` take `offset`, and REST returns `meta.has_next`. A query with more than 12 terms returns `400` instead of silently searching the first 12, and `limit` outside 1 to 50 or an `offset` over 1000 is refused rather than clamped.
- List `limit` and `offset` are checked the same way over REST and GraphQL: `limit` must be 1 to 100 and `offset` 0 or more, otherwise `400`. Before, REST accepted `limit=0` with an empty page that reported `has_next`, and GraphQL silently clamped out-of-range values.
- GraphQL `listDocuments` and `searchDocuments` cost their effective `limit` times the selection, and `assets` costs 10 per document, so a wide page is refused by the complexity limit before it runs. Before, a page of 100 cost the same as a page of 1.
- `?expand=` is checked against the schema: unknown fields, non-relation fields, paths deeper than two segments and empty segments return `400`, where they were skipped before. Expansion has a budget of 200 target resolves per request, shared across a list; when it runs out the response sets `x-expand-truncated: true`.
- The publication schedule reports `draft_revision` (REST and GraphQL) and returns the current `draft_revision` and `version` in the `409` body when they are stale, so a client can retry from a schedule read. Before, the schedule reported the scheduled revision, which clients could not pass back as the draft revision.
- A signed preview link is checked against its issuer as they are now. A deactivated or deleted issuer ends the link, and a reduced role limits what the link shows; before, the role recorded at minting applied for the link's whole lifetime.

- A login challenge does not survive deactivation, a password reset, or an administrator's reset, and reactivating an account does not revive it. An administrator's reset also cancels an unused reset link. Both backends.

- Revisions, translations, reviews and slug claims must belong to an existing record. PostgreSQL enforces this with foreign keys that cascade on delete; SQLite refuses such writes with triggers, which also apply to existing files. Rows left behind by earlier versions are removed when the database starts.

- On PostgreSQL, a role deleted while a user was being assigned to it can no longer leave that user on a missing role. One of the two operations is refused, and the assignment names the missing role.

- Concurrent password reset requests on PostgreSQL leave one usable token. Before, racing requests each kept a token, so several reset links worked at once.

- Startup no longer recreates a deleted published revision from the current draft. The revision-row backfill runs once, on both backends. A record that points at a published revision with no stored row stops startup with a message, instead of being served with the draft in its place.

- Starting several processes on one SQLite file, fresh or upgraded from an older version, no longer fails with `duplicate column name`. The schema bootstrap runs in one immediate transaction.

- SQLite databases open in WAL journal mode, so readers no longer wait for the writer. Startup removes sessions left behind for users that no longer exist, and reports how many.

- Unpublishing a record releases the slug it published, as expiry already did. Another record can take that slug at once, on SQLite and PostgreSQL.

- The development compose file no longer starts with the administrator password `admin`. `docker compose up` now requires `ADMIN_PASSWORD` in the environment or in `docker/.env`.

- Import dry run models the write for slugs. A bundle without a slug over an existing record keeps the stored slug, and a generated slug is disambiguated, so a dry run no longer refuses what the import accepts.

- Delivered and failed webhook deliveries are removed 30 days after their last update, so the queue no longer grows without limit. Pending deliveries are kept.
- Deleting a form submission also deletes its queued form webhook and e-mail deliveries, so a removed submission is not sent later.

- `record.unpublished` and `record.deleted` webhooks carry the published revision that is withdrawn, not the draft. A scheduled expiry does the same. A failed read now fails the withdrawal, so no event is lost to a silent read error.
- Translation search rows follow their base. A base publish, edit, discard, restore or scheduled publish rebuilds them, and an unpublish or scheduled expiry removes all published rows of the record. Before, a Fields-mode translation kept the base text it was indexed with until a manual reindex.
- Trashing a record clears its review. Restoring it needs a new review request, so an approval given before the trash does not carry over. A decision that races with the trash is refused and writes no decision or webhook.
- A translation save, publish, unpublish or delete that races with a trash of its record is refused, so a trashed record's translations are no longer edited or deleted. The check is in the storage write, in the same transaction, on both SQLite and PostgreSQL.
- A migration that converts a number to an integer refuses a fraction and a value outside the 64-bit integer range. Before, `1.5` became `1` and a huge value saturated, and the migration was recorded as applied.

## [0.50.0] - 2026-12-20

### Fixed

- A schema reload from Settings checks the stored records without holding the state lock. Before, the lock was held for the whole check, and /health and every other request waited behind it. The lock is taken only to commit, and a reload checked against a schema that another reload has since replaced is refused.
- The schema checkpoint is written only if the stored hash is still the one the change was read against. Two instances starting or reloading with different schemas no longer overwrite each other silently; the later one is refused and asked to reload or restart. A failed save restores the checkpoint only if it is still the one that was written.
- Startup and reload need an explicit `ACCEPT_SCHEMA_CHANGE=1` for a changed form, a removed locale or a changed default locale, and for a record type that moved between kinds. Before, these passed silently. Rotating a form's notification address or webhook URL is not a schema change and does not ask.
- A migration is refused, and nothing is recorded, when a record or translation was published,
  withdrawn, or a record of its type was created or removed between the read and the commit. Before,
  a record created in that window kept its old shape while the migration was recorded as applied.
- A migration is refused, and nothing is recorded as applied, when an operation names a field the
  schema does not define, a locale that is not supported, or leaves a stored record or translation
  invalid. The schema check at startup does not read stored data, so this was not caught before.
- A migration reads every record of a type, not only the first page of 1000. Records past the
  first page were skipped while the migration was recorded as applied.
- A dry run applies the whole chain of operations, so a conflict that appears only in a later
  operation is reported by the dry run as it is by a real run.
- Discarding a draft clears a scheduled publish of that draft, so it no longer goes live after the
  discard. A scheduled unpublish of the live revision is kept.
- A scheduled publish that needs review applies only while its revision is still approved. An
  approval withdrawn after the due list was read no longer lets the revision go live.
- Scheduled publishes and expiries update the search index, so a scheduled publish is found by
  search and a scheduled expiry is no longer found in the published index. The mirror follows only
  changes that actually applied.
- A manual publish that needs review applies only while the review of the published revision is
  approved, checked in the same write. An approval withdrawn during the publish no longer lets an
  unapproved revision go live.
- Requesting a review writes only if the review it read is still stored. A decision made while
  the request was being written is no longer overwritten by a stale request.
- A role whose stored field rules cannot be parsed is refused instead of losing its field rules,
  which had exposed hidden fields to that role.
- Duplicating a record does not copy its hidden or read-only values into the copy; a restricted
  slug gets a fresh value. Restoring a revision keeps the current values of fields the role may not
  write, in the admin and the REST API.
- The editor shows a reference label only for a target the role may read, and lists a "used in"
  record only if the role may read it, with the fields it may read.
- A translation save keeps the stored value of each localised field the role may not write, and
  a write to such a field is refused in GraphQL. The admin editor and REST already refused or
  ignored these writes, but a save of other fields used to drop the stored value.
- Creating a localised record checks the locale against the schema's supported locales and the
  base record against the same type. An unknown locale or a foreign base is refused.

- Schema imports must stay inside the directory of the entry file, after symlinks are resolved.
  An import such as `../x.yaml` or a symlink pointing outside is refused, so the schema editor
  cannot list or write files outside the schema tree.

- `seder init` and `seder backup` refuse an unknown option such as `--forc` with a usage error and
  change nothing. Before, `init --forc` used it as the directory name, and `backup --forc` could
  write a file named `--forc`.
### Changed

- The server checks its settings before it binds the port, opens the database, imports
  `CONTENT_DIR` or bootstraps the admin. Bad `MEDIA_MAX_BYTES`, `TRASH_RETENTION_DAYS`,
  `MEDIA_PRESETS`, `MEDIA_SCAN`, `MEDIA_PUBLIC_URL`, `COOKIE_SECURE`, `ENABLE_PUBLIC_HTML`,
  OIDC or S3 settings, an unreadable schema, or a half-set or empty admin pair now stop startup
  with no side effects.
- Creating a record with a `locale` requires the schema to declare `locales` with that locale.
  Schemas without `locales` that sent a locale on create now get a validation error (422 in REST).

- Content import checks identity before writing anything. A bundle item whose ID is not portable,
  whose ID is held by a record of another type, or whose ID is held by a trashed record is refused
  in the dry run and in a real import, and the store stays unchanged. Before, such an item could fail
  partway through the write and leave earlier items behind.
## [0.49.0] - 2026-12-20

- Content import validates against the record the write will update. A singleton's bundle item is
  checked against the stored singleton, so the dry run no longer rejects a slug the real import
  accepts. A bundle that publishes an item of an approval-workflow type is refused before anything is
  written, since the import cannot grant the approval.
### Added

- Content import checks translation overlays the way saving them does. A fields-mode overlay is
  validated merged over its base, so a required shared field no longer makes a valid bundle fail.
  An overlay that sets a shared field, an unsupported or default locale, or a translation of a
  shared-mode type is refused in the dry run and in a real import.
- Administrators can see recent webhook and form-notification deliveries at Settings → Webhook
  deliveries: status, attempts and the last error. Payloads, signatures and target URLs are not
  shown (ADR 0091).
- `seder reindex-search` rebuilds the search index from stored data without republishing anything
  or sending webhooks. Search index write failures are now reported by the rebuild, which lists
  every failed row.

- Canonical content files are format version 2. An operator export keeps a record's draft and its
  live snapshot apart in `data` and `published_data` (and the same for translations), so a draft that
  has moved past its published version survives export and import. Import still reads version 1 files,
  where `data` was the only value.
### Fixed

- Content import withdraws what the bundle does not publish: `published: false` on a record or
  translation takes a live version down and keeps the draft. The import summary counts only
  publications that succeeded.
- `seder content import --prune` moves live records the bundle does not name to the trash, reports
  them in a dry run, and refuses when a bundle record still points at one of them. The startup
  import never prunes.
- Importing content the store already holds writes nothing: no new revisions and no webhook
  deliveries. Boot with an unchanged `CONTENT_DIR` no longer republishes every record.
- A migration rewrites trashed records as well as live ones, so a restore brings back data in the new
  shape. A schedule follows a migrated record: its due publish publishes the migrated draft, not the
  revision the migration replaced.
- Content import writes relations between records of the same bundle. A relation to a record
  written later (forward, self, cyclic, or to a singleton) is left out of the first write and
  restored once every record exists. A required relation to such a record is refused before
  anything is written, because a record cannot be created without it.
- The singleton editor needs read rights on the singleton, like the collection editor. The design-system
  page needs a signed-in user (it is enabled only with `ENABLE_COMPONENT_CATALOGUE=1`).
- Relation options in an editor list only the records the signed-in role may read. Before, a
  role without read rights on the target type saw its labels.
- The new-record drawer needs create rights on the type, like the create route.
- The SEO preview needs read rights on the record whose id it is given, and that record must be
  of the type in the URL. Before, any signed-in role could read a record's first publication date.
- The video, embed and map lookups used by the editor now need a role that may read content, like
  the geocode lookup already did. Before, any signed-in role could fetch link metadata.
- The MCP schema view keeps only listed keys at every field depth, including nested fields,
  blocks, admin layout, form fields and localisation. A key added to the schema later is withheld
  until it is listed.
- The admin sidebar and command search list only the forms whose inbox the signed-in role may
  read. Before, their names and keys were shown to every role.
- `inbox_roles` entries must be valid role slugs (lowercase letters, digits, `-` and `_`). Startup
  warns about a listed role that does not exist, since custom roles live in the database.

## [0.48.2] - 2026-12-20

### Fixed

- Changing the status of, or deleting, a form submission needs the inbox read rights of its form.
  Before, any role that could update content could do it by ID. A submission is changed only
  through the form it belongs to.
- A password reset through the emailed link ends the account's API tokens, as an administrator
  reset already did. Admin recovery ends them too. Before, a token issued before the reset kept
  working.
- `meta.has_next` is true when a page of 100 records has more behind it. Before, it was always
  false at the maximum page size.

## [0.48.1] - 2026-12-20

### Fixed

- `seder roles`, `seder content`, `seder migrate`, `seder schema-plan`, `seder reset-admin` and
  `seder reset-totp` were refused as unknown commands in 0.48.0. They run again. Commands are
  checked against an explicit list, and a test keeps that list in step with the handlers.

## [0.48.0] - 2026-12-19

### Added

- Content and audit list responses report `meta.has_next`, so a client can tell whether another
  page exists without a count query. ADR 0090 records why `total` is not included yet.
- `SEDER_POSTGRES_POOL_SIZE` sets the number of PostgreSQL connections kept open (default 4).
- Each form has `inbox_roles`, a list of roles that may read its inbox. Administrators always may;
  editors may by default; viewers may only when listed.

### Changed

- Each migration commits as one transaction, in SQLite and PostgreSQL. A failed migration rolls
  itself back; migrations before it stay applied. Operations inside one migration see each other.
- Imports validate every base record and translation before any write. Records keep the ID they
  had in the export; repeated or non-portable IDs are refused.
- Webhook and form-notification deliveries are stored in the transaction of the change that
  causes them. A refused change queues nothing.
- Form submissions are readable by administrators and editors by default. Viewers need `inbox_roles`.
- `ENABLE_PUBLIC_HTML` and `COOKIE_SECURE` accept `0`, `false`, `no`, `off` (and `1`, `true`,
  `yes`, `on`). Any other value stops startup.
- `seder init` refuses to overwrite an existing README, `.env.example` or schema without `--force`.
  `seder codegen --out` refuses an existing file without `--force`.
- Repeated YAML keys are refused at every depth. Before, the last of two entries with the same key
  silently won.
- `MEDIA_S3_ENDPOINT` must use `https://` (`http://` only for `localhost`) and carry no
  credentials, query or fragment.
- The MCP schema view keeps only listed keys. A key added to the schema later is withheld until it
  is listed.
- Imports, schema loads and migrations refuse documents larger than 16 MiB.

### Fixed

- Picker options, the content export and the forms CSV read every record. They stopped at 10,000,
  so a larger type gave partial options or a partial export without an error.
- Translation slug uniqueness reads every live record, not the first 10,000 of a type.
- Password reset and deactivation revoke API tokens. Reactivating the account does not restore them.
- Changing the AI provider no longer carries the stored API key to the new provider.
- Signed S3 requests are never followed to another host.
- SMTP passwords and OIDC client secrets no longer appear in `Debug` output.
- Backups are created owner-only (mode `0600`) before any data is written to them.
- Migrations rewrite records to a new revision, and a translation rewrite bumps its record's
  revision, so stale reads are refused.
- Media crop temporary files use unique names, so concurrent crops cannot corrupt each other.
- The git mirror is notified after scheduled publications.

## [0.47.0] - 2026-12-19

### Fixed

- Published-only exports and the git mirror no longer write fields marked `hidden_from_public` inside translations.
- Hidden fields no longer reach public output through translations: derived fallbacks and SEO
  are computed from translation data with hidden fields removed, and the GraphQL localised
  document query applies the public view after resolution.
- Public webhook payloads leave out fields marked `hidden_from_public`.
- The stored schema copy no longer holds webhook signing secrets, webhook URLs, form notification targets or preview URL templates. Copies written by earlier versions keep them until the next schema checkpoint is written; rotate any secret that may have been exposed.
- MCP schema views (`seder://schema`, `seder://schema/{type}`, `describe_content_type`) no longer expose form notification recipients, webhook URLs, constants, permissions or preview URL templates to any token.
- SQLite enforces foreign keys, as PostgreSQL already did. A session or role link to a missing
  user or role is refused, and deleting a user removes its sessions. SQLite also waits up to five
  seconds for a locked database instead of failing at once.
- A scheduled publish checks its revision when it comes due. If the type has an approval workflow,
  the revision must still be approved, and its slugs must still be free. Before, a revision whose
  approval had lapsed could go live from the schedule.
- A scheduled publish or expiry keeps the published slug claims in step with the record.
- Audit event IDs carry a random suffix, so two processes or a restart cannot reuse one. A failed
  audit write is logged instead of dropped silently.

## [0.46.0] - 2026-12-19

### Upgrade notes

- GraphQL `createDocument` and `updateDocument` no longer publish when `publish` is omitted,
  as the 0.45.0 notice announced. Pass `publish: true` to publish on save. The `Warning` header
  is gone with the old default.
- Slug uniqueness is enforced by the database. At startup, existing records and translations
  are claimed. Duplicates left by earlier races are logged as `Warning: slug claim not recorded`
  and stay unclaimed until one of them is renamed. Check the startup log after upgrading.
- Run `migrate` before starting the new server if you rewrite data. The next startup then
  re-claims slugs for the rewritten records.

### Changed

- GraphQL publish defaults are explicit: `createDocument` and `updateDocument` publish only
  when `publish: true` is sent. See ADR 0088.
- Slug uniqueness for records and translations is enforced by storage in the same transaction as
  the write (ADR 0089). Two concurrent writes can no longer store the same slug. The application
  check stays in front of each write for a clear message.

### Performance

- Localised slug lookups ask storage for the candidate records before reading translations, instead
  of reading every record of the type.

## [0.45.0] - 2026-12-19

### Upgrade notes

- REST `PUT` and GraphQL and MCP updates keep fields the request omits. Send `null` to clear a
  field. See the 0.45.0 section of [upgrading](docs-site/content/getting-started/upgrading.md).
- GraphQL `createDocument` and `updateDocument` still publish when `publish` is omitted, and
  responses carry a `Warning` header. The default changes in 0.46.0. Pass `publish` explicitly.
- Hidden fields (`permissions.hidden_from_public`) are removed from every anonymous read.
  Check the list for fields that were public before.

### Added

- GraphQL `requestReview`, `decideReview` and `unpublishDocument` mutations. Each applies the
  same policy as its REST route. Reviewers cannot decide on their own request.
- Revision-pinned publishing. GraphQL `publishDocument(expectedRevision)` and REST publish with
  `If-Match` refuse a publish when the draft has moved on. GraphQL `Document.revision` gives
  clients the value to pin to.
- A save whose publish then fails reports the saved revision and how to retry. REST returns
  `Draft saved, not published` with `saved_revision`.
- `permissions.hidden_from_public` in the schema. Anonymous reads remove those fields from
  lists, slug lookups, singletons, filters, sorting, references, derived fallbacks and
  alternates. The search index omits them too. See ADR 0088.
- GraphQL query depth (12) and complexity (2000) limits, counting aliased fields.
- Webhook deliveries carry an `X-Seder-Delivery` identifier that stays the same across retries.
- The git mirror exports the whole store once at startup.

### Changed

- Content webhooks are durable. Each delivery is stored before its first attempt and
  retried with backoff (up to six attempts, then `failed`), and it survives a restart.
  Previously a delivery that failed three times, or was in flight during a restart, was
  lost. The worker starts with the server.
- Form notification e-mails and submission webhooks are queued in the same durable table
  before the response is sent. Before, a crash after a submission could lose them.
- Webhook deliveries are claimed before they are sent, so two instances do not send the same
  delivery twice.
- Partial updates. REST `PUT`, GraphQL `updateDocument` and the MCP update tool merge the
  fields they receive into the draft, as the documentation already described.
- Review decisions by an author with `Own` scope are limited to their own records. Approving a
  type that publishes on approval needs the Publish grant. The approve control is hidden from
  the author of a request.
- Trashing a record unpublishes its translations, and restoring it does not publish them.
- Translation publication follows the approval workflow. It is pinned to the draft revision that
  was validated and refuses trashed records.
- Migrations are checked against the schema before any write. `rename_field` refuses an existing
  target. Rewrites compare the revision they read and stop if it moved.
- A schema checkpoint with an unreadable stored definition needs acknowledgement at the next start.
- The git mirror commits only its own directory and notifies from every publication path. Failed
  pushes are retried with backoff, and the commit stays local until a push succeeds.
- `content import` rejects repeated IDs and IDs that belong to another type, including in
  `--dry-run`.
- Operator commands: unknown commands and `migrate` flags are errors. `--dir` needs a value.
  `ADMIN_USERNAME` and `ADMIN_PASSWORD` must not be empty. The listener binds before any database
  side effect, so a busy port no longer changes data.
- Images above 50 megapixels are refused at upload. Crops decode with size limits.
- Backups refuse the live database and its sidecars, and write to a temporary file that is checked
  before it replaces the destination.
- Search indexes published translations from the published base only, so unpublished shared text
  does not reach public snippets.
- Locale-aware lists, lookups and reindexing read every record of a type, in pages. A fixed
  10,000-record cap dropped records silently.
- MCP `validate_document` needs a write grant on the type. It no longer answers slug questions to
  read-only callers.

### Security

- Anonymous readers no longer receive hidden fields through singletons, derived fallbacks, filters,
  sorting or the search index. Previously a singleton was not stripped at all.
- Every admin page that renders a record checks the type policy: the drawer, preview, pickers,
  media, dashboard, forms inbox, schedule and editor error renders. Editor error renders used to
  show hidden fields.
- GraphQL translation and schedule mutations apply the record policy.
- Access fails closed. A failed lookup of a role's policy denies access instead of falling back to
  the default policy.
- The MCP schema view omits webhook secrets, form notification targets, webhook URLs and constants.
- A webhook whose secret refers to an unset environment variable is skipped, not sent unsigned.
- Hydrated S3 originals are checked against their kind and the size limit before they are cached.
- Temporary files for media writes, hydration and crops have unique names.

### Fixed

- Expanded REST reads carry an `ETag` computed from the body that is sent, so a change to a
  related record is no longer answered with `304 Not Modified` and stale data. Plain reads
  include the locale in their tag. Single-record ETags are computed from the body too.
- A malformed `If-Match` header returns `400` instead of being ignored, and `If-Match` that
  disagrees with `expected_revision` also returns `400`. GraphQL `updateDocument` accepts
  `expectedRevision`.
- Signed consumer previews apply the issuing user's read policy when redeemed. Fields
  hidden from that role stay hidden, and a token without its issuer is refused. Tokens
  minted before this release stop working once they expire or are reissued.
- Review decisions are written only while the request is still waiting. Two reviewers
  deciding at once can no longer overwrite each other; the second gets a conflict. An
  approval is recorded before publication, so a failed publish leaves it approved and
  unpublished rather than rolled back silently.
- Restoring a trashed singleton is refused when another live singleton exists.
- Publication, unpublish and update on a trashed record are refused in both SQLite and PostgreSQL.
- Migration rewrites no longer overwrite a newer edit made while the migration ran.
- The PostgreSQL test suite gives each test its own schema, so a rerun against the same database
  passes.

## [0.44.0] - 2026-12-17

### Security

- **Two-factor sign-in (TOTP).** Accounts can add an authenticator app under My account.
  Sign-in then asks for a six-digit code or a single-use recovery code. Secrets are encrypted
  with `TOTP_ENCRYPTION_KEY`. Codes are single-use per 30-second step. Operators can run
  `seder reset-totp <username>`. See ADR 0087.
- **Password reset by e-mail.** Sign-in offers **Forgot your password?** when SMTP and
  `PUBLIC_BASE_URL` are set. Links are single-use, expire after 30 minutes, are stored as
  digests, and sign out the account's sessions when used. Requests are rate limited. See
  ADR 0087.
- **Client address for rate limits.** `X-Forwarded-For` and `X-Real-IP` are honoured only
  from peers listed in `TRUSTED_PROXIES`. Sign-in and form limits can no longer be bypassed
  by a forged header, and clients without a proxy no longer share one bucket.
- **Forms CSV export.** Cells that start with `=`, `+`, `-`, `@`, tab or carriage return are
  prefixed with an apostrophe, so spreadsheets show them as text.

### Added

- **Document uploads.** Media accepts DOCX, XLSX, PPTX, CSV and plain text, recognised by
  content. Office packages are checked from their index, and macro projects are refused.
- **`accept` on `file` and `image` fields** limits the formats a field takes. The media
  picker and the upload drawer offer only those formats.
- **Malware scanning** of uploads through `MEDIA_SCAN=clamd://host:port`. Unreachable
  scanners refuse uploads.
- **`MEDIA_PUBLIC_URL`** gives published documents a separate origin.
- **`folder` on `file` and `image` fields and on media.** Groups uploads logically. The
  field's picker offers only that folder, and new uploads are filed there. The Library
  lists folders and filters by them.

### Changed

- PDF and other non-image media download as attachments instead of rendering inline, with
  a sandbox policy. Images are unchanged.

## [0.43.1] - 2026-12-17

### Fixed

- **`seder init` starts.** The schema loader accepts the top-level `locales` section the
  scaffold writes, so the quick start serves without editing the generated files.
- **Required text.** A required text or textarea field holding only whitespace is reported
  as missing on save, publish and form submission.
- Release workflow builds Intel macOS on `macos-15-intel`; `macos-13` is retired.
- CI and Pages workflows use action majors that run on Node 24.

### Added

- **Publication schedule API.** `GET` and `PUT /api/v1/content/{type}/{id}/schedule` read,
  set and clear a draft's schedule, guarded by the revision and version you read. GraphQL
  gains `setPublicationSchedule` and a `version` field on `publicationSchedule`. Both apply
  the approval rules of ADR 0085.
- **Editorial review panel** in the record editor's Publishing panel: request review,
  approve or reject with a note, within the role's permissions.
- **Optional OpenID Connect single sign-on ([ADR 0084](documentation/adr/0084-oidc-single-sign-on.md)).**
  - Configure with `OIDC_ISSUER_URL`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET` and
    `OIDC_REDIRECT_URL`. With none of them set, nothing changes.
  - Authorization Code with PKCE, `state` and `nonce`. ID tokens are verified
    with the `openidconnect` crate (signature, issuer, audience, expiry, nonce).
  - Accounts are matched by a verified email, stored as a link to the provider
    subject. Settings → Users & access has a new optional **Email** field that
    sets the match.
  - `OIDC_AUTO_PROVISION` (default `false`) and `OIDC_DEFAULT_ROLE` create
    accounts for unknown verified emails. A provider claim never grants `admin`.
  - Successful and failed sign-ins write `oidc_login` and `oidc_login_failed`
    audit events. Failures share the login rate limiter.
  - Local passwords and `seder reset-admin` stay available when the provider is down.
- Shared `ui::link_button` primitive for navigation styled as a button, with a
  catalogue example and a component-spec section.

- **Editorial approval workflow (ADR 0085, opt-in).** A content type can set
  `workflow: approval`. Its records then publish only after a reviewer approves the
  current revision. Approval is cleared by any later save. An author cannot approve their
  own request. `publish_on_approve: true` publishes on approval. Permissions `request_review`
  and `approve` join the role matrix and the YAML `permissions:` block. Scheduled publication
  requires an approved revision. Endpoints: `POST /api/v1/content/{type}/{id}/review/{request,approve,reject}`.
  Webhook events `review.requested` and `review.decided`. The record editor's Publishing
  panel shows the review state and its controls. Types without a workflow are unchanged.

### Changed

- User emails are stored lower-cased. Two accounts cannot share an email.
- Existing SQLite and PostgreSQL databases gain the `users.email` column and
  the `user_identities` table on start-up. No data is rewritten.

- **Documentation rewritten.** README, the Zola site and `.env.example` now match
  the code, and the Zola site covers single sign-on in its own guide. No behaviour
  changes.
  - Corrected the `HOST` default (`0.0.0.0`) and the `SMTP_FROM` default.
  - `.env.example` now lists the SMTP, `MCP_MODE`, `RECOVERY_PASSWORD`, `PHOTON_URL`
    and `MASTODON_INSTANCES` variables, and uses the `seder schema-plan` command.
  - Form webhook payload and rate-limit behaviour are described as the code
    implements them.
  - Added a complete reference for content modelling, every field type, rich text,
    tables and embeds, the REST API, webhooks, errors, the command line, and upgrading
    and migrations. Each page describes the code as it is; known defects are named where
    they affect the reader.
  - Added an introduction covering the name, the reasons for a headless, self-hosted
    CMS, the problems addressed for each role, and the role of AI.
- **ADR 0085 accepted** for opt-in editorial approval. Its first slice ships in the
  Added section above.
- **Documentation gaps closed.** Added the GraphQL reference, a glossary and a security
  page. Rewrote the MCP agent server page and the forms inbox page to match the code. Removed
  the combined REST and GraphQL page, which the REST and GraphQL references replace.
- **User guide completed.** Rewrote editing and publishing, workspace and localisation
  (the last states that translations cannot be configured yet). Added a troubleshooting
  reference keyed to the exact messages the server returns.
- **Known issues recorded.** Forms CSV export does not neutralise spreadsheet formulas (P1).
  GraphQL has no mutation to unpublish a whole record; REST does.

## [0.42.1] - 2026-12-16

### Changed

- Internal module layout only, with no change to routes, responses or behaviour:
  `ContentService` is split into concern modules under `crates/application/src/service/`,
  the admin and REST handlers are split out of `admin.rs` and `rest.rs` into
  per-concern modules, and unit tests move to `tests.rs` files next to their modules.

## [0.42.0] - 2026-12-16

### Added

- **Soft delete and Trash ([ADR 0083](documentation/adr/0083-soft-delete-trash-and-retention.md)):**
  - Deleting a record moves it to the Trash. It is unpublished, its scheduled
    publication or expiry is cancelled, it leaves the search index, and the
    `record.deleted` webhook fires. Revisions and translations are kept.
  - **Settings → Trash** (`/admin/settings/trash`) lists trashed records with
    who deleted them and when. **Restore** returns a record as a draft and
    re-checks its slug and relation targets. **Delete permanently** requires a
    confirmation tick and the type's `delete` permission.
  - Trashed records do not hold their slug. Restoring one whose slug is now
    taken fails with a clear message and leaves the record in the Trash.
  - `TRASH_RETENTION_DAYS` (whole number, at least 1) purges records that have
    been in the Trash that long, checked hourly. Unset keeps them until purged.
  - Admin, REST, GraphQL and MCP reads exclude trashed records in SQLite and
    PostgreSQL. Restores and purges are written to the audit log.
- **Inline action form (design system):** `ui::inline_form` and `.ui-inline-form`
  render one row-level POST action with its CSRF token and optional
  confirmation, used by the Trash page and documented in the component catalogue.

### Changed

- REST `DELETE`, GraphQL delete and admin bulk delete now move records to the
  Trash instead of removing them. Purge them from the Trash to remove them
  permanently.
- Admin bulk delete reports *Moved to Trash* and records the acting user as the
  deleter.

## [0.41.0] - 2026-12-16

### Added

- **Admin bulk actions and one-click record Duplicate:**
  - Record tables now include row selection checkboxes, *Select all*, and a
    `.ui-bulk-bar` toolbar (`POST /admin/{type}/bulk`) for batch **Publish**,
    **Unpublish**, and **Delete** with per-record `TypePolicy` enforcement,
    reference-deletion protection, and audit logging.
  - Non-singleton, non-media records in the editor gain a **Duplicate** button
    (`POST /admin/records/{id}/duplicate`) that clones the record as a new draft
    with safe `-copy-...` slugs and redirects straight into the copy.
- **Visual field-by-field revision diff:**
  - Revision history rows in the editor now open a collapsible `<details>`
    `.ui-diff` view comparing historical and current draft field values without
    requiring JavaScript.
- **Media and component "Used in" references panel:**
  - `ContentService::referencing_records` surfaces all draft records referencing
    a media item or reusable component (with record link, type badge, and field
    path) directly in the editor.
- **Operational readiness (`GET /ready` and `seder backup`):**
  - `GET /ready` verifies live database connectivity (`200 OK` JSON or
    `503 Service Unavailable`).
  - `seder backup <output.db> [--force]` creates atomic, WAL-safe online SQLite
    snapshots via `VACUUM INTO`.

## [0.40.0] - 2026-12-16

### Added

- **Content lifecycle webhooks (ADR 0018):**
  - Top-level YAML `webhooks:` section (supported in root `contenttypes.yaml`
    and modular `imports:`) firing asynchronous HTTP POST notifications on
    `record.published`, `record.unpublished`, and `record.deleted` (including
    scheduled publications and expiries).
  - Supports content-type filters (`"*"` or explicit list), `${ENV_VAR}` secret
    interpolation, `X-Seder-Signature` HMAC-SHA256 signing, `X-Seder-Event`,
    10-second timeout, and 3-attempt exponential backoff (`1s`, `5s`).
- **Opt-in CORS for headless delivery (`CORS_ALLOWED_ORIGINS`):**
  - Allowlist or `*` wildcard CORS headers and `OPTIONS` preflight handling on
    `/api/v1`, `/graphql`, `/llms.txt`, `/llms-full.txt`, and `/media/*` (never
    `/admin`), preserving `Vary: Accept, Origin`.
- **Brute-force rate limiting on `/admin/login`:**
  - Sliding-window rate limiter per client IP and username (10 failed attempts /
    15 minutes) returning `429 Too Many Requests` with `Retry-After` and
    recording `login_failed` / `login_rate_limited` audit events.
- **OpenAPI 3.1, strict TypeScript codegen, and bounded REST `?expand=` (ADR 0082):**
  - Dynamic `GET /api/v1/openapi.json` generated from the loaded `Registry`.
  - Database-free CLI `seder codegen ts|openapi [--out <path>] [--schema <path>]`
    emitting strict, zero-`any` TypeScript definitions for collections,
    singletons, taxonomies, components, blocks, and forms.
  - Bounded `?expand=cover,author.team` (max depth `2`, cycle-protected,
    published targets only) hydrating relations and media under `_expanded` on
    public REST endpoints.
- **Proposed architecture decisions:** added ADR 0083 (Soft delete / Trash) and
  ADR 0084 (SMTP password reset, TOTP 2FA, and optional OIDC SSO).

## [0.39.3] - 2026-12-16

### Added

- **Responsive stacked mobile tables (`.ui-table--stacked`) in the Seder design
  system:**
  - Data tables across the Admin UI (Users, Roles, Role fields, API tokens, MCP
    tools, Revisions, Forms Inbox, Audit log) and the Zola documentation site
    automatically hydrate `data-label` from `thead th` and stack into labelled
    mobile cards below `720px`, with `.ui-table-scroll` fallback when JavaScript
    is disabled.
  - Added a **Mobile cards** preview option to the **Data table** specimen in
    `/design-system`.

## [0.39.2] - 2026-12-16

### Added

- **RFC 9110 HTTP caching on public REST delivery:**
  - Published single-record endpoints (`GET /api/v1/content/{type}/{id}`,
    `GET /api/v1/content/{type}/by-slug/{slug}`, and
    `GET /api/v1/singletons/{type}`) emit `ETag` (distinct JSON `"{rev}"` and
    Markdown `"{rev}-md"` validators), `Cache-Control`, and `Vary: Accept`, and
    return `304 Not Modified` on matching `If-None-Match` headers.
  - Published collection list and search endpoints (`GET /api/v1/content/{type}`,
    `GET /api/v1/search`, `GET /api/v1/search/suggest`) emit
    `Cache-Control: public, max-age=..., stale-while-revalidate=...`.
  - Configurable TTL via `PUBLIC_CACHE_MAX_AGE` (default `60` seconds, clamped
    to `86400`, `0` switches to `no-cache`) and per-content-type
    `constants.cache_seconds` in YAML.
  - Private, draft, preview, and audit endpoints continue to enforce
    `Cache-Control: private, no-store`.

### Changed

- Darker recessed `--code-bg` surface for code blocks across the Royal, Dark,
  and Light themes in both the Zola documentation site and the Admin UI.
- Responsive mobile layout for the Zola documentation site: single-column card
  grids on narrow screens, compact non-overflowing topbar, scrollable prose
  tables, and stacked search results.

## [0.39.1] - 2026-12-16

### Added

- **Guttenbergovitz Royal** colour theme (`#32243f`, `#281c34`, `#e2d2bc`,
  `#d29a72`, `#dcbe8c` from `guttenbergovitz/guttenbergovitz-theme`) as the
  default theme across both the Admin workspace and the Zola documentation
  handbook.
- Three-button theme selector (**Royal** with Lucide Crown icon, **Dark** with
  Moon icon, and **Light** with Sun icon) replacing the two-state toggle in
  Admin UI and `docs-site/`.

## [0.39.0] - 2026-12-16

### Added

- **ADR 0081 (Accepted) — Frugal Cloud, Git/S3 Layers, and LLM-Native Workflows:**
  - **LLM-friendly canonical delivery (`seder-aze.62`):** `GET /llms.txt` and
    `GET /llms-full.txt` published indexes, deterministic ProseMirror-to-Markdown
    + YAML frontmatter projection via `Accept: text/markdown` or `?format=markdown`
    with `X-Seder-Revision` / `X-Seder-Content-Hash` headers, and MCP Resources
    (`seder://llms.txt`, `seder://content/{type}/{slug_or_id}` with `_meta`
    provenance).
  - **Canonical Git export/import & frugal flat-file boot (`seder-aze.63`):**
    `seder content export` / `import` (key-sorted YAML/JSON + optional `.md`
    views), frugal Git-only startup (`DATABASE_URL=:memory:` + `CONTENT_DIR`),
    and optional serialised one-way post-publish Git mirror (`GIT_MIRROR_DIR`,
    `GIT_MIRROR_MARKDOWN`, `GIT_AUTO_COMMIT`, `GIT_AUTO_PUSH`, `GIT_BRANCH`).
  - **S3-compatible durable media storage & Frugal Cloud guide (`seder-aze.64`):**
    pure-Rust AWS SigV4 client (`MEDIA_S3_*` for Cloudflare R2, Hetzner Object
    Storage, Backblaze B2, Tigris, MinIO, AWS S3) integrated into `MediaStore`
    with transparent local hydration for embedded Murklet, plus Litestream
    SQLite-to-R2 and flat-file deployment patterns in the Zola handbook.
  - **Optional BYOK AI editorial assistant (`seder-aze.65`):** opt-in
    **Settings → AI assistant** (`/admin/settings/ai` or `AI_*` env vars)
    supporting OpenAI-compatible/Ollama, Anthropic, and Google Gemini, plus a
    schema-aware **Draft with AI** modal in the record editor (`POST /admin/records/{type}/ai-draft`)
    that populates unsaved fields under full human review and `TypePolicy`
    enforcement.

## [0.38.0] - 2026-12-16

### Added

- CLI promotion for custom roles and field-level permission matrices
  (`seder-aze.58`):
  - `seder roles export [--format yaml|json] [--output <file>] [--include-system]`
    for deterministic, diff-friendly exports.
  - `seder roles import <file> [--dry-run]` to validate and upsert custom roles
    and permission rules into staging or production while protecting the
    built-in `admin` role.
- Live PostgreSQL `16` service container job (`postgres`) in
  `.github/workflows/ci.yml` running all 13 `crates/storage` PostgreSQL
  integration tests on every push and pull request (`seder-aze.60`).
- Proposed **ADR 0081** (*Frugal cloud architecture, optional Git/S3 layers,
  and LLM-native editorial workflows*) and tracked roadmap slices
  (`seder-aze.62`–`seder-aze.65`) covering `/llms.txt` & Markdown delivery,
  canonical Git export/import & frugal Git-only boot, S3-compatible media
  storage & Litestream guide, and an optional BYOK AI editorial assistant.

## [0.37.0] - 2026-12-16

### Added

- Non-destructive master crop box (`crop_x`, `crop_y`, `crop_w`, `crop_h` in
  `0.0..=1.0`) on the built-in `media` collection (ADR 0080):
  - `MediaStore::variant` caches cropped raster sources under
    `{MEDIA_PATH}/originals/_crops/` and remaps `(focal_x, focal_y)` into the
    cropped coordinate space before Murklet applies any preset; `purge` cleans
    cached crops on deletion.
  - Interactive **Focal point** / **Crop box** mode toggle and **Reset crop**
    control in the Admin Media editor with dimmed crop overlay.
  - Exposes `crop_x`, `crop_y`, `crop_w`, and `crop_h` in resolved `asset_json`
    payloads across REST and GraphQL.
- Built-in blurred **`lqip`** preset (`width = 32`, `fit = "scale-down"`,
  `quality = 40`, `blur = "4.0"`) in `DEFAULT_PRESETS`, exposing
  `/media/{id}/lqip.webp` and `variants.lqip` for smooth blur-in image loading.
- Expanded Zola handbook (`media-and-murklet.md`, `media-library.md`) with
  the full Murklet `[presets.<name>]` transform reference (`grayscale`, `blur`,
  `sharpen`, `dpr`, `bg`, `rotate`, `flip`, `invert`), CropBox workflow, and
  blur-in HTML/CSS example.

## [0.36.1] - 2026-12-16

### Added

- Exhaustive **Field types reference** (`docs-site/content/developer-guide/field-types.md`)
  documenting all 22 YAML field types, options, defaults, validation rules, and
  stored JSON shapes.
- **Architecture and stack** guide (`docs-site/content/getting-started/architecture.md`)
  explaining Seder's core architectural principles, four-crate workspace layout,
  and technology stack rationale.
- **Media and Murklet image processing** reference
  (`docs-site/content/developer-guide/media-and-murklet.md`) covering upload
  content sniffing, draft/published URLs, focal-point cropping, built-in presets
  (`thumb`, `card`, `large`), custom `MEDIA_PRESETS` TOML, and API `variants`.
- Prominent link to the live Zola documentation (`https://guttenbergovitz.github.io/seder/`)
  at the top of `README.md`.

### Changed

- Redesigned the documentation landing page (`docs-site/templates/index.html`)
  with the full navigation sidebar, a calmer informative introduction, and a
  structured "How Seder is organised" overview table.
- Expanded **Content modelling**, **Forms and SMTP mailer**, **Configuration**,
  **Localisation architecture**, and **Accounts, roles, and permissions** with
  complete option tables, YAML/REST examples, and practical custom-role recipes.

## [0.36.0] - 2026-12-16

### Added

- Stateless HMAC-SHA256 signed consumer draft-preview tokens and URL templates
  for decoupled frontends (ADR 0079, `seder-aze.59`):
  - `POST /api/v1/content/{type}/{id}/preview-token` (bearer-authenticated,
    `TypePolicy` `Action::Read` + `own` ownership checks) minting short-lived
    tokens (`PREVIEW_SECRET`, `PREVIEW_TTL_SECONDS`, default `900s`) and
    returning `{ token, expires_at, preview_api_url, consumer_url }`.
  - `GET /api/v1/preview/{token}` returning the resolved draft `RestRecord`
    JSON (including locale when present) with `Cache-Control: private, no-store`.
  - Per-content-type `preview_url` in `contenttypes.yaml` and global
    `PREVIEW_URL_TEMPLATE` fallback with percent-encoded `{token}`, `{type}`,
    `{id}`, `{slug}`, and `{locale}` placeholders.
  - Admin **Live preview ↗** button and `/admin/records/{id}/consumer-preview`
    redirect when a consumer preview URL is configured.
- Zola user and developer handbook (`docs-site/`) with GitHub Pages deployment
  workflow and updated REST & configuration documentation for signed previews.

### Fixed

- Updated `inline_drawers_upload_media_and_save_related_records` test to use
  `:memory:` instead of `sqlite::memory:` so `cargo test` does not create a
  stray `crates/api/sqlite::memory:` file.

## [0.35.0] - 2026-12-16

### Added

- Locale-aware full-text search indexing across SQLite FTS5 (`records_fts`)
  and PostgreSQL `tsvector` + GIN (`records_search`), indexing
  `record_translations` drafts and published snapshots automatically and on
  startup `reindex_search()` (`seder-aze.57`).
- Optional `locale` filter across `GET /api/v1/search`,
  `GET /api/v1/search/suggest`, GraphQL `searchDocuments`, and MCP
  `search_records`, returning localised titles, slugs, and `locale` metadata.
- Humanist welcome page on `GET /` styled with Seder's design tokens and
  shared UI primitives, showing live instance counts and direct links to
  Admin (`/admin/dashboard`), GraphQL Playground (`/graphql`), Design System
  (`/design-system`), and API endpoints.

### Changed

- Admin `⌘K` Command Palette now searches across all locales and links
  directly to `/admin/records/{id}/edit?locale={locale}` with locale metadata.

## [0.34.1] - 2026-12-16

### Added

- Expanded `/design-system` Foundations with live specimens for all 17 semantic
  colour tokens (light and dark), the full 10-step Major Third (`1.25`)
  typography scale, font family roles (`DM Serif Text`, `DM Sans`, `DM Mono`),
  and the spacing/rhythm ruler (`--space-1` through `--space-8`).
- Expanded `/design-system` with the complete 26-icon gallery plus stories for
  Keyboard shortcut (`.ui-kbd`), Read-only field (`.field-readonly`), Floating
  tooltip (`.ui-tooltip`), Editor section (`.editor-section`), Command palette
  dialog preview, Permission matrix (`.role-actions-grid`), and Directory &
  inbox layout.

### Changed

- Moved `.ui-tooltip` and `.role-actions-grid` / `.role-matrix-form` primitives
  from `admin.css` into the shared `components.css` library and opened
  Foundations by default in the catalogue sidebar.

### Fixed

- Resolved duplicate `#table` story ID in `/design-system` by renaming the
  table field atom story to `#table-field`.

## [0.34.0] - 2026-12-15

### Added

- Directus-inspired custom roles, record-level ownership conditions (`all` /
  `own` / `none`), and field-level permissions (`editable` / `readonly` /
  `hidden`) persisted in SQLite and PostgreSQL (`roles`, `role_permissions`,
  and `records.created_by`) (ADR 0078, `seder-21s`).
- Centralised policy evaluator (`crates/application/src/policy.rs`,
  `TypePolicy`) enforcing ownership scopes and field read/write restrictions
  consistently across Admin, REST (`/api/v1`), GraphQL, and MCP.
- **Settings → Roles & permissions** (`/admin/settings/roles`) admin UI built
  with shared UI library primitives: role directory, `Add custom role` drawer,
  and per-content-type permission matrix for action scopes and field rules.

### Changed

- **Settings → Users & access** (`/admin/settings/users`) now supports
  assigning any built-in or custom role to user accounts.

## [0.33.0] - 2026-12-15

### Added

- Configurable YAML forms (`forms:` in `contenttypes.yaml` and modular schema
  imports) reusing Seder's shared field definitions and server-side validator
  (ADR 0010, `seder-aze.56`).
- Persistent `form_submissions` storage across SQLite and PostgreSQL with
  read/unread status, filtering, deletion, and CSV export.
- Pure-Rust SMTP mailer (`crates/application/src/mailer.rs` via `lettre` with
  `tokio1-rustls-tls`) configured through `SMTP_*` environment variables, with
  MiniJinja `subject` and `reply_to` template interpolation, plus non-blocking
  webhook delivery (`webhook_url`).
- Public headless REST forms endpoints: `GET /api/v1/forms/{form_key}` and
  `POST /api/v1/forms/{form_key}/submissions` with per-IP rate limiting, silent
  honeypot handling, and RFC 9457 per-field validation errors.
- Admin Forms Inbox (`/admin/forms/{form_key}`) built with shared UI library
  primitives (summary stats, status filters, `.ui-table`, detail drawers,
  read/unread actions, CSV export) and integrated into `⌘K` search.

### Changed

- Collapsed desktop admin sidebar now shrinks into a `68px` icon rail showing
  the Seder mark, distinct section icons, and floating hover/focus tooltips
  (`.ui-tooltip`) instead of collapsing into a topbar `Menu` button.

## [0.32.0] - 2026-12-15

### Added

- Native full-text search and prefix autocomplete across SQLite (FTS5 with
  `unicode61 remove_diacritics 2`, BM25 ranking, snippets) and PostgreSQL
  (`tsvector` + GIN index, `ts_rank`, `ts_headline`) (ADR 0019, `seder-aze.55`).
- `searchable: true` field option on `text`, `textarea`, `richtext`, `slug`,
  `email`, and `url` fields, with structured `richtext` AST plain-text
  extraction (`crates/schema/src/search.rs`), enabled by default on `articles`
  in `contenttypes.yaml` and `seder init`.
- Automatic synchronous search index updates across draft/published lifecycles
  (`create`, `update`, `publish`, `unpublish`, `discard`, `delete`) plus
  startup `reindex_search()`.
- Public REST search and autocomplete endpoints:
  `GET /api/v1/search?q=...&type=...&limit=...` and
  `GET /api/v1/search/suggest?q=...&type=...&limit=8`.
- GraphQL `searchDocuments(query, type, limit, autocomplete)` query.

### Changed

- Upgraded Admin `⌘K` Command Palette (`/admin/search`) and MCP
  `search_records` to query the native full-text search index with prefix
  matching across `richtext` bodies and diacritics.

## [0.31.0] - 2026-12-15

### Added

- Native Streamable HTTP Model Context Protocol (MCP) server at `POST /mcp`
  (JSON-RPC 2.0, zero external SDK dependencies) authenticated via persisted
  personal API bearer tokens with RBAC, per-type permissions, and audit logging
  (ADR 0077, `seder-aze.54`).
- Live dry-run validation (`ContentService::validate_draft_dry_run` and MCP tool
  `validate_document`) validating schema rules, typed block variants, rich-text
  AST, image references, relation target existence, and slug uniqueness without
  mutating the database.
- MCP tools and resources for agentic layout builders: `list_content_types`,
  `describe_content_type`, `validate_document`, `search_records`, `get_record`,
  `preview_document`, `seder://schema`, `seder://schema/{type}`, plus optional
  draft-only `create_draft` and `update_draft` (never auto-publishes).
- **Settings → Agent access (MCP)** (`/admin/settings/mcp`) allowing
  Administrators to inspect the active policy, copy the `/mcp` endpoint, review
  exposed tools, and switch between `Read & validate only` (default),
  `Draft authoring`, and `Disabled` (with optional `MCP_MODE` environment lock).
- Integration tests in `crates/api/src/mcp.rs` and browser tests in
  `crates/api/frontend/tests/mcp.spec.js`.

## [0.30.0] - 2026-12-15

### Added

- Shared UI library primitives in `components.css`, `components.js`, `ui.rs`,
  and `/design-system`: `.ui-media-grid` / `ui::media_card`, `.ui-dropzone`,
  `.ui-filter-bar`, `ui::command_palette_dialog` (`#command-palette`), and
  `.ui-kbd` (`seder-aze.52`).
- Global Command Palette (`⌘K` / `Ctrl+K` and topbar `Search… ⌘K` button)
  backed by `GET /admin/search?q=...` searching readable records, content types,
  quick-create actions, and workspace pages.
- Configurable editor sections (`admin.section`, `admin.collapsible`,
  `admin.collapsed` on top-level fields) and content-type layout mode
  (`admin.layout: tabs | sections`) with automatic section expansion on native
  and server validation errors (`seder-aze.53`).
- Repository design-style skill at `.agents/skills/seder-design-style/SKILL.md`,
  referenced from `AGENTS.md`.
- Browser test coverage in `crates/api/frontend/tests/media-audit-cmdk.spec.js`.

### Changed

- Upgraded **Media library** (`/admin/media`) with a drag-and-drop upload zone,
  default thumbnail gallery grid with `Gallery grid` / `Table list` toggle, file
  type filter (`All files` / `Images` / `Documents`), status filter, search, and
  pagination.
- Upgraded **Audit log** (`/admin/settings/audit`) with summary metrics
  (`ui::stat_grid`), search and facet filters (`actor`, `action`, `type`), and
  pagination.
- Updated default `contenttypes.yaml` and `seder init` starter schema to use
  `admin.layout: tabs` and collapsible sections (`Metadata`, `Structured content`,
  `Related articles`, `Summary & URL`).

## [0.29.0] - 2026-12-15

### Added

- Dedicated **My account** view (`/admin/account`) available to every signed-in
  user (Administrator, Editor, Viewer) from the sidebar footer, separating
  personal profile summary, self-service password rotation (with current-password
  verification, revocation of other active sessions, and seamless cookie refresh),
  and personal API bearer tokens from administrator user management (`seder-aze.51`).
- New shared UI library primitives in `components.css`, `components.js`,
  `crates/api/src/admin/ui.rs`, and the `/design-system` catalogue:
  `ui::stat_grid`, `ui::identity`, `ui::setting_section`, `ui::secret_banner`
  (with one-click copy), `ui::notice`, and `.ui-radio-cards`.
- Browser test suite coverage in `crates/api/frontend/tests/account.spec.js`
  covering `/admin/account` token creation and `/admin/settings/users` drawers.

### Changed

- Redesigned **Users & access** (`/admin/settings/users`) as a clean
  administrator directory using `ui::stat_grid`, `ui::identity`, `ui-table`,
  and slide-over drawers (`ui::drawer`) for **Add user** and **Manage user**
  (with plain-English role radio cards and separated password reset).
- Reused `ui::stat_grid` on the admin dashboard for consistent workspace metrics.

## [0.28.0] - 2026-12-15

### Added

- Multi-pane second-level record navigation (`.nav-pane`) in the admin shell:
  collapsible, drag-resizable (`240px`–`440px`, persisted in `localStorage`),
  independently scrollable, with live debounced server-side search (`?q=`),
  publication status indicators, quick-create (`+`), and a sticky link to the
  full collection table (`seder-aze.50`).
- Collapsible and drag-resizable primary admin sidebar (wider `280px` default,
  `220px`–`420px` resize range, keyboard and double-click reset, persisted in
  `localStorage`).
- Fluid (`clamp(290px, 26%, 360px)`) and collapsible right-hand Publishing rail
  in the record editor with header and panel toggles persisted in `localStorage`.
- `task build:musl` task for explicit Linux musl cross-compilation.

### Changed

- Replaced the dashboard's repetitive collection-card grids with a calm editorial
  workbench featuring live summary metrics (`Total entries`, `Published`,
  `Drafts & changes`, `Scheduled`), non-overflowing `Needs attention` and
  `Recently updated` lists, a compact `Collections` and `Vocabularies` index
  with quick-create links, and a compact `Recent activity` feed.
- Upgraded shared UI library primitives in `components.css` (`.ui-table`,
  `.ui-table-scroll`, `.ui-details`, `.ui-box--flush`) and `ui::data_table`,
  migrating Revision history, Audit log, Users, API tokens, and the
  `/design-system` Data table specimen to the shared primitives.
- Changed `task build` in `Taskfile.yml` to build the native host release
  binary by default.

### Fixed

- Added explicit `command: ["cargo", "run", "--bin", "seder"]` in
  `docker/docker-compose.yml` so `task dev` and `task dev:force` work reliably
  even with cached dev images.
- Fixed unstyled Revision history and Audit log tables caused by a class-name
  typo (`records-table` instead of `ui-table`).

## [0.27.1] - 2026-12-15

### Fixed

- Updated `docker/Dockerfile.dev` to invoke `cargo run --bin seder` instead of
  the removed `api` binary target, restoring `task dev` and `task dev:force`.

## [0.27.0] - 2026-12-15

### Added

- Allowlisted Mastodon post embeds (`provider: "mastodon"`) configured via
  `MASTODON_INSTANCES`, recognising `/@user/<id>` and `/users/<user>/statuses/<id>`,
  fetching `/api/oembed` metadata and rendering escaped quotations alongside X
  and Bluesky (ADR 0076, `seder-aze.24.24`).
- Architectural decision ADR 0075 keeping structured `richtext` (ADR 0022) as
  the single canonical rich-text model while documenting `textarea` for raw
  Markdown workflows (`seder-aze.24.12`).

## [0.26.1] - 2026-12-15

### Changed

- Refined admin typography with a breakpoint-driven Major Third (`1.25`) modular
  scale in `rem` units, calmer `DM Serif Text 400` page titles (`2.25rem` / 36px),
  and lighter `DM Sans` (`400`–`500`) weights for `h2`, section titles, cards,
  `h3` and badges (`seder-aze.49`).
- Standardised spacing on a `1.5rem` (24px) typographic baseline vertical rhythm
  (`--rhythm`, `--space-1`..`--space-8`) across `admin.css`, `components.css`
  and `documentation/design-system/foundations.md`, and added global
  `@media (prefers-reduced-motion: reduce)` support.

## [0.26.0] - 2026-12-15

### Added

- Search, publication status filter (`All` / `Published` / `Changed` / `Draft`),
  sort order (`Recently updated`, `Oldest updated`, `Title A–Z`, `Title Z–A`),
  and pagination toolbar on `/admin/{type}` collection lists (`seder-aze.45`).
- Interactive Photon forward and reverse geocoding controls directly inside
  `location` editor fields, replacing inline style attributes across `editor.rs`
  and `fields.rs` with semantic design-system CSS classes in `admin.css`
  (`seder-aze.46`).
- Field-level localisation provenance badges (`Translated`, `Inherited from <locale>`,
  `Shared (<default>)`) and overlay editing banner in `fields`-mode non-default
  locale editors (`seder-aze.47`).
- Changed-field diff preview and restore confirmation on revision history rows,
  plus **Drafts & pending changes** and **Recent audit activity** overview
  panels on `/admin/dashboard` (`seder-aze.48`).

## [0.25.0] - 2026-12-15

### Added

- Geographic `type: location` field storing validated `lat`/`lng` coordinates,
  optional `label`, `address` and OpenStreetMap/Google Maps/Apple Maps
  `map_url`, with `localized: true` support and a privacy-first click-to-load
  `location` MiniJinja filter (ADR 0074, `seder-aze.24.22`).
- Keyless forward and reverse geocoding via Photon (`PHOTON_URL`, defaulting
  to `https://photon.komoot.io`) with a bounded 15-minute TTL cache, exposed
  at `GET /admin/location-geocode`.

## [0.24.0] - 2026-12-14

### Added

- Bounded `type: json` integration-data field (`shape: object | array | any`,
  `write: api | all`, `max_bytes`, `max_depth`, and `localized: true` support)
  enforcing write policy independently of `admin.hidden`/`admin.readonly`
  (ADR 0073, `seder-aze.24.11`).
- Read-only configuration-owned `constants` on content types, validated at
  registry load and exposed across REST (`constants`), GraphQL
  (`Document.constants`) and MiniJinja templates (`constants`) (ADR 0073).

## [0.23.0] - 2026-12-14

### Added

- Ordered YAML schema data migrations via `seder migrate [--dir <path>] [--dry-run]`
  (defaulting to `MIGRATIONS_DIR` or `./migrations`), recorded with SHA-256
  checksums in `schema_migrations` across SQLite and PostgreSQL (ADR 0016,
  `seder-aze.29`).
- Migration operations `rename_field`, `convert_field` (`text`, `integer`,
  `number`, `boolean`, `string_list`, `single_string`) and `toggle_localized`
  rewriting drafts, published snapshots and translation overlays consistently,
  followed by ADR 0055 startup verification.

## [0.22.0] - 2026-12-14

### Added

- Standalone `seder` CLI binary (`--version`, `--help`, `seder init [dir] [--force]`,
  `seder schema-plan`, `seder reset-admin <username>`) with embedded admin
  assets and no required frontend build tooling (`seder-aze.10`).
- Starter project scaffolding (`seder init`) generating a validated
  `contenttypes.yaml` (collections, taxonomy, singleton, localisation),
  `.env.example`, `README.md` and `data/media/` directories.
- GitHub Actions release workflow (`.github/workflows/release.yml`) building
  direct `seder` release binaries and `SHA256SUMS` on `v*` tags for Linux
  x86_64 and macOS (ARM64 and x86_64).
- Expanded deployment guide with `seder init` quick start, SQLite/PostgreSQL/
  media backup & restore procedures, and safe upgrade/rollback steps.

## [0.21.0] - 2026-12-14

### Added

- Revision history and non-destructive restore in the admin record editor and
  REST API (`GET /api/v1/content/{type}/{id}/revisions`,
  `POST /api/v1/content/{type}/{id}/revisions/{revision}/restore`) (ADRs 0009
  and 0072).
- Optimistic concurrency control returning `ETag: "<revision>"` on REST reads,
  enforcing `If-Match` / `expected_revision` (and admin `__expected_revision`)
  inside storage transactions with `409 Conflict` on stale saves (ADR 0072).
- Per-content-type `permissions` overrides in schema YAML (`create`, `read`,
  `update`, `delete`, `publish` role lists) validated on startup and enforced
  across REST and admin handlers (ADR 0072).
- Persisted `audit_events` log in SQLite and PostgreSQL with administrator
  views at `/admin/settings/audit` and `GET /api/v1/audit` (ADR 0072).

## [0.20.0] - 2026-12-14

### Added

- Instance locale configuration (`locales: { default, supported, fallbacks }`)
  and per-content-type localisation policies (`shared`, `fields` overlay mode
  and `document` edition mode) with independent editorial (`fallback`) and
  public (`public_fallback`) fallback chains (ADRs 0008, 0013 and 0037).
- `record_translations` table in SQLite and PostgreSQL storing non-default
  locale overlays and complete editions with independent publication state,
  inbound reference checks and cascade delete.
- Locale-aware resolution, translation completeness tracking, canonical/
  `hreflang` `alternates`, REST translation endpoints under `/api/v1`,
  GraphQL locale arguments and translation mutations, and an admin editor
  locale switcher bar.

## [0.19.0] - 2026-12-14

### Added

- `ENABLE_PUBLIC_HTML` environment variable (default `1`) allowing headless
  deployments to disable the legacy public HTML route (`GET /{type}/{id}`)
  while keeping `/admin`, `/graphql`, `/api/v1` and `/media` active
  (ADR 0071).

### Deprecated

- Legacy public HTML routes (`GET /{type}/{id}`) and `TEMPLATE_PATH` are
  deprecated in favour of `/api/v1` and `/graphql`; `GET /{type}/{id}` now
  emits `Deprecation: true` and `Link: </api/v1>; rel="successor-version"`
  response headers (ADR 0071).

## [0.18.0] - 2026-12-14

### Added

- Slug uniqueness per `(type, field, locale)` across drafts and published
  snapshots, with automatic numeric disambiguation (`-2`, `-3`, …) for
  generated slugs and validation errors on explicit duplicates (ADR 0070).
- Published slug lookup in GraphQL (`getDocumentBySlug(type, slug, locale)`)
  and REST (`GET /api/v1/content/{type}/by-slug/{slug}?locale=...`) while
  preserving existing ID-based reads.

## [0.17.0] - 2026-12-14

### Added

- REST content delivery API under `/api/v1` (ADR 0069), sharing querying,
  validation, role authorisation and publication visibility with GraphQL
  and the admin:
  - Public published reads: `GET /api/v1/content/{type}` (with `limit`,
    `offset`, `locale`, `sort`, `references_id`, `filter` and typed
    `predicates`), `GET /api/v1/content/{type}/{id}` and
    `GET /api/v1/singletons/{type}`.
  - Authenticated draft reads (`?draft=true`) and write endpoints
    (`POST`, `PUT`, `POST /publish`, `POST /unpublish`, `DELETE`) using
    persisted user API bearer tokens (ADR 0066) and ADR 0017 roles.
  - RFC 9457 Problem Details (`application/problem+json`) error responses
    with structured validation field errors.
- Reference documentation in `documentation/reference/rest-api.md`.

## [0.16.0] - 2026-12-14

### Added

- Persisted admin accounts, roles (`admin`, `editor`, `viewer`), revocable
  database sessions and personal API bearer tokens in SQLite and PostgreSQL
  (ADR 0066).
- Account and personal API token management under `/admin/settings/users`,
  including password resets and transactional protection against disabling
  or demoting the last active administrator.
- Explicit operator recovery command:
  `RECOVERY_PASSWORD=... api reset-admin <username>`.
- Role-based authorisation across admin routes and GraphQL mutations using
  ADR 0017's action model (`create`, `read`, `update`, `delete`, `publish`).

### Changed

- `ADMIN_USERNAME` and `ADMIN_PASSWORD` now bootstrap the initial
  administrator on an empty user store only; once an account exists, they
  no longer act as a parallel login or overwrite stored credentials.
- Browser sessions now persist across restarts and are revoked immediately
  on logout, password reset or account deactivation.

## [0.15.0] - 2026-12-14

### Added

- Fieldable vocabularies (`taxonomies`) in the admin and GraphQL, with
  optional parent hierarchy (`hierarchical: true`) and transactional cycle
  prevention across draft, published and scheduled revisions (ADR 0060).
- Taxonomy assignment fields derived from a type's `taxonomies` list using
  the shared relation picker, revision storage and GraphQL contract
  (ADR 0061).
- Filtered editorial record choices on `relation` fields, enforced in the
  admin combobox, datalists and shared write/publication paths (ADR 0062).
- Typed public GraphQL list queries with scalar equality, list-membership
  predicates, deterministic ordering, locale-aware pagination and inverse
  reference lookup (ADRs 0058 and 0059).
- Modular YAML schema imports and an opt-in development schema editor in
  Settings with in-process reload (ADRs 0063 and 0064).
- Singleton records edited directly under Settings and queried through
  GraphQL `getSingleton` (ADR 0065), plus collapsible layered admin
  navigation.
- Shared admin UI primitives in `admin::ui` (`action`, `icon_action`,
  `labelled_field`, `FieldFeedback`, `badge`, `alert`, `dialog`, `drawer`
  and `data_table`) with inline server validation feedback across top-level,
  SEO and nested collection/block fields.
- Inline media upload and library picker drawer for `image`, `file` and
  rich-text image insertion without leaving the host record, backed by JSON
  upload responses on `POST /admin/media/upload` (ADR 0067).
- Slide-over drawer for creating and quick-editing related records,
  vocabulary terms and reusable components inline from reference pickers
  without discarding unsaved host edits (ADR 0068).

### Changed

- Adopted headless content delivery through GraphQL and REST as the product
  direction; consuming applications own public presentation while the
  built-in theme serves the admin (ADR 0057).
- Split `crates/api/src/admin.rs` into focused `assets`, `editor`, `fields`
  and `forms` submodules.

## [0.14.1] - 2026-12-14

### Added

- A configuration reference listing every setting, a deployment guide for
  Docker and plain binaries, and README sections on defining content and
  using the API. `.env.example` now lists every setting.

### Changed

- Seder is dual licensed under the MIT Licence or the Apache License 2.0,
  at your option.
- Architecture and reference documents no longer describe media,
  scheduling and schema change checks as planned.

## [0.14.0] - 2026-12-14

### Added

- A `video` field for YouTube, Vimeo and Dailymotion. Pasting a link in
  the admin looks up the title, author and thumbnail through oEmbed and
  shows a preview card with a caption; API writes may send a bare link.
  Provider HTML is never stored, and the default theme renders a thumbnail
  link that loads a privacy-enhanced player on click (ADR 0056).
- Rich text embeds of videos, X and Bluesky posts, and Google Maps and
  OpenStreetMap links. Posts render as quotations with their text and
  author, without the provider's script; videos and maps load on click.
- The admin looks links up through `/admin/video-lookup` and
  `/admin/embed-lookup`; Seder now makes outbound HTTPS requests to the
  YouTube, Vimeo, Dailymotion, X and Bluesky oEmbed endpoints.

### Upgrade notes

- Allow outbound HTTPS from the server to those endpoints for metadata
  lookups; without it, links are still saved, without titles and
  thumbnails.
- The default theme includes a small script that loads players and maps on
  click; custom themes should add their own or link to the video.

### Known limitations

- Mastodon posts and shortened `maps.app.goo.gl` links are not supported.
- Lookup endpoints have no rate limit beyond admin authentication.
- Video and post metadata refreshes only when the link is pasted again.

## [0.13.0] - 2026-12-14

### Added

- Tables in rich text: header rows and columns, captions, and text, link and
  image cells, edited from a table bar in the admin and rendered as
  accessible HTML. Cells can be merged across rows and columns with the
  editor's Merge cells and Split cell commands (ADR 0053).
- GraphQL `tableGrid` expands a table into a rectangular grid of source
  cell positions.
- A `table` field storing one table on the same model, with `cells`,
  `header`, `max_rows`, `max_columns` and `caption` options. The admin
  reuses the table editor, writes enforce the options, and the default
  theme renders every table field (ADR 0053).
- `admin: {display: table}` edits a collection of single-value fields as
  grid rows with the same controls and stored value, falling back to cards
  in narrow editors.

- Field `admin` metadata for `label`, `help`, `hidden` and `readonly`.
  The editor shows custom labels and accessible help in top-level and
  nested fields, does not show hidden fields, shows read-only values as
  text, and keeps both when saving (ADR 0054).

- Schema change checks: the stored schema is a normalised registry, so
  comments and formatting no longer block starts. A changed schema is
  compared field by field and every current document and published snapshot
  is validated; compatible changes start without acknowledgement, removed
  fields with values need `ACCEPT_SCHEMA_CHANGE=1`, and invalid content
  refuses the start. `task schema:plan` prints the report without writing
  (ADR 0055).

### Fixed

- Concurrent first connections to a fresh PostgreSQL database no longer fail
  while creating the schema; initialisation takes an advisory lock.

### Changed

- The default theme renders every `table` field of a record.
- `ACCEPT_SCHEMA_CHANGE=1` now only acknowledges removed fields or types
  that still hold values; it no longer accepts content that fails
  validation.

### Upgrade notes

- The first start replaces the stored raw-YAML schema hash with the
  normalised one when `contenttypes.yaml` is unchanged. Start once before
  changing the schema so that later changes can be compared field by field.
- Run `task schema:plan` before starting with a changed schema.
- The PostgreSQL integration suite no longer needs `--test-threads=1`.

### Known limitations

- Renaming a field appears as a removal and an addition; migration files
  are planned in `seder-aze.29`.
- A start after a schema change reads every stored record once.
- Hidden and read-only fields are editor presentation, not access control.

## [0.12.0] - 2026-12-13

### Added

- A media library: upload JPEG, PNG, GIF, WebP, AVIF, SVG or PDF files in
  the admin, describe them with a title, alt text and a focal point, and
  reference them with `type: relation, to: media`. Published originals are
  served at `/media/{id}/original.{ext}` and GraphQL exposes `mediaUrl`
  (ADR 0049).
- `MEDIA_PATH` and `MEDIA_MAX_BYTES` configure media storage.
- `file` and `image` fields for single media items or ordered, bounded
  lists. Image fields accept only images and search images only, pickers
  show thumbnails, GraphQL documents expose resolved `assets`, and the
  default theme renders the cover image and gallery with alternative text
  (ADR 0050).
- Images from the media library in rich text, with per-use alternative text
  and captions. Documents store media IDs, references follow the deletion
  rules, and rendering omits unpublished media (ADR 0051).
- Image variants through embedded Murklet 0.10.0: `/media/{id}/{preset}.{ext}`
  crops at the media item's focal point in WebP, JPEG or PNG, with the
  default presets `thumb`, `card` and `large` or a `MEDIA_PRESETS` file.
  GraphQL and themes receive `variants`, the default theme and rich text use
  `large`, library thumbnails use `thumb`, and deleting media purges its
  variants (ADR 0052).

### Changed

- The record type key `media` is reserved for the built-in media library.
- The example article type has a `cover_image` image and a `gallery`.

### Upgrade notes

- A project schema that declares a `media` type no longer loads; rename it.
- Uploads and image variants live under `MEDIA_PATH` (default
  `./data/media`); back it up with the database.
- Acknowledge the changed example schema with `task dev:force`.
- Seder now builds Murklet's image stack; the first build takes longer.

### Known limitations

- Media are stored on the local filesystem; replacing an uploaded file is
  not supported.
- Public originals and variants are cached for an hour, so unpublishing can
  take that long to reach clients.
- Image-only picker search filters after a 50-record scan.

## [0.11.0] - 2026-12-13

### Added

- Define named editor tabs and sidebar fields in the content type schema.
  All groups save together, and validation selects the tab containing the
  first error.
- Resolve scalar field fallbacks at read time. The editor shows inherited
  values, and GraphQL reports which values were derived and applies filters
  and sorting to them.
- Enable the SEO preset per record type. The editor previews titles,
  descriptions and canonical links while typing. The default theme and
  GraphQL use resolved search and social metadata.
- Schedule publication and expiry from the Publishing panel. A schedule pins
  the saved revision, so later drafts do not go live with it. The server
  applies due actions at startup and every five seconds, records failed
  publications for the editor, and the record list marks scheduled and
  failed records. Authorised GraphQL clients can read
  `publicationSchedule` (ADR 0047).

### Changed

- Open the formatted API response and the rendered draft page from one
  Preview action. Use shared admin components for Publishing, retain the
  saved status while editing, and group lifecycle actions under Manage
  publication.

### Fixed

- Publish the validated draft revision and report a conflict if another
  write replaced it. Discarding changes keeps the existing public revision.
- Initialise rich-text editors in new collection entries and blocks, and
  render structured rich text in the default theme and draft preview.
- Invalidate stale reference search results as the query changes and show
  search failures in the picker.

### Upgrade notes

- Storage adds schedule columns and indexes on start; existing records have
  no schedule.
- Acknowledge the changed example schema with `task dev:force`.
- Schedules are applied by the API process; run one process per database
  or accept that several processes poll the same deadlines safely.

### Known limitations

- Schedule times are entered and shown in UTC only.
- A due action can take up to one polling interval, five seconds, plus
  processing time.

## [0.10.0] - 2026-12-13

### Added

- `richtext` fields that store a validated ProseMirror JSON document with
  paragraphs, headings, lists, quotations, line breaks and bold, italic or
  link marks. The admin offers a toolbar editor with keyboard shortcuts and
  block moves, and the APIs return the JSON tree (ADR 0041).
- Record labels: a record type's `label` names a field or a `{field}`
  pattern, used wherever editors choose a record (ADR 0042).
- Reference search: relation fields and component block references find
  drafts by label instead of by ID, and show the chosen record's label.
- An API response dialog in the editor that shows the saved draft as
  GraphQL `getDocument` returns it, as a foldable, copyable JSON tree.
- A Generate button beside slugs with a source field.
- A status-aware Publishing panel: Publish now or Publish changes, Save
  draft, Discard changes and Unpublish, publication times, an unsaved
  changes indicator and leave warning, Ctrl or Cmd+S and Ctrl or Cmd+Enter,
  and confirmation notices. The record list shows each record's status
  (ADR 0043).
- GraphQL `firstPublishedAt` and `lastPublishedAt` in RFC 3339.
- Catalogue examples for rich text, the JSON viewer and the Publishing
  panel.

### Changed

- Publishing from the editor saves the form first, so unsaved changes are
  never discarded by publishing.
- The example article type adds a rich text `body`, the example CTA has a
  label pattern, and the example `published` boolean is removed in favour
  of the system publication state.
- Collection, multiple-select and block fieldsets use the field spacing.
- Admin asset URLs are versioned so browsers load updated scripts and
  styles.

### Fixed

- Clicking inside a rich text field no longer activates a toolbar button.

### Upgrade notes

- Storage adds publication time columns on start. Published records get the
  save time of their published revision, which approximates the original
  publication time.
- Acknowledge the changed example schema with `task dev:force`.
- Rebuild the rich text bundle with `task admin-assets` only when changing
  `crates/api/frontend/`; ordinary builds use the committed bundle.

### Known limitations

- Reference search scans at most 10,000 drafts per request in memory.
- `createdAt` and `updatedAt` remain Unix-second strings.
- Field placement, derived defaults and the SEO preset are proposed in
  ADRs 0044 and 0045; scheduling is planned in `seder-aze.24.17`.

## [0.9.0] - 2026-12-13

### Added

- Repeatable `collection` fields with bounded, ordered entries. Editors can
  add, remove and reorder items, and validation identifies individual items
  in error paths.
- Typed `block` fields for ordered text, quotation and other inline
  variants. Editors can move entries without losing the variant's data.
- Reusable components with independent editing and publication. The example
  CTA can be inserted alongside inline blocks and shared across pages.
- Record suggestions for single-reference fields in the admin. Schema loading
  reports any relation whose target type is undeclared.
- Ordered multiple-reference editing with record suggestions, including in
  nested collection entries and typed blocks.
- `textarea` fields for multiline text and `select` fields with ordered
  choices.
- Opt-in multiple selection with ordered option keys, a choice limit and
  editable ordering in the admin. When acknowledging schema drift, Seder
  checks the shape of stored select values in drafts and published snapshots.
- Publishing fields for slugs, dates, datetimes and numbers. Slugs can be
  generated from a declared text field, overridden or regenerated.
  Datetimes use UTC, and numbers accept integers and fractions.
- Validated `email` and `url` fields in the YAML schema, admin and GraphQL.
  Addresses retain their original spelling and support internationalised domains.
- A responsive admin layout with light and dark themes, self-hosted fonts
  and icons, and a documented design system.
- An opt-in development component catalogue at `/design-system`. It includes
  47 searchable examples, variant controls, light and dark previews, and
  copyable HTML. The local Compose app enables the route.
- `task dev:force` to acknowledge an intentional schema change against the
  local development database.

### Changed

- GraphQL deletion rejects records still referenced by another record's
  current document or published snapshot and identifies the referring field.
- The example article schema demonstrates the new fields and shared CTA.
- Seder checks field configuration at startup and reports invalid
  definitions with their field paths.
- Admin forms and catalogue examples share field rendering, styles and
  collection controls. Adding, removing and moving collection items
  preserves a useful keyboard focus target.
- The Compose app includes a development login and, along with PostgreSQL,
  publishes its port on the host loopback address.

### Fixed

- PostgreSQL can create the first revision of a new record.

### Upgrade notes

- Review YAML changes before adopting the new example on an existing
  database. For local Compose, acknowledge the changed schema with
  `task dev:force` as described in the development guide.
- Correct undeclared relation targets before startup. When changing a select
  between single and multiple values, migrate incompatible values in current
  documents and published snapshots before acknowledging the schema.

## [0.8.0] - 2026-12-12

### Added

- A shared application crate for validated content operations and rendering.
- A server-rendered, registry-driven article editor with authenticated
  sessions, CSRF checks, draft creation, preview and publication.
- SQLite and PostgreSQL revision snapshots with published-version reads;
  editing a published record leaves its public snapshot available.
- Public article rendering with MiniJinja HTML autoescaping.
- Optional bearer-token protection for GraphQL mutations. Set
  `GRAPHQL_ADMIN_TOKEN` to enable mutations; without it, GraphQL writes are
  disabled.
- Accepted architecture records for application services, rendered sites,
  and the initial authentication and lifecycle boundary.

### Changed

- The workspace version is now `0.8.0`.
- GraphQL, admin forms and public rendering use the shared application
  services for content validation and persistence.
- Records created through the editorial interface begin as drafts. Existing
  GraphQL create/update mutations retain immediate publication by default for
  compatibility; callers can pass `publish: false` to save a draft.
- Existing SQLite records are migrated to an initial published snapshot.
- Project status, architecture, reference and workflow documentation now
  distinguish the implemented Slice 1 scope from planned work.

### Security and operational notes

- Configure both `ADMIN_USERNAME` and `ADMIN_PASSWORD` to enable the admin
  login. There is no default account. Password hashes use Argon2id.
- Admin sessions are held in memory and expire after seven days; restarting
  the process invalidates them. Full persisted user management and roles are
  not part of this release.
- `COOKIE_SECURE` defaults to enabled. Set it to `0` only for local plain
  HTTP development.
- The public renderer currently exposes `/articles/{id}` and the default
  record template. Theme discovery, template inheritance and configurable
  routing are planned work.
- PostgreSQL adapter tests were not run against a configured test database
  for this release.

[Unreleased]: https://github.com/guttenbergovitz/seder/compare/v0.52.0...HEAD
[0.52.0]: https://github.com/guttenbergovitz/seder/compare/v0.51.0...v0.52.0
[0.51.0]: https://github.com/guttenbergovitz/seder/compare/v0.50.0...v0.51.0
[0.50.0]: https://github.com/guttenbergovitz/seder/compare/v0.49.0...v0.50.0
[0.47.0]: https://github.com/guttenbergovitz/seder/compare/v0.46.0...v0.47.0
[0.46.0]: https://github.com/guttenbergovitz/seder/compare/v0.45.0...v0.46.0
[0.45.0]: https://github.com/guttenbergovitz/seder/compare/v0.44.0...v0.45.0
[0.44.0]: https://github.com/guttenbergovitz/seder/compare/v0.43.1...v0.44.0
[0.14.1]: https://github.com/guttenbergovitz/seder/compare/v0.14.0...v0.14.1
[0.14.0]: https://github.com/guttenbergovitz/seder/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/guttenbergovitz/seder/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/guttenbergovitz/seder/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/guttenbergovitz/seder/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/guttenbergovitz/seder/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/guttenbergovitz/seder/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/guttenbergovitz/seder/compare/v0.7.0...v0.8.0
