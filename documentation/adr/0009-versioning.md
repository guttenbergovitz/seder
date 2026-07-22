# 9. Versioning model

- Status: accepted
- Date: 2026-07-22
- Amended by: ADR 0013 (a revision snapshot includes all locale overlays)

## Context

Versioning is an explicit requirement, and Bolt has none. Two proven models:

- **Snapshot revisions with a live pointer** — every save stores a full JSON
  snapshot; publishing points the record at a revision. Wagtail
  (`revisions.py:89-115`) and Payload (parallel `_versions` store, with
  drafts, autosave and `maxPerDoc` retention).
- **Named parallel versions** — independent named deltas promoted to the
  main record. Directus. Heavier; solves editorial branching we do not need
  now.

## Decision

Snapshot revisions:

- Every save of a record creates a revision: `(record_id, snapshot JSON,
  created_at, author_id)`.
- A record has a pointer to its **published revision**; the latest revision
  may be newer (that is the draft). Publishing moves the pointer.
- The API serves the published revision by default; `?draft=true` serves the
  latest revision to authorised clients.
- Any revision can be restored; restore creates a new revision, never
  rewrites history.
- **Retention**: `max_revisions` per type (default: unbounded; recommended
  value set per deployment). Autosave revisions are marked and pruned first.
- **Scheduled publishing**: optional `publish_at` on a record; a job
  publishes due records. Field name and mechanism follow Wagtail's
  `go_live_at`.

## Consequences

- Drafts need no separate storage — they are simply revisions beyond the
  published pointer.
- Revision history is uniform across all three record kinds (ADR 0007).
- Rejected: named parallel versions (Directus) — listed on the roadmap as a
  possible layer over linear revisions; moderation workflows (states,
  transitions, assignment) — deferred, requires the same revision base;
  diffing UI — admin scope, later milestone.
- Storage cost is bounded by retention; snapshots of large block fields are
  the dominant term, acceptable at CMS scale.
