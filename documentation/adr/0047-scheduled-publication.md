# ADR 0047: Scheduled publication and expiry

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

[ADR 0009](0009-versioning.md) and
[ADR 0043](0043-system-publication-metadata.md) require durable publication
and expiry. An editor needs to know which saved revision will go live and
what happens if someone edits the draft again before the scheduled time.

## Options considered

### Publish whichever draft is latest when the job runs

- Benefits: later edits automatically make the release.
- Costs and risks: an incomplete or unreviewed draft can become public.

### Schedule a saved revision and apply due actions in storage

- Benefits: the editor approves a specific snapshot. Applying the pointer
  change and consuming the action in one write works across restarts and
  concurrent workers.
- Costs and risks: editors must change the schedule to select a newer draft.
  A scheduled revision remains in the history while its schedule is active.

## Decision

Store the publication and expiry deadlines as UTC Unix seconds on the
record, with the selected revision and a schedule version. Scheduling pins
the current saved draft. Later edits and Discard changes leave that
snapshot and schedule intact. Publish now and Unpublish cancel both
deadlines. Changing or cancelling a schedule checks the version shown to
the editor. Editors enter and see dates in UTC.

The API process checks for due work at startup and every five seconds.
A compare-and-update operation changes the public pointer, consumes the
deadline and advances the schedule version in one transaction. If both
deadlines passed during downtime, the worker applies expiry without making
the expired snapshot briefly public. A publication blocked by its field
validation or references records a failure for the editor to review.
Transient storage failures remain eligible for retry.

The authorised GraphQL `publicationSchedule` query reports scheduled times
and the revision for saved records, including records that are still drafts.

## Consequences

- A deadline is eligible at its UTC time. Normal processing can take up to
  one polling interval, plus database and application processing time.
- Publication metadata reflects when publication was applied. A pending
  schedule leaves the current public state visible in the editor and list.
- A failed schedule stays visible until an editor changes or cancels it.
  References are checked again before publication, including references in
  a scheduled revision that differs from the current draft.
