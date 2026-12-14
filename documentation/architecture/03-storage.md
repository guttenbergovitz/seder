# Storage

**Status:** The target design below remains aspirational. SQLite and
PostgreSQL repositories currently store JSON records and revision snapshots;
the implemented lifecycle subset is described below. Schema changes are
checked against stored content at start (ADR 0055). Typed query builders,
the remaining tables and migration files are not implemented. See the
[capability assessment](../product/assessment.md).

Implements ADR 0003 (multi-database), ADR 0007 (one record engine), ADR
0009 (revisions), ADR 0013 (overlay documents), ADR 0015 (advisory locks),
ADR 0016 (schema hash, migrations) and ADR 0055 (schema change checks).

## Principles

- One JSON document per record; relational tables only where relations are
  the data (references, hierarchy, assignments). No per-field tables —
  Bolt's EAV is the documented anti-pattern (`research/bolt.md`).
- Engine differences are isolated in dialect modules. Everything above the
  dialect speaks one query model.
- Queries are built with `sea-query` (typed builder, three dialects) and
  executed through `sqlx` with runtime queries. Compile-time checked
  queries are unusable under a dynamic schema.

## Tables

### Implemented lifecycle subset

Both repository adapters maintain `records.revision` and
`records.published_revision`, plus a `record_revisions` table containing each
JSON snapshot and its creation time. Creating or updating a record creates a
revision. Updating a draft leaves the published pointer unchanged; publishing
moves it to the latest revision, and unpublishing clears it. Public repository
reads join through that pointer. Existing databases receive a one-time
compatibility migration that snapshots their current records and marks those
records published. The lifecycle tests run against SQLite and are exercised
separately against PostgreSQL.

This is the first lifecycle slice of ADR 0009. Revision authors, restoration,
retention, scheduling and transactional schema migration remain unimplemented.

The application supplies schema-aware references for create, update and
delete. Both adapters enforce target existence and type during the write
transaction. Deletion examines other records' current JSON and published
snapshots under the SQLite writer lock or a PostgreSQL table lock that
excludes writers. It reads active content in bounded batches on PostgreSQL
and streams rows on SQLite. The index described below remains planned.
See [ADR 0040](../adr/0040-restrict-deletion-of-referenced-records.md).

### records

| Column                | Type         | Notes                                   |
|-----------------------|--------------|-----------------------------------------|
| `id`                  | UUID v7      | generated app-side, PK                  |
| `type_key`            | text         | collection / singleton / taxonomy key   |
| `kind`                | text         | `collection` \| `singleton` \| `taxonomy` |
| `status`              | text         | `draft` \| `published`                  |
| `data`                | JSON         | main document, default-locale values    |
| `created_at`          | timestamptz  | RFC 3339                                |
| `updated_at`          | timestamptz  |                                         |
| `published_at`        | timestamptz? |                                         |
| `publish_at`          | timestamptz? | scheduled publication (ADR 0009)        |
| `published_revision`  | uuid?        | FK → revisions, the live pointer        |

Indexes: `(type_key, status)`, `(publish_at) WHERE publish_at IS NOT NULL`.

### record_overlays

Per ADR 0013. PK `(record_id, locale)`; `data` JSON containing only
localised fields.

### revisions

`id`, `record_id` (FK), `snapshot` JSON (main document **and** all
overlays, self-contained), `author_id`, `created_at`, `kind`
(`manual` | `autosave`). Indexes: `(record_id, created_at DESC)`.

### relations

`from_id`, `from_field`, `to_id`, `position`. One row per relation value —
including taxonomy `parent` and menu item `parent`/`sortorder`
(`position` doubles as sort order). Indexes: `(from_id, from_field)`,
`(to_id)` — the latter drives reject-on-delete and back-reference lookups.
Cycle detection walks this table.

### taxonomy_assignments

`record_id`, `taxonomy_key`, `term_id`. Attachments declared via
`taxonomies: [...]`. Index `(taxonomy_key, term_id)` for filtering.

### submissions

`id`, `form_key`, `submitted_at`, `status` (`unread` | `read`), `data`
JSON, `files` JSON (private paths per ADR 0014). No public URL exists for
`files`.

### media_files

Media metadata is record `data` on the built-in media type; this table
tracks physical objects: `record_id`, `kind` (`original` | `derivative`),
`preset`, `driver_path`, `mime`, `width`, `height`, `bytes`. Derivatives
are regenerable; originals are not.

### schema_migrations, meta

`schema_migrations(name, applied_at)` per ADR 0016. `meta(key, value)`
holds `schema_hash` and similar singletons.

Users, API tokens and roles land here when auth is specified
(`04-api.md`); no auth tables yet.

## Capability matrix

| Capability            | SQLite                 | PostgreSQL              | MySQL                    |
|-----------------------|------------------------|-------------------------|--------------------------|
| JSON type             | `jsonb` (3.45+) / json1 | `jsonb`                | `json`                   |
| JSON path filter/sort | `->>` operators        | `->>`, `@>`             | `->>`, `JSON_EXTRACT`    |
| Expression index      | yes                    | yes                     | generated columns + index|
| Full-text search      | FTS5 virtual table     | `tsvector` + GIN        | `FULLTEXT` (ngram for CJK) |
| Advisory lock (ADR 0015) | single-writer file lock suffices | `pg_advisory_lock` | `GET_LOCK`          |
| Transactional DDL     | yes                    | yes                     | no — migrations ordered accordingly |
| UUID                  | text/blob, app-side    | native `uuid`           | binary(16), app-side     |

Consequences:

- Filtering on translated fields joins `record_overlays` once and applies
  the engine's JSON path operator (ADR 0013).
- FTS is a derived index: a per-engine indexing job merges record +
  overlay per locale and feeds the engine's FTS store. No unified query
  grammar — search is a storage-level capability.
- Migrations avoid transactional-DDL assumptions; MySQL migrations are
  planned as ordered, idempotent steps.

## Indexing and query strategy

- System columns (`type_key`, `status`, timestamps) are real columns and
  indexed — most list queries never touch JSON.
- Per-field JSON expression indexes are a per-deployment optimisation,
  declared in configuration when a filter proves hot, not by default.
- `depth` resolution batches: one `IN (...)` query per relation level,
  never N+1.

## What is deliberately absent

- Per-content-type tables (schema stays JSON until profiling says
  otherwise).
- Soft delete (deletion is hard, blocked by referential checks; revision
  history is the safety net).
- Cross-engine replication/sharding concerns — out of scope.
