# 6. API standards and sane defaults

- Status: accepted
- Date: 2026-07-22

## Context

An API-first system accumulates conventions quickly. Inventing project-local
conventions produces an idiosyncratic API that consumers must learn and that
tooling cannot process.

## Decision

The API follows established standards:

- **OpenAPI 3.1** derived from content type definitions. The REST reference
  is generated from the specification, never maintained by hand.
- **RFC 9110** HTTP semantics: correct verbs, status codes, `ETag` and
  `If-None-Match` caching.
- **RFC 9457** problem details for error responses.
- **RFC 3339** timestamps everywhere.
- **Cursor-based pagination** for all collections. Offset pagination is not
  offered.
- **schema.org** — content types may declare a mapping; published content is
  exposed as JSON-LD where a mapping exists.

## Consequences

- Standards compliance is tested, not aspirational: contract tests validate
  responses against the OpenAPI specification.
- Every deviation from these defaults requires its own ADR.
- The schema.org mapping grammar becomes part of the content type contract
  (`reference/schema-org.md`).
