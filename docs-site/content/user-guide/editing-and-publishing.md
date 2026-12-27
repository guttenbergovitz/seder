+++
title = "Editing and publishing"
description = "Create and edit records, save drafts, publish, discard, unpublish, schedule, preview, duplicate, and restore earlier revisions."
weight = 2
+++

Every record has a **draft**, which is what you edit, and possibly a **published** version,
which is what the public API serves. Saving changes the draft. Publishing copies the draft
to the published version. The two stay separate until you publish.

## Creating a record


Open the type in the sidebar, then choose **New record**. A new record starts as a draft and
is not public until you publish it.

Fill in the fields in the editor. The editor checks each value against the schema as you
work, and reports the same messages the API would return on save. See [Field types](@/developer-guide/field-types.md).

## Dates and times

- A date field may ask for a whole date, a month (`2027-05`) or only a year. Where the browser
  has no month picker, type the month in that form.
- A date-time field shows its time zone beside the label. Enter local time in that zone; with
  no zone shown it is **UTC**. A time skipped when the clocks go forward is refused.
- When a field must not come before another, such as an end before its start, saving tells you
  which one to correct.

Record lists and publication schedules show UTC.

## Saving and publishing

{{ screenshot(src="editor.png", alt="An article open in the editor, with the Publishing panel on the right showing Published status and the Schedule and Manage publication actions") }}

| Action | Button | Effect |
| --- | --- | --- |
| Save a draft | **Save draft** (or **Save changes**) | Creates a revision of the draft. The published version is unchanged. |
| Publish a new record | **Publish now** | Publishes the draft. |
| Publish changes | **Publish changes** | Publishes the current draft over a published record. Shown when the draft differs from the published version. |
| Discard changes | **Discard changes** | Restores the draft to the published version. Earlier revisions are kept. |
| Unpublish | **Unpublish** | Takes the record off the public API. The draft is kept. |

Keyboard shortcuts: **Ctrl+S** (or **⌘S**) saves the draft, and **Ctrl+Enter** (or **⌘Enter**)
publishes. The editor warns you before you leave a page with unsaved changes.

A record is **Draft** when it has never been published, **Published** when the draft matches
the published version, and **Changed** when the published version is older than the draft.

## Scheduling

Open **Publication schedule** in the publishing panel. Set **publish at**, **unpublish at**
or both. Times are UTC. The schedule attaches to the revision you are looking at. Seder
publishes or unpublishes at the set time, and checks the content against the rules at that
moment.

If a scheduled action cannot run, the schedule shows the reason. For example, a field may now
be required and empty. Fix the content, then schedule again. **Cancel schedule** clears it.

## Previewing

**Preview** opens the draft through a signed link that expires after 15 minutes by default.
The link shows the draft as your frontend would receive it, and needs no account. Share it
only with people who may see the draft.

## Revision history

Every save creates a revision. **Revision history** lists them, with the time and the author.
Choose a revision to see its content, then **Restore revision** to make it the draft. Restoring
never publishes; publish afterwards if you want the restored text live. Earlier revisions are
never overwritten.

## Duplicating

**Duplicate** creates a new draft with the same values. Seder appends `-copy-` and six
characters from the original ID to the slug, so the copy does not clash with the original.
Change the slug before you publish. Singletons and media items cannot be duplicated.

## Deleting

**Delete** moves the record to the Trash. It is unpublished and leaves search. You can restore
it from **Settings → Trash**. See [Trash and recovery](@/user-guide/trash.md).
