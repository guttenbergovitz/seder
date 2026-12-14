# ADR 0058: Shared typed public content queries

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

GraphQL list queries already return published documents with JSON equality
filters, sorting and offset pagination. Filtering by locale after paging can
skip applicable records. A shared application contract is needed for GraphQL
and a future REST transport. Filtering by membership in a list of reference
IDs is needed for classified content.

## Options considered

### Add operators to the JSON filter string

The existing input shape would accept more expressions, at the cost of
ambiguity with JSON field values and limited GraphQL introspection.

### Add explicit predicates and ordering to the existing options object

An additive input exposes operators and sort directions through GraphQL.
The application service validates operands against the content registry and
owns the ordering and pagination rules. Existing equality filters continue
to be accepted.

## Decision

Add equality on scalar fields and membership in lists of references or
static choices. Predicates combine with AND and compare effective field
values. Equality distinguishes a missing field from a stored value. Apply
the locale constraint before pagination. Use the record ID to break sort
ties. Keep the existing JSON equality filter and legacy sort fields. Reject
requests that mix the new order object with the legacy sort fields. Group the new inputs under the existing GraphQL options object
([ADR 0028](0028-group-list-query-options.md)).

## Consequences

- GraphQL and REST can use the same application types independently of
  wire format.
- This increment keeps the bounded snapshot scan. Storage-side query
  planning and indexing remain separate work.
