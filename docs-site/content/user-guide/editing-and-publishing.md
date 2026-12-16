+++
title = "Editing and publishing"
description = "Work with rich text, typed blocks, inline drawers, drafts, schedules, and revision history."
weight = 2
+++

Every content type's editor is generated directly from `contenttypes.yaml` with server-side validation as the single authority.

## Layouts: tabs or collapsible sections

Depending on the content type's `admin.layout`, field groups appear either as **tabs** (`tabs`) or stacked **collapsible sections** (`sections`). If a validation error occurs inside a closed tab or collapsed section, Seder automatically opens it and highlights the exact field.

## Inline media and related records

You do not need to leave an article to upload an image or create a missing category term:

- **Media picker drawer:** click **Choose** on any `image` or `file` field (or insert an image in rich text) to upload a new file directly or search the existing library without losing unsaved edits.
- **Related record drawer:** click **Create new** next to a relation picker to create a related term or component inline and select it immediately.

## Drafts, publishing, and scheduling

Seder separates **Draft**, **Published**, and **Changed** states:

- **Draft:** saved privately; never returned by public REST or GraphQL reads.
- **Published:** the live snapshot matches the latest draft revision.
- **Changed:** a published version stays live while you work on newer draft edits.

From the collapsible **Publishing** rail you can:

1. **Save draft** or **Publish** immediately.
2. **Schedule** a specific saved revision to publish or expire at an exact UTC date and time.
3. **Preview** the resolved API payload before publishing.
4. **Discard changes** to revert the draft to the currently published snapshot, or **Unpublish** to take the record offline.

## Revision history

Every save creates an immutable revision. Open **Revision history** below the editor to inspect earlier revisions and restore any previous version as a new draft (history is never overwritten).
