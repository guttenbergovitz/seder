# ADR 0069: REST content delivery API

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

ADR 0057 commits Seder to delivering content through both GraphQL and REST over
the shared application services for querying, validation, authorisation and
publication visibility. ADR 0066 established persisted user identities, roles
and personal API bearer tokens, and forbids adding a separate shared-secret
bypass for new API routes.

Consumers need a predictable, cache-friendly HTTP JSON contract under a
versioned prefix without coupling to GraphQL tooling.

## Options considered

### Option A: JSON:API envelope specification

- Benefits: Formal relationship linkage conventions.
- Costs and risks: Verbose response envelopes (`attributes`, `relationships`,
  `included`) that diverge from Seder's GraphQL `Document` shape and increase
  client boilerplate for small and medium sites.

### Option B: Resource-oriented JSON under `/api/v1` with RFC 9457 errors

- Benefits: Concise JSON payloads matching `ResolvedRecord`, clean HTTP
  semantics (`200`, `201`, `204`, `400`, `401`, `403`, `404`, `409`, `422`),
  RFC 9457 `application/problem+json` error responses (ADR 0017), and direct
  reuse of `ContentService` and `PublishedQuery`.
- Costs and risks: Complex multi-predicate queries use a JSON query parameter
  rather than a dedicated DSL.

## Decision

Expose the REST content API under `/api/v1` using Option B:

- **Public reads (published snapshots only):**
  - `GET /api/v1/content/{type}` — lists published records with `limit`
    (default 10, max 100), `offset`, `locale`, `sort` (`field` or `-field`),
    `references_id` (ADR 0059), `filter` (JSON equality object) and
    `predicates` (JSON array of typed predicates, ADR 0058).
  - `GET /api/v1/content/{type}/{id}` — reads one published record (or its
    current draft with `?draft=true` when authenticated with `read` access).
  - `GET /api/v1/singletons/{type}` — reads the published singleton record (or
    its draft with `?draft=true` when authenticated with `read` access).
- **Authenticated writes (persisted user bearer tokens only):**
  - `POST /api/v1/content/{type}` (`create`, plus `publish` if `publish: true`)
  - `PUT /api/v1/content/{type}/{id}` (`update`, plus `publish` if `publish: true`)
  - `POST /api/v1/content/{type}/{id}/publish` (`publish`)
  - `POST /api/v1/content/{type}/{id}/unpublish` (`publish`)
  - `DELETE /api/v1/content/{type}/{id}` (`delete`, enforcing inbound-reference
    protection)
- **Authorisation:** `Authorization: Bearer <token>` authenticates against
  persisted user API tokens (ADR 0066) and enforces ADR 0017 roles (`admin`,
  `editor`, `viewer`). The legacy `GRAPHQL_ADMIN_TOKEN` is not accepted on
  `/api/v1`.
- **Errors:** Return RFC 9457 Problem Details (`application/problem+json`) with
  structured `errors` arrays for validation failures (`422`).

## Consequences

- GraphQL and REST deliver identical resolved data, derived fields, SEO
  metadata, publication visibility and write validation.
- Public reads remain cacheable by URL; authenticated `?draft=true` responses
  carry `Cache-Control: private, no-store`.
- Slug-based lookup (`seder-aze.24.7`) and OpenAPI generation can extend
  `/api/v1` without breaking existing routes.
