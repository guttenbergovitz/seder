+++
title = "Forms inbox"
description = "Review submitted enquiries, filter by read status, and export CSV reports."
weight = 5
+++

Every form declared under `forms:` in `contenttypes.yaml` appears automatically under **Forms** in the sidebar.

## Triaging submissions

Open a form inbox (for example `/admin/forms/contact`) to see:

- **Summary metrics:** Total submissions, Unread count, and Read count.
- **Status filter:** switch cleanly between **All**, **Unread**, and **Read**.
- **Detail drawer:** click **View** on any row to read the full submission in a slide-over drawer, mark it as **Read** or **Unread**, or delete it permanently.

## Exporting to CSV

Click **Export CSV** in the top-right page actions to download all submissions for that form (preserving field order from `contenttypes.yaml`, with CSV formula-injection protection built in).
