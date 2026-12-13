# ADR 0043: System publication metadata

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

[ADR 0009](0009-versioning.md) keeps publication state in the record's
published revision pointer. The admin's Publishing panel shows only a fixed
"Draft changes" label, and the API exposes `createdAt` and `updatedAt` but
not when a record was published. The demo schema compensates with content
fields named `published`, `published_at` and `publication_date`. These
fields are unrelated to the real publication state: a record can be
published while its `published` field is `false`.

Storage has no first or latest publication time. `record_revisions` records
when a revision was saved, which is not when it was published.

## Options considered

### Keep publication data in schema fields

- Benefits: no storage or API change.
- Costs and risks: every type repeats the fields; values drift from the real
  state; consumers cannot trust them.

### Record publication times in storage and expose them

- Benefits: one source of truth for status and dates in the admin and API,
  as in Wagtail (`first_published_at`, `last_published_at`) and WordPress.
- Costs and risks: a storage migration for SQLite and PostgreSQL.

## Decision

Storage records `first_published_at` and `last_published_at` when a record
is published. Unpublishing keeps `first_published_at`. The application
derives a status: `draft` (never published or unpublished), `published`
(the draft revision is the published one) or `changed` (published with newer
draft changes).

The Publishing panel adapts its actions to the status:

| Status | Primary action | Other actions |
| --- | --- | --- |
| Never published or unpublished | Publish now | Save draft |
| Published, no draft changes | Save draft (disabled until the form changes) | Unpublish |
| Published with draft changes | Publish changes | Save draft, Discard changes, Unpublish |

Publishing submits the editor form with a publish intent, so unsaved
changes are validated, saved and published together and are never lost.
Discard changes restores the draft to the published revision. Unpublish and
Discard changes ask for confirmation; publishing does not. The panel shows
"Unsaved changes" once the form changes, the browser warns before leaving
with unsaved changes, Ctrl or Cmd+S saves the draft and Ctrl or Cmd+Enter
publishes. A notice confirms each completed action. The panel stays visible
while the form scrolls, and the record list shows each record's status.
Publishing needs no separate role while the admin has a single account. GraphQL documents expose
`firstPublishedAt` and `lastPublishedAt` as RFC 3339 timestamps, following
[ADR 0006](0006-api-standards.md).

Types that need a date shown to readers declare an ordinary date or datetime
field placed in the sidebar ([ADR 0044](0044-field-placement-and-derived-defaults.md))
that falls back to `firstPublishedAt`. The demo schema drops its
`published` boolean.

Scheduled publishing (`publish_at` in ADR 0009) and expiry (`unpublish_at`)
are a later increment that adds a Scheduled status and a background job to
the same panel.

## Consequences

- Existing published records get both times from their published
  revision's creation time during migration; the value is approximate.
- `createdAt` and `updatedAt` are currently Unix-second strings, which
  breaks ADR 0006. Converting them to RFC 3339 is a separate, breaking API
  change.
