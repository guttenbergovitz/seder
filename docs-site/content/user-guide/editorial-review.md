+++
title = "Editorial review"
description = "Require an approval before a content type can be published, and optionally schedule the approved revision."
weight = 7
+++

Some content needs a second pair of eyes before it goes live. A content type can
opt into an **approval workflow**. Records of that type cannot be published until a
reviewer approves the exact revision that is about to go live.

The workflow is off by default. Types without it publish exactly as before.

## Turning it on

Add `workflow: approval` to the content type in `contenttypes.yaml`:

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    workflow: approval
    fields:
      title: {type: text, required: true}
```

Who may request and who may approve is a role decision. Both are permissions, granted
per type under `permissions:` in the same file, or in the role matrix:

```yaml
    permissions:
      request_review: [editor]
      approve: [admin, senior_editor]
```

An author who requests a review does not need `publish`. A reviewer does not need to
be the author.

## The flow

1. The author saves a draft.
2. The author sends the draft for review. The record is now `in_review`.
3. A reviewer approves or rejects it, with an optional note.
4. Once approved, someone with `publish` publishes the record.

The review applies to one revision. Any save after the approval creates a new revision,
which makes the approval stale. The record then needs a fresh review before it can be
published. This means the text that goes live is always the text that was approved.

An author cannot approve their own request. The server refuses it, whatever the role.

## Publishing on approval

To skip the separate publish step, set `publish_on_approve: true` on the type. The
approval then publishes the revision straight away. This requires `workflow: approval`.

## Scheduling

Scheduled publication is allowed only for an approved revision. Setting a publish time
on a draft that is not approved is refused.

## Notifications

Seder does not send e-mail for reviews. Types with a workflow emit two webhook events,
`review.requested` and `review.decided`, so your own tooling can notify people. See
[Webhooks](/developer-guide/webhooks/).

## Current limits

Reviews are handled in the record editor, in the **Publishing** panel. The panel shows
the review state of the saved draft and the controls your role allows: request a review,
approve, or reject with a note. Publishing is blocked until the current revision is
approved. The audit log records every review action.
