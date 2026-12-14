# ADR 0062: Filter editorial record choices

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

Editors sometimes need to choose a subset of a record type, such as active
authors. Static select options store option keys. A record-backed choice
needs to retain a stable record ID, use the target's record label and keep the
integrity rules used by ordinary relations.

## Options considered

### Add a second record-backed select field type

A dedicated type could have different presentation, but would duplicate
record lookups, validation and deletion protection.

### Add an optional filter to an existing relation

The existing single and ordered multiple pickers can share the same rule.
The filter is declared once and enforced independently of the editor.

## Decision

A relation may declare a `filter` map of scalar equality conditions on
stored fields of its target type. Conditions combine with AND. Target
search and suggestions use the current draft. The write transaction uses
the same conditions and checks record existence and type. Validate on save,
publication, scheduled publication and restoration of a published revision.

Existing published snapshots retain their IDs and visibility if a target
later changes eligibility. Editors may replace an ineligible choice on
their next save. A target renamed after selection retains its identity.
Locale-specific label resolution can be added independently of the stored IDs.

## Consequences

- Static select fields keep their existing option keys.
- Configuration rejects unknown fields, unsupported field types and
  incompatible equality values.
- PostgreSQL serialises filtered checks against concurrent record writes.
  SQLite uses its existing immediate write transaction.
- Filtering uses the same bounded draft scan as ordinary picker searches.
