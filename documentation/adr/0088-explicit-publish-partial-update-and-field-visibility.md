# ADR 0088: Explicit publish contract, partial updates and field visibility

- **Status:** Accepted. Implemented in 0.45.0; the GraphQL publish default became explicit in 0.46.0.
- **Date:** 2026-12-19

## Context

Three interfaces wrote content with different rules, and an audit found clients could lose
data or publish text they had not reviewed:

- REST and MCP never published unless asked. GraphQL `createDocument` and `updateDocument`
  published by default.
- A save followed by a publish was two calls. If the publish failed, the draft was kept but
  the client got only an error, with no revision to retry against.
- REST `PUT` and GraphQL `updateDocument` replaced the whole record. The documentation said
  omitted fields were kept. A client that followed the documentation lost fields, or received
  a validation error when required fields were left out.
- Fields listed in `hidden_from_public` were not removed from every public surface, so a
  hidden value could still be read through a filter, a sort, a derived fallback or a singleton.

## Decision

### Publishing

- A publish can be pinned to a revision. `POST .../publish` accepts `If-Match`, and GraphQL
  `publishDocument` accepts `expectedRevision`. If the draft has moved on, the publish is
  refused with `409`.
- `Document` exposes its draft `revision`, so clients have a value to pin to.
- When a save succeeds and its publish then fails, the save is kept. The response names the
  saved revision (`saved_revision` in REST, the revision in the GraphQL error message) and says
  how to publish it.
- GraphQL `createDocument` and `updateDocument` keep publishing when `publish` is omitted for
  one minor release. Responses carry a `Warning` header. The default changes in 0.46.0.

### Updates

- Updates are partial. Fields the client omits keep their stored values. `null` clears a field.
  Fields the caller may not write stay as they were, as before.
- Full replacement is not offered. A client that needs it can send every field.

### Field visibility

- `permissions.hidden_from_public` is applied at the application boundary before any public
  read is resolved. That covers lists, slug lookups, singletons, filters, sorting, references,
  derived fallbacks and alternates.

## Consequences

- Clients that relied on omitted fields being cleared must send `null`. This is called out in
  the 0.45.0 upgrade notes.
- GraphQL clients should pass `publish` explicitly before the default changes.
- Each public surface needs a test for hidden fields. The application-level matrix test covers
  the record, slug, list, filter and search paths. Webhooks, exports, mirror, translations and
  derived fallbacks have their own tests. New surfaces must join the matrix.
- The default-publish window is a deliberate exception to the rule that every interface behaves the
  same. It ends in 0.46.0.

## Out of scope

- A single shared command layer for every write. The application crate owns the rules; transport
  differences are kept in the handlers for now.
- Revision numbers in public responses. `Document.revision` is available on public GraphQL queries
  as it is on editor responses, and it does not expose draft content.
