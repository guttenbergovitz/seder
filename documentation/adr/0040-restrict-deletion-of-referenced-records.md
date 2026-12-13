# ADR 0040: Restrict deletion of referenced records

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

Seder stores declared relations as record IDs in document JSON. Editors
can change a draft while its previous publication remains visible.
Deletion must account for both versions, including references in sets,
collection entries and typed block payloads. [ADR 0039](0039-declared-relation-targets.md)
defines write-time target checks.

## Options considered

### Reject deletion while active documents reference the target

- Benefits: preserves the published snapshot and gives editors the record and
  field to fix. Existing JSON needs no backfill.
- Costs: the initial implementation inspects active documents inside a
  database transaction. A large content store may need an inverse index.

### Clear references automatically

- Benefits: one action removes the target and links to it.
- Costs: rewrites unrelated documents and published snapshots, can violate
  required fields and changes content outside the normal publishing workflow.

## Decision

Reject deletion if another record's current document or published snapshot
has a declared relation to the target. Report the first blocking record,
version and field path. Examine the active registry's relation fields and
match both the ID and the target type. Self-references disappear with the
record. Inactive historical revisions do not block deletion.

Inspect and delete in a database transaction that excludes competing record
writes. Check the target IDs and types inside the same transaction that
creates or updates a document. The application supplies schema-aware
reference paths and storage coordinates the checks across connections.

## Consequences

- Editors remove or replace the reference and publish the corrected version
  if a public snapshot still references the target.
- The delete check scans active documents with bounded memory. PostgreSQL
  holds a record table lock during the scan and SQLite holds its writer lock.
- Direct database edits and pre-existing dangling references are outside the
  check. Future reference types must participate in the same checks.
