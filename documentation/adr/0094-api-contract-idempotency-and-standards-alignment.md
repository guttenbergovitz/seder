# ADR 0094: API contract hardening, idempotency, GraphQL pagination/codes, and OpenAPI 3.1 parity

- **Status:** Accepted
- **Date:** 2026-12-22

## Context

Under [ADR 0093](0093-content-engineering-guarantees-contract.md), Seder
prioritises verifiable system contracts over expanding feature checklists.
Audit epic `seder-gri` identified a set of concrete contract drifts across REST,
GraphQL, `/llms.txt`, localisation, and OpenAPI 3.1 code generation:

- **ETag representation safety (`seder-gri.3`):** Draft reads returned a bare
  revision number (`"1"`) as `ETag`, so two different representations of the
  same revision (different locales or different caller roles with hidden fields)
  emitted identical tags, while collection lists emitted no `ETag` at all.
- **Side-effect idempotency (`seder-gri.11`):** Retrying `POST /api/v1/content/{type}`
  after a network timeout created duplicate records, and publishing an already
  published revision could emit duplicate webhook deliveries and audit events.
- **Locale, write-response, and query-parameter parity (`seder-gri.14`–`.17`):**
  `shared` types behaved differently between `list`, `get`, and `by-slug` when
  `?locale=` was supplied; `resolved_locale` in `fields` mode fell back to the
  alphabetically first `field_locales` entry instead of the fallback priority
  order; explicit `null` in `fields` mode overlays silently fell back instead of
  clearing an optional field; `POST`/`PUT` write responses returned empty
  `created_at` and omitted localisation metadata compared to a subsequent
  `GET ?draft=true`; and unsupported query parameters (such as `expand` on
  draft/Markdown responses or `draft=true` on `list`/`by-slug`) were silently
  ignored rather than honoured or rejected with `400`.
- **LLM index error honesty (`seder-gri.13`):** `/llms.txt` and `/llms-full.txt`
  swallowed per-type storage errors and returned `200 OK` with silently missing
  types.
- **GraphQL contract and N+1 batching (`seder-gri.7`, `.19`, `.20`):** GraphQL
  errors returned plain strings without machine-readable `extensions.code`
  values; `listDocuments` and `searchDocuments` returned bare arrays without
  `hasNext`; and selecting `assets` or publication timestamps on a list of
  documents issued per-document queries.
- **OpenAPI 3.1 drift (`seder-gri.12`):** `GET /api/v1/openapi.json` and
  `seder codegen openapi` omitted most lifecycle/review/schedule/translation/
  revision/preview/audit routes, advertised `limit` default `20` instead of the
  implemented `10`, and lacked automated contract tests against the router and
  handlers.

## Decision

Adopt the following backwards-compatible API contract rules across REST,
GraphQL, and OpenAPI 3.1:

1. **Body-hash ETags (RFC 9110):**
   - `GET /api/v1/content/{type}` (list) emits a strong SHA-256 `ETag` over the
     exact response body and honours `If-None-Match` with `304 Not Modified`.
   - `GET /api/v1/content/{type}/{id}?draft=true` and
     `GET /api/v1/singletons/{type}?draft=true` emit a strong SHA-256 `ETag`
     over the exact response body (so different locales, roles, or formats
     produce distinct tags) with `Cache-Control: private, no-store` and
     `Vary: Accept, Authorization`. Optimistic concurrency via `If-Match`
     continues to match the record's numeric revision (`"1"` or `expected_revision`).
2. **Idempotency for side-effecting REST mutations:**
   - Persist `idempotency_keys (scope_key PRIMARY KEY, request_hash, status_code, response_body, created_at)` in both SQLite and PostgreSQL via `Repository`.
   - `POST /api/v1/content/{type}`, `POST /api/v1/content/{type}/{id}/publish`,
     and `POST /api/v1/content/{type}/{id}/unpublish` accept an optional
     `Idempotency-Key` header (1–255 visible ASCII characters). Keys are scoped
     to `(actor_id, method, path, key)`. Replaying the same key with the same
     SHA-256 request body returns the stored status and JSON response with
     `Idempotency-Replayed: true` without duplicating records, webhooks, or
     audit entries. Reusing a key with a different request body returns
     `409 Conflict` (`code: "idempotency_conflict"`).
   - Publishing a revision that is already the live `published_revision` is
     idempotent: it returns `200 OK` without enqueueing a duplicate webhook or
     duplicate audit row.
3. **Strict query parameters, write/read parity, and honest localisation:**
   - Query structs reject unknown parameters with `400 Bad Request`
     (`application/problem+json`). `expand` works on authenticated draft reads
     (`?draft=true`) for JSON responses and returns `400` when combined with
     Markdown output.
   - `POST` and `PUT` content write responses return the same resolved draft
     envelope as a subsequent `GET /api/v1/content/{type}/{id}?draft=true`
     (including `created_at`, `revision`, `status`, and localisation metadata).
   - `shared`, `fields`, and `document` localisation policies validate and
     resolve `?locale=` consistently across `list`, `get`, and `by-slug`.
   - In `fields` mode, `resolved_locale` picks the highest-priority locale in
     the fallback candidate chain that contributed at least one localised field;
     an explicit `null` in a locale overlay clears an optional field instead of
     falling back (and fails validation for required fields).
4. **Honest `/llms.txt` and `/llms-full.txt`:**
   - Storage errors while building `/llms.txt` or `/llms-full.txt` return
     `500 Internal Server Error` instead of silently omitting types.
5. **GraphQL error codes, paginated page types, and list batching:**
   - All GraphQL errors carry a stable `extensions.code` (`BAD_USER_INPUT`,
     `UNAUTHENTICATED`, `FORBIDDEN`, `NOT_FOUND`, `CONFLICT`,
     `INTERNAL_SERVER_ERROR`).
   - Add `listDocumentsPage` (`DocumentPage { items, hasNext }`) and
     `searchDocumentsPage` (`SearchDocumentPage { items, hasNext }`) alongside
     the existing bare-array fields for backwards compatibility.
   - Preload publication metadata and referenced media in batched queries for
     GraphQL list results so selecting `assets`, `firstPublishedAt`,
     `lastPublishedAt`, or `status` across a page runs in a constant number of
     storage queries.
6. **OpenAPI 3.1 parity guarded by contract tests:**
   - `generate_openapi` reflects every route registered in `rest::router()`,
     accurate query parameter defaults/bounds, `SederProblemDetails` with
     `code`, `SederRecordEnvelope` with `revision`/`status`/localisation fields,
     `Idempotency-Key` / `If-Match` headers, and `meta.has_next`.
   - Automated contract tests verify route coverage and live response shapes
     against the generated OpenAPI 3.1 document.

## Consequences

- **Storage parity:** Adding `idempotency_keys` requires identical schema and
  `Repository` methods in both `crates/storage/src/sqlite.rs` and
  `crates/storage/src/postgres.rs`, verified by `architecture.rs` and live
  PostgreSQL integration tests.
- **Breaking-change discipline:** Existing GraphQL queries (`listDocuments`,
  `searchDocuments`) keep their shapes; clients adopt `*Page` incrementally.
  REST clients relying on `ETag` of `GET ?draft=true` matching bare `"<rev>"`
  should use the JSON `revision` field (already returned on every record) for
  `If-Match` / `expected_revision`.
- **Foundation for Wave 2:** With REST, GraphQL, and OpenAPI 3.1 aligned and
  regression-tested, Wave 2 can cleanly add standalone JSON Schema Draft
  2020-12 (`seder codegen json-schema` and `contenttypes.yaml` config schema),
  `seder codegen graphql` SDL export, and incremental SSG change manifests.
