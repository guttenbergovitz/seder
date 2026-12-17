# ADR 0085: Editorial approval and scheduled revisions

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

Seder already keeps every save as a revision, separates the draft from the published
snapshot, restores an older revision as a new draft, and rejects stale saves with
`409 Conflict` (ADR 0029 and the revision work that followed). Editors can schedule
publication and expiry of a saved revision from the admin interface.

Three gaps remain for teams that publish on a schedule:

1. **No approval step.** Anyone who may publish can publish. A project with a
   reviewer, a legal check or a client sign-off has no way to record that approval.
2. **Scheduling is admin-only.** GraphQL exposes `publicationSchedule` as a read
   query, with no mutation to set or clear a schedule. REST has no scheduling endpoint.
   Agents and integrations cannot plan a launch.
3. **No link between approval and what goes live.** Without a rule, a revision could be
   approved, then edited, then published without the approval covering the final text.

The assessment document still lists restore and optimistic concurrency as absent. They
are implemented; that section needs updating separately.

## Decision

### Approval is opt-in per record type

```yaml
collections:
  press_releases:
    name: Press releases
    singular_name: Press release
    workflow: approval
```

Without `workflow: approval`, behaviour is unchanged: a user with publish permission
publishes directly. This keeps the simple path simple and avoids a breaking change.

### States

A record of an approval-enabled type moves through these states for its current draft:

| State | Set by | Meaning |
| --- | --- | --- |
| `draft` | any user with update permission | Editable. Not approved. |
| `in_review` | author, with `request_review` | Frozen revision awaiting a decision. |
| `approved` | a user with `approve` permission, other than the author | That exact revision is approved. |
| `rejected` | a reviewer | Returns to `draft` with a note. |

Publishing an approval-enabled record requires `approved` for the same revision. A user
with `publish` permission cannot publish an unapproved revision.

### Approval binds to a revision

An approval records the revision number it covers. Any later save creates a new revision
and clears the approval. This is the rule that stops an approved text from being changed
and published unreviewed.

### Permissions

Two actions are added to the existing matrix (ADR 0078): `approve` and `request_review`.
Built-in roles: `editor` may request review, `admin` may approve. Custom roles set them
per type. The author of a revision cannot approve it. This is enforced in the service
layer, not only in the UI.

### Scheduling of approved revisions

A schedule attaches to a revision, as it does today. For an approval-enabled type, a
schedule may be set only when the revision is `approved`. Moving the record to a new
revision removes its schedule, so an approved schedule never publishes new text.

Schedules are set and cleared through new mutations and endpoints:

- GraphQL: `setPublicationSchedule(id, publishAt, unpublishAt)` and
  `clearPublicationSchedule(id)`, both requiring a token with `publish` permission.
- REST: `PUT` and `DELETE` on `/api/v1/content/{type}/{id}/schedule`.

Times are UTC, RFC 3339. The `publicationSchedule` query and `publication_schedule`
error field remain as they are.

### Audit and webhooks

Approve, reject, request review, schedule and clear schedule each write an audit event.
No new webhook event is added in this decision; `record.published` continues to fire
when a scheduled publication runs.

## Consequences

- Teams with a review step get an enforceable record of who approved what, and of the
  exact text that was approved.
- Integrations can plan launches without the admin interface.
- More permissions and states to test. The approval rules need tests at the service
  layer, including the self-approval refusal and the clearing of approval on edit.
- Records of types without `workflow: approval` are unaffected.

## Out of scope

- Multi-step approval chains and parallel reviewers. One approval per revision for now.
- Email or chat notifications on review requests. Webhooks cover integrations.
- Comments threaded on a revision. A rejection carries one note.

## Implementation slices

1. Service-layer state and revision binding, with tests.
2. Permissions `approve` and `request_review` in the matrix and in YAML.
3. Admin interface: review panel and buttons, reusing the existing shared primitives
   (`documentation/design-system/`).
4. GraphQL and REST scheduling mutations and endpoints.
5. Documentation: user guide for approval, reference for the new fields and endpoints.

Slices 1 and 2 are required before 3. Slice 4 is independent and can land first.

## Amendment (2026-12-17): publication is a separate step

Approval and publication are separate decisions, as in Drupal's content moderation and
WordPress's pending-review flow. An approver approves a revision; a user with `publish`
permission publishes it. Approval alone does not publish.

- Default: approval does not publish. A publish action is required afterwards.
- Opt-in: `publish_on_approve: true` on the type makes approval publish the same revision.
  Use it when the reviewer is always the publisher.
- Scheduling an approved revision works the same either way.

Optional features, each off by default:

- **Assignment.** A record may name one reviewer. Without an assignment, any user with
  `approve` permission for the type may decide.
- **Notifications.** Two webhook events, `review.requested` and `review.decided`, are
  emitted only for types with `workflow: approval`. No e-mail is sent by Seder.
