# ADR 0070: Slug uniqueness and content API lookup

- **Status:** Accepted, extended by [ADR 0105](0105-former-slugs.md)
- **Date:** 2026-12-14

## Context

ADR 0032 introduced the `slug` field with Unicode-aware generation and manual
overrides, and explicitly deferred uniqueness constraints and lookup contracts.
Under ADR 0057, consuming applications own public frontend routing and query
content through GraphQL and REST. Consumers need predictable slug uniqueness
and direct slug lookup without breaking existing ID-based reads or conflicting
with localisation (ADR 0008, ADR 0037).

## Options considered

### Option A: Global slug uniqueness across all content types

- Benefits: One lookup endpoint without naming a type.
- Costs and risks: Prevents unrelated types (for example `articles` and
  `topics`) or different locales from sharing ordinary slugs such as `about`.

### Option B: Uniqueness per `(type, field, locale)` across drafts and published snapshots

- Benefits: Matches how consumers route by content type and locale; catches
  conflicts on save before publication; prevents a new draft from hijacking a
  slug that is still live on another record's published snapshot; leaves
  ID-based API reads untouched.
- Costs and risks: Requires scanning records of the same type on write until
  storage-side slug indexes are added.

## Decision

Adopt Option B:

- **Uniqueness scope:** Every non-empty top-level `slug` field value must be
  unique per `(record_type, field_name, locale)` across both current drafts and
  published snapshots of all other records in that type. Conflicts fail with a
  field validation error on the slug field (`422` in REST, inline
  `FieldFeedback` in the admin, error in GraphQL).
- **Primary slug field:** A type's lookup slug field is the top-level `slug`
  field named `slug` when declared, or otherwise the first declared top-level
  `slug` field.
- **Public lookup (published snapshots only):**
  - GraphQL: `getDocumentBySlug(type: String!, slug: String!, locale: String): Document`
  - REST: `GET /api/v1/content/{type}/by-slug/{slug}` (with optional `?locale=`)
  - Unpublished drafts never resolve through public slug lookup. Updating a
    draft's slug keeps the previously published slug resolvable until
    republished; once republished, the new slug resolves and the old slug
    returns not found (`null` / `404`).
- **ID compatibility:** `getDocument(id)` and `GET /api/v1/content/{type}/{id}`
  remain unchanged and continue to resolve by stable record ID.

## Consequences

- Consumers can resolve pages cleanly by `(type, slug, locale)` in both
  GraphQL and REST while retaining stable ID-based links.
- Multi-locale records in the same type can share a slug across different
  locales without conflict.
- No automatic redirect history is stored when a published slug changes;
  consumers or a future redirect feature own URL redirects.
