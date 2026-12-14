# ADR 0059: Query public content by inverse reference

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

A consuming application needs to ask which published records refer to a
term or another record. An assignment can be stored in a single field, a
list or a nested structure. Reconstructing the assignment in a client
would require downloading and traversing records against the CMS schema.

## Options considered

### Add a filter to the shared list query

The consumer selects a source type and target ID and can use existing list
controls. The first implementation reuses the bounded scan and reference
inspection used by the application.

### Materialise a reverse reference index

An index could support larger datasets efficiently. It would also require
transactional index updates for draft and published revisions, migration
and separate verification for supported repositories.

## Decision

Add an optional target ID to the public content query in [ADR
0058](0058-shared-typed-content-queries.md). Match references declared by
the source schema, including references in nested values. Use the same
reference inspection as the integrity checks in [ADR
0040](0040-restrict-deletion-of-referenced-records.md). Match the target's
ID and type. Each published source appears at most once, even if it
references the target more than once. Apply the filter before pagination.
A missing or unpublished target yields an empty result.

## Consequences

- GraphQL exposes this as `listDocuments` with `options.referencesId`.
  REST can use the same application query.
- References represent direct edges between records. Descendants and
  references found by traversing other records are separate query features.
- The query retains the existing scan bound. A reverse reference index
  remains available as a later storage optimisation.
