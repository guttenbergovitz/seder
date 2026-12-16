# ADR 0083: Soft delete (Trash) and retention lifecycle

- **Status:** Accepted
- **Date:** 2026-12-16

## Context

Deleting a record in Seder is currently immediate and permanent. While ADR 0040
protects records that are actively referenced by relations or components, an
editor who accidentally deletes an unreferenced article, page, or form
submission cannot recover it without restoring a database backup.

Introducing a Trash (soft delete) workflow affects both SQLite and PostgreSQL
schemas, unique slug enforcement (ADR 0070), reference-deletion checks (ADR
0040), search indexing (ADR 0019), and scheduled publication (ADR 0047).

## Options considered

### Option A: Keep hard delete only and rely on external backups

- Benefits: Simplest storage model; no extra state transitions or cleanup job.
- Costs and risks: High editorial anxiety; accidental deletions require
  operator intervention and database-level recovery.

### Option B: Add `deleted_at` soft delete with Trash view, restore, and permanent purge

- Benefits:
  - Editors can recover mistakenly deleted records directly in Admin.
  - Deleting a record unpublishes it, cancels active schedules, and removes it
    from public REST/GraphQL/MCP/search immediately while preserving revisions
    and translations.
  - Permanent purge remains available to administrators (manually or via
    configurable retention window).
- Costs and risks:
  - Requires storage migrations and query filtering (`deleted_at IS NULL`) in
    both SQLite and PostgreSQL.
  - Must define clear rules for slug reuse when a trashed record holds a slug.

## Decision

Adopt Option B with explicit invariants:

1. **Storage model:** add nullable `deleted_at` (RFC 3339 timestamp) and
   `deleted_by` columns to `records` in both `crates/storage/src/sqlite.rs` and
   `crates/storage/src/postgres.rs`.
2. **Lifecycle on trash:** moving a record to Trash unpublishes it, cancels any
   pending publication/expiry schedule, removes it from full-text search
   indexes, and records an audit event. Reference-deletion protection (ADR 0040)
   still blocks trashing a record referenced by another non-trashed record.
3. **Slug uniqueness (ADR 0070):** trashed records do not block creating a new
   record with the same slug; restoring a trashed record re-validates slug
   uniqueness and fails with a clear conflict error if the slug is now taken.
4. **Restore and purge:** restoring clears `deleted_at` and returns the record
   to `Draft` status (never auto-republishing). Permanent deletion (`purge`)
   removes the record, revisions, and translations irreversibly and requires
   `delete` permission (or administrator role). Optional `TRASH_RETENTION_DAYS`
   enables periodic cleanup of expired trashed records.

## Consequences

- Every repository query for active records, singletons, counts, and search
  must exclude `deleted_at IS NOT NULL` in both SQLite and PostgreSQL.
- `ADR 0018` `record.deleted` webhooks fire when a record is moved to Trash (as
  specified in ADR 0018).
- Admin gains a **Trash** filter/view with **Restore** and **Delete
  permanently** actions.
