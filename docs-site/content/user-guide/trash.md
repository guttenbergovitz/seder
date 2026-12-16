+++
title = "Trash and recovery"
description = "Move records to the Trash, restore them as drafts, and purge them permanently."
weight = 6
+++

Deleting a record moves it to the **Trash** rather than removing it. A trashed
record disappears from the live site, the REST and GraphQL APIs, MCP and search
straight away, so nothing public can show it. Its revisions and translations
are kept until you purge it.

## Deleting a record

Select one or more records in a collection and use **Delete** in the bulk bar.
Seder unpublishes each record, cancels any scheduled publication or expiry, and
keeps a note of who deleted it. A record that another live record still references is
not moved; unlink the reference first.

## Restoring

Open **Settings → Trash** and choose **Restore**. The record comes back as a
**draft** and is never published automatically. If another record has taken its
slug in the meantime, the restore stops and the message names the clash. Rename
the other record, or change the slug, and try again.

## Deleting permanently

**Delete permanently** removes the record, its revisions and translations, and
for media items the stored file and its variants. It cannot be undone. Tick the
confirmation checkbox first. You need delete permission for the record type.

## Automatic purging

Set `TRASH_RETENTION_DAYS` to purge trashed records automatically once they have
been in the Trash for that many days. Leave it unset to keep them until someone
purges them by hand.
