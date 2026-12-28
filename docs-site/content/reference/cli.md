+++
title = "Command line"
description = "Reference for the seder binary: running the server and every subcommand for scaffolding, schema checks, content and roles, code generation, backups and recovery."
weight = 1
+++

The `seder` binary runs the server and provides the operational commands. With no
arguments it starts the HTTP server. Every other command runs once and exits.

```text
seder                                 Start the HTTP server
seder init [dir] [--force]            Scaffold a starter project
seder migrate [--dir <d>] [--dry-run] [--backup <path>]  Run ordered YAML data migrations
seder schema-plan                     Compare the schema with stored data
seder verify [--json]                 Verify records, slugs, relations, media and search index
seder content export|import           Export or import canonical content files
seder codegen ts|openapi|json-schema|config-schema|graphql  Generate types, schemas, or GraphQL SDL
seder backup <out.db> [--force]       Take a consistent SQLite backup
seder roles export|import             Export or import custom roles and permissions
seder reset-admin <username>          Reset or promote an administrator
seder --version                       Print the version
```

Commands read the same environment variables as the server, in particular
`DATABASE_URL` and `SCHEMA_PATH`. Set them before you run a command. See
[Configuration](@/getting-started/configuration.md).

## Server

```sh
seder
```

Listens on `HOST:PORT`, by default `0.0.0.0:3000`. The server runs the publication
scheduler every 5 seconds, and the Trash purge hourly when `TRASH_RETENTION_DAYS` is
set. On start it checks the schema against stored data. See
[Upgrading and migrations](@/getting-started/upgrading.md).

## `seder init`

```sh
seder init ./my-site
```

Writes `contenttypes.yaml`, `.env.example` and `README.md` into the directory. It does
not overwrite existing files unless you pass `--force`. See
[Quick start](@/getting-started/quick-start.md).

## `seder migrate`

```sh
seder migrate --dir ./migrations --dry-run
seder migrate --dir ./migrations --backup ./backups/before-migrate.db
seder migrate --dir ./migrations
```

Runs the ordered YAML data migrations in the directory. `--dry-run` validates each
pending file sequentially (matching apply's per-file validation and slug-claim checks)
without writing and classifies each operation as `lossless` or `destructive`. Empty
`operations: []` files and `rename_field.from` typos against the stored schema are
refused. Passing `--backup <path>` on SQLite takes a verified backup after acquiring
the migrator lock when pending migrations exist and aborts without touching the
database if the backup fails (on PostgreSQL, `--backup` is refused; back up with
`pg_dump` or your database's snapshot tool first).

Migration history is checked before any write: missing applied files, tampered files,
and out-of-order migrations inserted before an already-applied ID are refused, while
YAML reformatting preserves the canonical checksum. Apply holds an exclusive migrator
lock with a background lease-renewal heartbeat and transactional owner fencing, commits
each file in one transaction with atomic `slug_claims` and full-text search updates and
a single revision bump per touched record, and honours `ACCEPT_SCHEMA_CHANGE=1` on the
post-migration schema check. See
[Upgrading and migrations](@/getting-started/upgrading.md#data-migrations).

## `seder schema-plan`

```sh
seder schema-plan
```

Compares the current `SCHEMA_PATH` with the stored schema and with stored values. It
writes nothing. It prints `The stored schema matches.` when there is no change, or a
report of what startup would do. Exit status is `2` when startup would need
`ACCEPT_SCHEMA_CHANGE=1`.

## `seder verify`

```sh
seder verify
seder verify --json
```

Reads `SCHEMA_PATH` and the database strictly read-only inside one consistent snapshot
transaction (`DEFERRED` on SQLite; `REPEATABLE READ READ ONLY` on PostgreSQL) without
writing anything, and checks five integrity categories:

- **Schema and structure:** validates every draft, published snapshot and translation
  against `SCHEMA_PATH`, flags live records of removed types, duplicate singletons,
  hierarchy cycles, missing published revisions, and SQLite `PRAGMA quick_check` /
  `PRAGMA foreign_key_check` errors.
- **Slug claims:** compares `slug_claims` (and `slug_claim_owners` parity) against live
  records, published snapshots and translations (including retained draft translation
  claims for trashed records), flagging missing, orphaned or duplicate claims. A former slug
  without a record is found by the foreign key check on SQLite, and refused by PostgreSQL.
- **Relations:** confirms every relation target exists, is not trashed and matches the
  declared target type.
- **Media references:** confirms every media reference points to a live media record that
  satisfies the field's image and `accept` format rules.
- **Search index:** compares stored full-text search rows against expected rows for all
  drafts, published snapshots and translations, flagging missing, stale or orphaned rows.

Exits `0` when zero issues are found, `1` when integrity drift is detected, and `2` on
CLI or runtime errors (for example a missing database or unreadable schema). Pass
`--json` for machine-readable output in CI or cutover scripts (including
`{"ok":false,"error":"..."}` on exit `2`). See
[System guarantees](@/developer-guide/guarantees.md).

## `seder content`

```sh
seder content export --dir ./content --format yaml --with-markdown
seder content import --dir ./content --dry-run
```

| Command and option | Meaning |
| --- | --- |
| `export --dir <d>` / `-d` | Target directory. |
| `export --format yaml\|json` / `-f` | Canonical file format. |
| `export --published-only` | Export only published records. |
| `export --with-markdown` | Also write a Markdown view of each record. |
| `import --dir <d>` | Source directory. |
| `import --dry-run` | Validate and report without writing. |
| `import --prune` | Move every live record the bundle does not name to the trash. Refused when a bundle record still points at one of them. |

Export writes one canonical file per record, which is the form used for version control.
Records that share a slug across locales are exported to distinct filenames, stale files
from previous exports (such as unpublished records on `--published-only`) are removed, and
symlinks escaping the export or import root are refused.
Format version 2 keeps the draft in `data` and the live snapshot in `published_data`, present only
when it differs from the draft; translations carry the same pair. Version 1 files still import.
A record or translation marked `published: false` in the bundle is withdrawn from the public API and keeps its draft. Import refuses unknown type directories and stray files, names the offending file on parse or validation errors, validates every file against the current schema before writing, and applies the whole bundle (including relations, slug claims and `--prune`) in one database transaction. Each record
keeps the ID it had in the export; a repeated or non-portable ID is refused. A file larger than
16 MiB is refused. See [Environment promotion](@/developer-guide/promotion.md).

## `seder pull`

```sh
seder pull --url https://cms.example.org --target zola --out ./content
seder pull --url https://cms.example.org --target hugo --type articles --expand author --out ./content
seder pull --url http://127.0.0.1:3000 --target zola --out ./content --dry-run --json
```

Incrementally pulls published records from a running Seder instance over HTTP (no
database access required) using `GET /api/v1/manifest`, `If-None-Match` (`304 Not
Modified`), per-record `content_hash` diffs, and outbound `references` invalidation
(ADR 0097).

| Flag | Purpose |
| --- | --- |
| `--url <url>` | **Required.** Base URL (`https://`, or `http://` for loopback hosts only). |
| `--target zola\|hugo` | **Required.** Frontmatter and directory format (`+++` TOML for Zola; `---` YAML for Hugo). |
| `--out <dir>` | **Required.** Destination content directory. |
| `--state <file>` | Sync state file (default `<out>/.seder-sync.json`). |
| `--type <key>` | Sync only one content type (manifest still tracks cross-type `references`). |
| `--locale <code>` | Pull a specific locale. |
| `--expand <fields>` | Comma-separated relation fields to expand (requires `--type`). |
| `--token <bearer>` | Optional API bearer token (or set `SEDER_TOKEN`). |
| `--dry-run` | Compute fetches and removals without writing files or state. |
| `--json` | Emit a machine-readable JSON summary to `stdout`. |

See [Static site generators](@/developer-guide/ssg-integrations.md).

## `seder codegen`

```sh
seder codegen ts --out ./types.d.ts
seder codegen openapi --out ./openapi.json
seder codegen json-schema --out ./content-model.schema.json
seder codegen config-schema --out ./contenttypes.schema.json
seder codegen graphql --out ./schema.graphql
```

| Command | Output |
| --- | --- |
| `ts` | Strict TypeScript declarations (no `any`) for each record type and form. |
| `openapi` | OpenAPI 3.1.0 specification covering every `/api/v1` route. See [REST API: OpenAPI](@/developer-guide/rest-api.md#openapi). |
| `json-schema` | Standalone JSON Schema Draft 2020-12 (`$defs`) for content models and forms (also served at `GET /api/v1/schema.json`). |
| `config-schema` | JSON Schema Draft 2020-12 for validating and autocompleting `contenttypes.yaml` in editors and CI (no schema file required). |
| `graphql` | Deterministic GraphQL SDL (`.graphql`) exported without opening a database. |

All targets accept `--out <path>` and `--force`; schema-derived targets (`ts`, `openapi`,
`json-schema`) also accept `--schema <path>` (defaulting to `SCHEMA_PATH`). `--out` refuses
an existing file unless `--force` is given.

## `seder backup`

```sh
seder backup ./backups/seder-2026-12-16.db
seder backup ./backups/seder.db --force
```

Creates a consistent SQLite copy while the server runs, using `VACUUM INTO`. It refuses
to overwrite an existing file unless `--force` is given. It also refuses the live database,
its `-wal` and `-shm` files, and a missing or empty source. The copy is written to a
temporary file and renamed into place once it passes an integrity check. The file is readable
by its owner only (mode `0600`). Backups are supported for
SQLite only. For PostgreSQL, use the database's own tools. See
[Deployment: backups](@/developer-guide/deployment.md#backups).

## `seder restore`

```sh
seder restore ./backups/seder-2026-12-16.db
seder restore ./backups/seder.db --force
```

Replaces the SQLite database at `DATABASE_URL` with a backup made by `seder backup`. Stop the
server first. The backup must be non-empty and pass an integrity check, or the command
stops without touching the target. It refuses to replace an existing database unless
`--force` is given. It also removes the old database's `-wal` and `-shm` files, so
the restored data is not mixed with pending writes. Restore is supported for SQLite only.

## `seder roles`

```sh
seder roles export --output ./roles.yaml
seder roles export --format json --include-system
seder roles import ./roles.yaml --dry-run --prune
```

| Command and option | Meaning |
| --- | --- |
| `export --output <file>` / `-o` | Write atomically (temp file + `fsync` + rename) from one snapshot transaction rather than standard output. |
| `export --format yaml\|json` / `-f` | File format. |
| `export --include-system` | Include the built-in roles. Off by default. |
| `import <file>` | Validate against `SCHEMA_PATH` and apply roles and permissions in one transaction. |
| `import --dry-run` | Validate against `SCHEMA_PATH` and report changes, warnings and leftover grants without writing. |
| `import --prune` | Revoke custom role permissions and delete unused custom roles absent from the bundle in the same transaction. |

Import rejects unknown record types, unknown `field_rules` fields, duplicate role slugs or
duplicate permission entries, and mutations of non-admin built-in system roles (`admin` is
skipped). Legacy bundles that omit `approve_scope` or `request_review_scope` emit an
explicit warning before defaulting them to `none`. Roles are exported in the format
described in [Accounts, roles and permissions](@/user-guide/accounts-and-roles.md). See
[Environment promotion](@/developer-guide/promotion.md).

## `seder reindex-search`

```sh
seder reindex-search
```

Rebuilds the full-text search index from stored drafts, published snapshots and translations,
and purges orphaned search rows left behind by deleted records or removed locales.
Nothing is republished and no webhook is sent. Use it when the log reports a search index write
failure or `seder verify` reports search drift. The command prints how many rows it wrote, and
exits with an error that lists every row it could not write.

The server also rebuilds the index at every start. It does so in the background: requests are
answered meanwhile, and search uses what the index holds until the rebuild ends.

## `seder source`

```sh
seder source preview swapi-starships
seder source sync swapi-starships
```

| Command and option | Meaning |
| --- | --- |
| `preview <name>` | Read the first page of an [external source](@/developer-guide/external-sources.md), list the paths it offers and show the mapped result. Stores nothing. |
| `sync <name>` | Run the source now and print what changed. Exits with an error if the run fails, or if too many items disappeared at once. |
| `sync <name> --confirm-withdrawals` | Withdraw the missing items however many they are. |

## `seder reset-admin`

```sh
RECOVERY_PASSWORD='…' seder reset-admin admin
```

Sets a new password for the named administrator, or promotes that user to
administrator, and ends that user's existing sessions. The command requires
`RECOVERY_PASSWORD` in the environment, and uses it as the new password. It does not
read a password from the command line, so it does not appear in shell history. See
[Deployment: emergency admin recovery](@/developer-guide/deployment.md#emergency-admin-recovery).

## `seder reset-totp`

```sh
seder reset-totp alice
```

Turns off two-factor sign-in for the named account and removes its recovery codes, for an
operator who has lost the authenticator. The account then signs in with its password, and
can choose **Set up two-factor** on its **My account** page to add a new authenticator. The
command needs access to the server's database and environment.

## `seder --version`

Prints `seder` followed by the version, for example `seder 0.64.0`.

## Exit status

Commands exit `0` on success. A failed check, such as a schema that would be refused,
exits non-zero and prints the report on standard error.
