# ADR 0090: List paging reports `has_next`

- **Status:** Accepted
- **Date:** 2026-12-19

## Context

Content and audit list responses return `items` and `meta` with `limit`, `offset` and
`count`, where `count` is the size of this page. A client cannot tell a full page that
is the last one from a full page with more behind it, so it either makes an extra
request or stops early. Audit finding "no total or has_next in paging" (round 2).

A total needs a second query with the same filters, predicates, locale and ownership
rules as the list. That query is not cheap on large types and needs its own storage
method on both backends.

## Options considered

### Option A: `total` on every list

- Benefits: clients can show page counts.
- Costs and risks: a count per list request, for every filter combination. Storage
  parity work on SQLite and PostgreSQL, and the count must match the list's rules.

### Option B: `has_next` from one extra row

- Benefits: no extra query. Clients can page to the end. Additive field.
- Costs and risks: no total. Clients that want a page count still cannot get one.

## Decision

Option B. List responses add `meta.has_next` (boolean). The handler fetches `limit + 1`
rows, reports whether the extra row exists, and returns at most `limit` items. The field
is additive; existing clients keep working. `total` is deferred: add it as a separate
decision if a client needs page counts.

Applies to the content list (`GET /api/v1/content/{type}`) and the audit list
(`GET /api/v1/audit`). Clamps are unchanged; aligning them across lists is separate work.

## Consequences

- OpenAPI and the TypeScript list type gain the optional `has_next`.
- Public docs (developer guide, REST) describe the field.
- Clients that page by `count` should switch to `has_next`. `count` keeps its meaning.
- No total. Follow-up if needed: a `total` decision with its own storage method.
