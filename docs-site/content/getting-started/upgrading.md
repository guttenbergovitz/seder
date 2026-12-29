+++
title = "Upgrading and migrations"
description = "How to upgrade Seder safely: the checks on start, how schema changes are classified, the ACCEPT_SCHEMA_CHANGE rule, and how to write and run data migrations."
weight = 6
+++

Upgrading Seder is three steps: take a backup, check the schema, then start the new
version. Seder checks the schema on every start, so a change that would lose or corrupt
data stops the server before it serves a single request.

## Procedure

1. **Back up.** For SQLite, run `seder backup ./backups/before-upgrade.db`. It is safe
   while the server runs. For PostgreSQL, take a database dump with your usual tools.
2. **Read the changelog.** The release notes list breaking changes, new settings and
   removed variables. See the [changelog](https://github.com/guttenbergovitz/seder/blob/main/CHANGELOG.md).
3. **Check the schema against the data.**

   ```sh
   seder schema-plan
   ```

   It reports what startup would do, and writes nothing.
4. **Apply data migrations**, if the release or your own change needs them. See
   [Data migrations](#data-migrations).
5. **Verify store integrity** (read-only):

   ```sh
   seder verify
   ```

   Confirms records, translations, slug claims, relations, media references and search
   rows match `SCHEMA_PATH` before serving traffic.
6. **Start the new version.** Watch the first lines of output. A refused start prints
   the reason and exits.

## What startup checks

On every start, Seder compares `SCHEMA_PATH` with the schema it stored last time, and
with the content in the database. The outcome is one of four:

| Outcome | What it means | Startup |
| --- | --- | --- |
| Unchanged | The schema matches. | Starts. |
| Accepted | Only compatible changes: new optional fields or types, labels, layout, help text. | Starts, and prints a report of the changes. |
| Needs acknowledgement | A field or type that holds values has been removed; a record type moved between collection, singleton, taxonomy and component; a locale was removed or the default locale changed; or a form changed. Removed values stay in storage but are no longer editable. | Stops, unless `ACCEPT_SCHEMA_CHANGE=1` is set. |
| Refused | Stored values do not fit the new rules, for example a field became required and some records are blank. | Stops. `ACCEPT_SCHEMA_CHANGE` does not override this. |

A first start, or a schema recorded before the current checking rules, is recorded
without a comparison.

```sh
ACCEPT_SCHEMA_CHANGE=1 seder
```

Use `ACCEPT_SCHEMA_CHANGE=1` only once you have decided to keep the removed values in
storage. Remove the variable afterwards. Seder records the new schema on successful start,
so the next start compares against it.

## Data migrations

A data migration changes stored values, which a schema change cannot do on its own. Use
one to rename a field, change the type of a field's values, or toggle localisation.

Migration files are YAML. Each file has a `description` and an ordered list of
`operations`. Each operation has an `op`:

```yaml
# migrations/0002-rename-subtitle.yaml
description: Rename subtitle to standfirst on articles
operations:
  - op: rename_field
    record_type: articles
    from: subtitle
    to: standfirst

  - op: convert_field
    record_type: articles
    field: rank
    to: integer
```

| Operation | Keys | Effect |
| --- | --- | --- |
| `rename_field` | `record_type`, `from`, `to` | Moves the stored value across drafts, published snapshots and translations. A renamed slug field takes its former slugs along. |
| `convert_field` | `record_type`, `field`, `to` | Converts stored values to `text`, `integer`, `number`, `boolean`, `string_list` or `single_string`. A value that cannot be converted stops the migration. |
| `toggle_localized` | `record_type`, `field`, `localized`, optional `prefer_locale` | Changes localisation for a field. When disabling it, `prefer_locale` chooses the locale copied into the base value if that is empty. |

Unknown keys are rejected. Files run in filename order, so prefix them with a number.

Run a migration first without writing to inspect its lossless/destructive classification:

```sh
seder migrate --dir ./migrations --dry-run
seder migrate --dir ./migrations --backup ./backups/before-migrate.db
seder verify
```

- **History and checksums:** applied migration files must remain in the directory and
  new files must sort after the last applied ID. Reformatting YAML comments or key order
  does not invalidate the canonical checksum.
- **Exclusive lock:** only one `seder migrate` apply run may execute against a database
  at a time; a concurrent run fails immediately with a lock error.
- **SQLite vs PostgreSQL backups:** `--backup <path>` writes a verified SQLite snapshot
  before applying. On PostgreSQL, take a `pg_dump` or storage snapshot before migrating.
- **Immediate consistency:** `seder migrate` bumps each touched record's revision once,
  updates `slug_claims` atomically in the migration transaction, and refreshes the live
  search index so `seder verify` passes right away.

## Upgrading to 0.66.0

Minor release. No action is needed. The first start adds two columns to the table `api_tokens`.

- **API tokens:** existing tokens keep working with all rights of their owner and without an expiry.
  Replace them when it suits you: create a token with only the rights the program needs, switch the
  program over, then revoke the old one. **Settings → Users & access** shows which tokens exist. See
  [Personal API tokens](@/user-guide/accounts-and-roles.md#personal-api-tokens).
- **Going back:** an earlier release starts on the same database. It refuses tokens that have a limit
  or an expiry, because it could not enforce them. They work again after the next upgrade.

## Upgrading to 0.65.0

Minor release. No action is needed. The first start adds one table, `former_slugs`, to the database.

- **Former slugs:** a published slug that changes keeps leading to its record. Reading by the old
  slug answers `307` with the present address, where it answered `404` before. Changes made before
  the upgrade are not known. See [Former slugs](@/developer-guide/rest-api.md#former-slugs).
- **Clients that do not follow redirects:** `fetch`, browsers and most libraries do. `curl` needs
  `-L`.
- **GraphQL:** `getDocumentBySlug` returns the record for a former slug, where it returned `null`
  before. If your site needs the difference, compare the slug.
- **Going back:** an earlier release starts on the same database and ignores the new table.

## Upgrading to 0.64.0

Minor release. No action is needed, and the database does not change.

- **Navigation menus:** the new field type `menu` holds a
  [navigation menu](@/developer-guide/navigation-menus.md). To go back to an earlier release,
  remove the field from the schema first, because earlier releases refuse it.
- **External sources:** `auth` accepts `type: oauth2`. See
  [External sources](@/developer-guide/external-sources.md). Earlier releases refuse it too.
- **GraphQL `getLocalizedDocument`:** it now returns translations published in the admin or over
  REST. Before, it returned the default language for them. A frontend that worked around this can
  drop the workaround.

## Upgrading to 0.63.0

Minor release. The server behaves as before, and the database does not change.

- **Macs with an Intel processor:** there is no `x86_64-apple-darwin` archive any more. Use the
  [container image](@/getting-started/install.md#container-image) or build from source.
- **Debian 12:** the Linux archives of 0.62.0 and some earlier releases did not start there,
  because they needed glibc 2.39. They now need glibc 2.36 or later.

## Upgrading to 0.62.0

Minor release. No action is needed, and the database does not change.

- **Record cards in rich text:** a `richtext` field with the new option `records` accepts
  [cards of other records](@/developer-guide/rich-text-and-embeds.md#record-cards). Make sure
  that your frontend handles the `record` node before you set it. To go back to an earlier
  release, remove `records` from the schema and the cards from the content first, because
  earlier releases refuse both.
- **Images in Markdown:** Markdown responses, the `llms` output and `seder pull` now include the
  published images of rich text. `seder pull` does not fetch unchanged records again, so delete
  its state file once to add the images to existing pages.

## Upgrading to 0.61.0

Minor release. No action is needed, and nothing contacts another system unless you declare it.

- **External sources:** a new optional `sources` section copies the items of a JSON API into a
  collection. See [External sources](@/developer-guide/external-sources.md). The server adds two
  tables on its first start. To go back to an earlier release, remove the `sources` section first,
  because earlier releases refuse it.
- **SQLite:** finding a record by its slug now uses the index, so large collections save and read
  faster.
- **Admin:** "New" no longer appears in a collection's list for roles that may not create records.

## Upgrading to 0.60.1

Patch release with no configuration or schema changes; no action is needed.

- **Faster start-up:** the server now answers requests while it rebuilds the search index in the
  background. Before, a large site could take minutes to become reachable.
- **SQLite search index:** it is recreated once after the upgrade. Until the rebuild ends, search
  returns incomplete results. The log reports `Search index rebuilt` when it is done. Going back
  to an earlier release needs no steps; the index is recreated again when you upgrade.
- **GraphQL `getLocalizedDocument`:** a linked translation past the first 50 published records of
  a type is now returned instead of the base record.

## Upgrading to 0.60.0

Minor release with no configuration, schema or database changes; no action is needed.

- **Totals in content lists:** `?total=true` adds `meta.total` to a REST list, and GraphQL
  `listDocumentsPage` has a `total` field, see
  [REST API](@/developer-guide/rest-api.md). Responses are unchanged unless you ask for it.

## Upgrading to 0.59.0

Minor release with no configuration or database changes. Existing content types and content
work as before; no action is needed.

- **Dates for events:** content types can now use range predicates, `not_before`, date
  `precision` and a `timezone` on date-time fields, see
  [Field types](@/developer-guide/field-types.md#date). Adding `not_before` or changing
  `precision` is checked against stored records at start, and is refused while one breaks it.
- **Rolling back:** an older release does not know these schema options and refuses a
  `contenttypes.yaml` that uses them. Remove them before you go back.
- **New downloads:** releases now also carry a Linux ARM64 archive and publish a container
  image to `ghcr.io/guttenbergovitz/seder`.

## Upgrading to 0.58.0

Minor release with no configuration, schema or database changes. Editors can now replace the
file of a media record. Before upgrading, note:

- **Originals changed outside Seder:** an original on local disk is served only while its
  content matches the checksum recorded at upload. If you optimise or edit files in the media
  directory, restore them from a backup, or upload the changed file through **Replace file**
  after upgrading.
- **Rolling back:** an older release serves the originally uploaded file for a record whose
  file has been replaced.

## Upgrading to 0.57.4

Patch release with no configuration, schema, database or API changes. Public lists of
localised content types are much faster in the default locale, and `fields` types also in
other locales when filters and sort use no localised field. Query results are unchanged;
no action is needed.

## Upgrading to 0.57.3

Patch release with no configuration, schema, database or API changes. It updates
dependencies, including the cryptography libraries. Stored TOTP secrets, sessions, API
tokens and the recorded schema digest keep working; no action is needed.

## Upgrading to 0.57.2

Patch release with no configuration, schema or API changes:

- **Large content types:** reading a whole type (localised public lists, `llms.txt`, admin
  record lists, search reindex, startup checks) no longer grows quadratically with the number
  of records.
- **Index change on first start:** `seder` replaces the `idx_records_type` index with
  `idx_records_type_id` on `records(type, id)`. On a large PostgreSQL table, writes to
  `records` wait until the new index is built.
- Version 0.57.1 was never published as a release; its changes are part of this one.

## Upgrading to 0.57.0

Minor release adding native incremental static site generator integrations (ADR 0097)
with zero breaking changes:

- **`seder pull` for Zola and Hugo:** run `seder pull --url <url> --target zola|hugo --out ./content`
  in CI or locally to pull only changed records (plus dependent records via manifest
  `references`) with `304 Not Modified` short-circuiting and tracked-only cleanup.
- **Astro 5+ Content Layer loader:** use `@seder-cms/astro-loader` in
  `integrations/astro/` for zero-dependency, strict TypeScript incremental collection
  loading paired with `seder codegen ts`.

## Upgrading to 0.56.0

Minor release strengthening HTTP and API specification compliance without breaking
existing clients:

- **RFC 8288 `Link` headers:** paginated REST responses (`GET /api/v1/content/{type}`,
  `GET /api/v1/search`, `GET /api/v1/audit`) now emit additive `Link` headers
  (`rel="first"`, `rel="prev"`, `rel="next"`) when multiple pages exist, and
  `GET /api/v1/manifest` emits `Link: </api/v1/schema.json>; rel="describedby"; type="application/schema+json"`.
- **OpenAPI 3.1.0 & codegen verification:** `GET /api/v1/openapi.json` now declares
  `jsonSchemaDialect` (Draft 2020-12) and typed `SederSearchResponse`/`SederAuditListResponse`
  schemas, verified in CI against live REST responses and strict TypeScript (`tsc --strict --exactOptionalPropertyTypes`).

## Upgrading to 0.55.0

Minor release adding production observability and OpenTelemetry support (ADR 0096).
All new telemetry exporters remain opt-in and require no breaking configuration changes:

- **Structured logs (`LOG_FORMAT`, `RUST_LOG`):** server and background-worker diagnostics
  now emit structured `tracing` events to `stderr` (`LOG_FORMAT=text` by default; set
  `LOG_FORMAT=json` for JSON log aggregators).
- **Opt-in Prometheus / OpenMetrics:** `GET /metrics` stays disabled by default (`404`).
  Enable it on a dedicated internal port with `METRICS_BIND=127.0.0.1:9090` or on the main
  server with `METRICS_ENABLED=1` and `METRICS_BEARER_TOKEN=...`.
- **Opt-in OpenTelemetry OTLP/HTTP:** set `OTEL_EXPORTER_OTLP_ENDPOINT` (plus optional
  `OTEL_SERVICE_NAME`, `OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_TRACES_SAMPLER_ARG`) to export
  traces and metrics over OTLP/HTTP (`rustls` + `ring`, no gRPC or OpenSSL).

## Upgrading to 0.54.0

Minor release delivering storage/PostgreSQL parity and background retention (Epic 5)
plus media streaming, pure-Rust YAML migration, Docker/release hardening, and
documentation alignment (Epic 8). Check these before you upgrade:

- **PostgreSQL `BIGINT` revisions & `COLLATE "C"` ordering:** on first start, PostgreSQL
  automatically widens revision columns from `INTEGER` to `BIGINT` (`ALTER COLUMN`) and
  applies `COLLATE "C"` sorting so text ordering matches SQLite.
- **Background retention sweeps:** expired browser sessions are purged automatically
  every hour; revoked API tokens default to 30-day retention (`REVOKED_TOKEN_RETENTION_DAYS`,
  set `0` to disable) and audit events remain retained indefinitely unless
  `AUDIT_RETENTION_DAYS` is set.
- **Stricter S3 & Office checks:** `MEDIA_S3_FORCE_PATH_STYLE` now rejects non-boolean
  values (use `1`/`0`, `true`/`false`, `yes`/`no`, `on`/`off`), and Office uploads with
  embedded OLE/ActiveX parts or non-hyperlink external `.rels` targets are refused.
- **Non-root Docker image:** `docker/Dockerfile` now runs as unprivileged `USER seder`
  with `/data` owned by `seder`. If you mount a host directory at `/data`, ensure the
  container user can write to it.

## Upgrading to 0.53.0

Minor release delivering scheduler/webhook/form hardening (Epic 3), scale and query
optimisations, SQLite/PostgreSQL search diacritic parity, clean `ContentService`
boundaries (Epic 7), and standalone binary default HTML template embedding. Check these
before you upgrade:

- **Unresolved webhook secrets now stop startup:** every `${ENV_VAR}` placeholder in
  content `webhooks:` or form `webhook_secret` is validated at server startup and enqueue
  time instead of being silently skipped. Make sure every referenced environment variable
  is set before starting `0.53.0`.
- **Automatic search index and slug-lookup upgrades:** on first start, SQLite recreates
  `records_fts` with `title_folded`/`body_folded` columns and both backends add
  `idx_slug_claims_lookup` on `slug_claims`; startup `reindex_search` rebuilds the folded
  search index automatically (SQLite and PostgreSQL now fold diacritics — including Polish
  `ł`/`Ł`, `đ`/`Đ`, `ø`/`Ø`, and `ß` → `ss` — identically).
- **Optional HMAC-SHA256 form webhook signing:** add `webhook_secret` to any form in
  `contenttypes.yaml` to sign outbound form deliveries with `X-Seder-Signature`,
  `X-Seder-Timestamp`, and `X-Seder-Signature-V2`.
- **Standalone binary HTML fallback:** `themes/default/templates/record.html` is now
  embedded in the `seder` binary as a fallback when running without a `themes/` directory
  on disk.

## Upgrading to 0.52.0

Minor release delivering the Content Engineering guarantees contract (ADR 0093),
API contract and idempotency alignment (ADR 0094), JSON Schema Draft 2020-12 /
GraphQL SDL / SSG build manifest (ADR 0095), and PostgreSQL TLS. Check these
before you upgrade:

- **Offline verification:** run `seder verify [--json]` before and after upgrades
  to check schema, `slug_claims`, relations, media rules, and full-text search
  consistency strictly read-only from one consistent snapshot (exit `0` clean,
  `1` drift, `2` operational error).
- **Strict CLI options and `ACCEPT_SCHEMA_CHANGE=1`:** `seder schema-plan`,
  `reindex-search`, `reset-totp`, and `reset-admin` now refuse unknown flags, and
  `seder migrate` honours `ACCEPT_SCHEMA_CHANGE=1` from the environment instead of
  accepting dropped fields silently.
- **Strict REST query parameters:** unknown query parameters on REST content
  endpoints now return `400 Bad Request` (`application/problem+json`).
- **New tables created automatically on startup:** `idempotency_keys` (for fenced
  REST `Idempotency-Key` support, purged hourly after `IDEMPOTENCY_RETENTION_SECS`,
  default 24h) and `slug_claim_owners` (literal `UNIQUE` / `PRIMARY KEY` slug
  enforcement without table-wide PostgreSQL locks). Legacy duplicate `slug_claims`
  are deduplicated on first start, preserving live `published` claims.
- **New optional environment variables:** `SEDER_POSTGRES_CA_CERT` (custom CA PEM
  for PostgreSQL `sslmode=prefer|require`), `GRAPHQL_TIMEOUT_SECS` (default `15`),
  `MAX_CONCURRENT_WRITES` (default `128`), and `IDEMPOTENCY_RETENTION_SECS`
  (default `86400`).

## Upgrading to 0.51.0

Minor release. No new environment variable. Check these before you upgrade:

- **First start indexes relation references.** Revisions written before this release get their reference index filled once, at startup. A large store takes a little longer to start the first time. If the fill fails, startup stops with a message rather than serve partial results. The schema adds a `record_revision_references` table on its own.
- **Roles see fewer collections.** The sidebar and command search list only the collections a role may read. Roles with read access to a collection see no change.
- **Custom roles can upload media.** A custom role granted create on the media type may upload. Before, every custom role was refused.
- **New `seder restore` command.** `seder restore <backup.db> [--force]` restores a backup over `DATABASE_URL`. It checks the backup first, refuses to replace an existing database without `--force`, and clears the old database's WAL files. Stop the server before restoring.
- **Git mirror timeouts.** Each git command in the mirror is stopped after 120 seconds, and credential prompts are disabled. After a schema reload the mirror exports the new schema.

## Upgrading to 0.50.0

Minor release. No new environment variable. Check these before you upgrade:

- **Schema changes ask for acknowledgement more often.** A changed form, a removed locale, a changed default locale, or a record type that moved between collection, singleton, taxonomy and component now stops startup unless `ACCEPT_SCHEMA_CHANGE=1` is set. Rotating a form's notification address or webhook URL does not.
- **Two instances, one schema.** The schema checkpoint is written only if the stored one is the one the change was read against. An instance that starts or reloads a different schema after another instance recorded one stops with a message to reload or restart.
- **Command-line options.** `seder init` and `seder backup` refuse an unknown option with a usage error. A script that passed a misspelled option now fails.
- **Startup checks.** Bad settings, an unreadable schema or a half-set admin pair stop the server before it binds the port.
- **Content import.** Export format 2 keeps drafts and live snapshots apart. Format 1 files still import. `seder content import --prune` moves records absent from the bundle to the trash, and an unpublished bundle item is withdrawn. Run `--dry-run` first.
- **Migrations.** A migration is refused, and records nothing, if content was published, withdrawn, created or removed while it ran. Run it again.

## Earlier releases

Notes for 0.49.0 and older are in [Earlier upgrade notes](@/getting-started/upgrade-history.md).

## Rolling back

Stop the server and restore the backup:

```sh
seder restore ./backups/before-upgrade.db --force
```

For PostgreSQL, restore the dump or snapshot taken before the upgrade using your
database's standard restore tools. Then start the previous version. Seder does not
reverse applied migrations, so restoring a verified pre-change backup is the rollback
path for destructive changes.

## Upgrading several instances

Run `seder schema-plan` and `seder migrate` once, against one database, before starting
any instance. Then start the instances one at a time, with the same `SCHEMA_PATH`. See
[Deployment](@/developer-guide/deployment.md#running-more-than-one-instance).
