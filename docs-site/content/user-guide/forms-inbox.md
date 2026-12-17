+++
title = "Forms inbox"
description = "Review form submissions, filter them by read status, mark and delete them, and export them to CSV. What the inbox shows, what it limits, and what to check before opening an export."
weight = 5
+++

Every form declared under `forms:` in `contenttypes.yaml` has its own inbox, listed under
**Forms** in the sidebar. A form called `contact` opens at `/admin/forms/contact`.

Submissions are stored whether or not e-mail notification works. The inbox is where you
read them.

## Reading the inbox

The header shows three counts: **Total**, **Unread** and **Read**.

Use the filter to show **All**, **Unread** or **Read** submissions. The filter is kept in the
address, so a link to "unread" submissions can be bookmarked.

The list shows the newest submission first. The inbox shows at most **200** submissions. It
does not paginate. For older submissions, use the CSV export.

## Opening a submission

Choose **View** on a row. The submission opens in a drawer with every field, in the order
the form declares them, and its submission time.

In the drawer you can:

- mark it **Read** or **Unread**,
- delete it. Deleting a submission removes it. Check the deletion before you confirm, since
  Seder does not keep a copy.

Marking a submission changes only its read status. It does not change the form, the record
or anything else.

## Exporting to CSV

Choose **Export CSV** to download the form's submissions.

- The file has one row per submission, up to **10,000** rows.
- The first columns are `id`, `status` and `submitted_at`. They are followed by one column
  per form field, in the declared order.
- Values containing commas, quotes or line breaks are quoted.

{% notice() %}
**Warning: spreadsheet formulas.** The export does not neutralise cells that begin with
`=`, `+`, `-`, `@`, a tab or a carriage return. Form input is public. A submission that
begins with `=HYPERLINK(...)` can become a live formula when an administrator opens the
file in a spreadsheet application. Until this is fixed, open exports in a plain-text editor
or import them without evaluating formulas, and do not trust a value that looks like a
formula. Tracked as a P1 issue.
{% end %}

## Permissions

You must be signed in to open an inbox. Changing a submission's read status needs the
**update** permission; without it, the status buttons are not shown. See
[Accounts, roles and permissions](@/user-guide/accounts-and-roles.md).

## Related

- How submissions are received, validated and rate-limited: [Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md).
- The public form endpoint: [REST API: forms](@/developer-guide/rest-api.md#forms).
