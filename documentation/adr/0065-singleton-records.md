# ADR 0065: Singleton records and project settings

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

A project can define one fieldable settings document using the existing
`singletons` schema section. Generic record creation currently permits
multiple records of that type. Concurrent requests and existing databases
must obey the same cardinality.

## Options considered

A special settings table would create a separate editing and publication
model. Using records preserves existing validation, references, revisions,
publication and GraphQL representation.

## Decision

A declared singleton has at most one record across all locales. For this
initial scope, creation with locale or base record metadata is rejected.
Existing duplicates prevent schema acceptance until resolved. Storage checks
and creates the record within one transaction, including across connections.

The administrator opens a singleton directly from Settings and uses the
standard record editor and publication controls. GraphQL exposes a
`getSingleton(type: ...)` lookup for published records. No record or an
unpublished record resolves to null.

## Consequences

Settings fields are declared by each project and use the same content
lifecycle as other records. A future localisation decision may extend
singleton cardinality and publication rules.
