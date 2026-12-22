+++
title = "Environment promotion"
description = "Promote schemas, migrations, custom roles and canonical content cleanly from dev to staging and production with dry-run gates, transactional imports and verification."
weight = 10
+++

Seder keeps structure in Git (`contenttypes.yaml` and `migrations/`) and
operational state in SQLite or PostgreSQL. You promote changes between `dev`,
`staging` and `production` by combining read-only planning, transactional apply
commands and offline verification.

Every step below has a `--dry-run` or read-only mode so CI can gate a release
before any production database is touched.

## What moves between environments

| Artefact | Source of truth | Promotion command |
| --- | --- | --- |
| Content model (`contenttypes.yaml`) | Git | `seder schema-plan` → server start |
| Data transforms (`migrations/*.yaml`) | Git | `seder migrate --dry-run` → `seder migrate` |
| Custom roles & field rules (`roles.yaml`) | Exported from source or Git | `seder roles export` → `seder roles import --dry-run` → `seder roles import` |
| Canonical content (`content/<type>/*.yaml`) | Exported from source or Git | `seder content export` → `seder content import --dry-run` → `seder content import` |
| Users, sessions, API tokens, form submissions | Per-environment database | Never promoted automatically |

Built-in system roles (`admin`, `editor`, `viewer`) are protected on import.
`admin` is skipped if present in a bundle, and attempting to modify other
built-in system roles is refused.

## Step 1: Export bundles from staging

Run against the staging database (`DATABASE_URL` and `SCHEMA_PATH` set):

```sh
seder roles export --output ./release/roles.yaml
seder content export --dir ./release/content --format yaml
```

- `seder roles export` reads all roles and permissions in one consistent
  snapshot transaction and writes the file atomically via a temporary sibling
  file (`fsync` + rename), so an interrupted export leaves any previous file
  intact.
- `seder content export` produces deterministic, key-sorted files, disambiguates
  records that share a slug across locales into distinct files, removes stale
  files from previous exports (for example, unpublished records on a
  `--published-only` export), and refuses symlinks escaping the export root.

## Step 2: Dry-run gate against the target environment

Run all checks read-only against the target database before writing anything:

```sh
seder schema-plan
seder migrate --dir ./migrations --dry-run
seder roles import ./release/roles.yaml --dry-run --prune
seder content import --dir ./release/content --dry-run --prune
```

Each gate fails with a non-zero exit code on any drift:

- `seder schema-plan` refuses invalid stored values and exits `2` if removed
  fields/types or form/locale changes need `ACCEPT_SCHEMA_CHANGE=1`.
- `seder migrate --dry-run` checks migration history (refusing missing applied
  files, tampered checksums and out-of-order back-insertions) and classifies
  each planned operation as `lossless` or `destructive`.
- `seder roles import --dry-run` validates every record type and `field_rules`
  key against `SCHEMA_PATH`, rejects duplicate role slugs or duplicate type
  rules, refuses mutations of built-in system roles, and warns if a legacy
  bundle omits `approve_scope` or `request_review_scope`.
- `seder content import --dry-run` refuses unknown type directories, stray
  files, escaping symlinks, invalid YAML/JSON (naming the offending file),
  broken relations, and `--prune` deletions that a bundle item still points at.

## Step 3: Back up, apply atomically, and verify

Take a backup first (SQLite supports `--backup` directly on `seder migrate` or
standalone `seder backup`; PostgreSQL uses `pg_dump` or storage snapshots):

```sh
# SQLite backup (for PostgreSQL, run pg_dump or snapshot instead)
seder backup ./backups/before-promote.db

# Apply data migrations (exclusive migrator lock, atomic slug_claims, live FTS refresh)
seder migrate --dir ./migrations

# Apply custom roles in one transaction (--prune revokes grants absent from the bundle)
seder roles import ./release/roles.yaml --prune

# Apply content bundle in one transaction (--prune moves absent live records to Trash)
seder content import --dir ./release/content --prune

# Prove full store integrity read-only before starting traffic
seder verify --json
```

Both `seder roles import` and `seder content import` commit in **one database
transaction** on SQLite and PostgreSQL. If the last permission, relation target,
slug claim or prune check fails, the entire bundle rolls back with nothing
written.

When `--prune` is omitted on `seder roles import`, extra custom roles and
permissions outside the bundle remain in place and are reported in the summary.

## Exit code contract for CI

| Command | Exit `0` | Exit `1` (or non-zero) | Exit `2` |
| --- | --- | --- | --- |
| `seder schema-plan` | Unchanged or compatible | Invalid stored data or schema error | Compatible only with `ACCEPT_SCHEMA_CHANGE=1` |
| `seder migrate [--dry-run]` | Planned or applied cleanly | History/checksum error, lock conflict, invalid data, or backup failure | — |
| `seder roles import [--dry-run]` | Validated or committed atomically | Unknown type/field, duplicate, system role mutation, or in-use pruned role | — |
| `seder content import [--dry-run]` | Validated or committed atomically | Unknown dir/file, parse error, validation/relation/slug failure, or blocked prune | — |
| `seder verify [--json]` | Zero integrity issues | One or more issues in schema, slugs, relations, media or search index | — |

## Rolling back a promotion

If verification fails or a destructive migration needs to be reverted:

1. Stop the server instance(s).
2. Restore the pre-promotion backup:
   - **SQLite:** `seder restore ./backups/before-promote.db --force`
   - **PostgreSQL:** restore your `pg_dump` or storage snapshot.
3. Re-deploy the previous `contenttypes.yaml` and run `seder verify`.

{% notice() %}
Do not run `seder content import --prune` against an environment where editors
author records directly unless the exported bundle is the authoritative source
of truth for that environment. Without `--prune`, new and updated bundle records
are merged while environment-local records stay untouched.
{% end %}
