# ADR 0060: Optional vocabulary hierarchy

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

Some vocabularies need parent terms. Others are flat. The admin already
edits terms through the shared record and relation forms. A parent change
must preserve the hierarchy even when editors save concurrently or when
drafts and scheduled revisions become public in different orders.

## Options considered

### Use an ordinary same-type relation alone

This reuses the editor and API shape. A relation permits cycles, which makes
it unsuitable as a hierarchy without additional validation.

### Opt in to a checked parent relation

The schema and editor can reuse the same data shape and add a same-vocabulary
cycle check at the transaction boundary. The first implementation can scan
the vocabulary instead of maintaining a separate tree index.

## Decision

A vocabulary is flat by default. A taxonomy with `hierarchical: true` has an
optional `parent` relation to its own type. Seder supplies this field when
omitted. A project may declare it explicitly with the same shape to configure
its label or placement. The published parent ID is available in `data.parent`.
Direct children can use the inverse reference query when they use `parent`
as their only relationship to that term. A typed equality predicate on
`parent` identifies children when other references exist.

Check parent changes inside the repository write transaction. Treat the
current draft, published and pending scheduled parent edges as one graph.
Reject a change that introduces a cycle in that graph. Moving branches can
require clearing and publishing an old parent link before creating the new
link. Removing an edge, restoring a published draft, and promoting an active
revision preserve this invariant.

## Consequences

- Flat vocabularies use their existing field definitions and do not take
  hierarchy locks.
- Parent IDs are content data. Public rendering and navigation remain with
  the consumer.
- PostgreSQL serialises parent writes against other writers on the records
  table. SQLite uses its existing immediate write transaction.
  See [PostgreSQL table-level locking](https://www.postgresql.org/docs/17/explicit-locking.html#LOCKING-TABLES).
- Startup and the schema dry run check existing draft, published and
  scheduled parent edges for cycles.
