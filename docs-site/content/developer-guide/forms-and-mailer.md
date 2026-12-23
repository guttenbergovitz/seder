+++
title = "Forms, e-mail and form webhooks"
description = "Declare public forms in YAML, accept validated submissions over REST, protect them from spam, and forward them by SMTP or webhook."
weight = 6
+++

A form lets a public frontend send structured input (an enquiry, a registration,
a piece of feedback) to Seder without a separate backend. You declare the form in
YAML under `forms:`. Seder then validates submissions with the same field types and
validator it uses for content, stores them, shows them in **Admin → Forms**, and
can forward them by e-mail or webhook.

## Declare a form

```yaml
forms:
  contact:
    name: Contact enquiries
    description: General enquiries from the public website.
    submit_label: Send message
    confirmation: Thank you. We will reply within two working days.
    honeypot: website
    webhook_url: https://hooks.example.com/seder-contact
    webhook_secret: ${CONTACT_WEBHOOK_SECRET}
    notify:
      to: [team@example.com, triage@example.com]
      subject: "New enquiry from {{ name }}"
      reply_to: "{{ email }}"
    fields:
      name: {type: text, required: true, max_length: 120}
      email: {type: email, required: true}
      topic:
        type: select
        required: true
        options:
          general: General question
          press: Press and media
          support: Technical support
      message: {type: textarea, required: true, max_length: 2000}
```

Form definitions reject unknown keys at startup, as content types do.

### Form options

| Key | Default | Purpose |
| --- | --- | --- |
| `name` | required | Title in the Admin inbox and the public schema. |
| `description` | unset | Summary in the public schema. |
| `submit_label` | `Submit` | Suggested button label for your frontend. |
| `confirmation` | unset | Message returned after a valid submission. |
| `honeypot` | unset | Name of a hidden field that bots tend to fill in. See [Spam protection](#spam-protection). |
| `retention_days` | unset | Recorded in the schema for your own retention policy. Seder does not delete submissions by itself. |
| `inbox_roles` | editors and administrators | Role slugs that may read and export this form's submissions in the admin inbox. Administrators always may. Viewers are excluded unless listed. Each slug must be lowercase letters, digits, `-` or `_`. The form is hidden from the menu of any role not listed. Startup warns about a slug that matches no role. |
| `webhook_url` | unset | Receives a JSON `POST` for each valid submission. |
| `webhook_secret` | unset | Optional HMAC-SHA256 signing secret (literal or `${ENV_VAR}`) for `webhook_url`, sending `X-Seder-Signature` and `X-Seder-Signature-V2`. |
| `notify` | unset | E-mail settings, below. |
| `fields` | required | The fields, using the standard [field types](@/developer-guide/field-types.md). |

### `notify` options

| Key | Default | Purpose |
| --- | --- | --- |
| `to` | `SMTP_DEFAULT_TO` | Recipient addresses. |
| `subject` | derived from the form name | MiniJinja template filled from the submitted values. |
| `reply_to` | unset | MiniJinja template for the `Reply-To` header. |

## The public contract

### Read the schema

```sh
curl https://cms.example.com/api/v1/forms/contact
```

The response has the form's `key`, `name`, `description`, `submit_label`,
`confirmation`, `honeypot` and its fields, with types, labels, options and limits.
Use it to build the form and to show hints, but never as your only check. The
server validates again on submission.

### Submit

```sh
curl -X POST https://cms.example.com/api/v1/forms/contact/submissions \
  -H 'Content-Type: application/json' \
  -d '{
    "data": {
      "name": "Ada Lovelace",
      "email": "ada@example.com",
      "topic": "general",
      "message": "Hello from the website."
    }
  }'
```

| Status | Meaning |
| --- | --- |
| `201 Created` | The submission is valid and stored. E-mail and webhook delivery start in the background. |
| `202 Accepted` | The honeypot field had a value. Nothing is stored or sent. The response looks like success, so bots learn nothing. |
| `404 Not Found` | No form with that key is declared. |
| `422 Unprocessable Entity` | Validation failed. The body is an RFC 9457 problem document with the errors for each field. |
| `429 Too Many Requests` | The rate limit was reached. See [Rate limiting](#rate-limiting). |

## Spam protection

- **Honeypot.** Give `honeypot` a field name that your form hides with CSS. Humans
  leave it empty. A bot that fills it gets a silent `202`.
- **Rate limiting.** At most 10 submissions per form in any 60-second window, per
  client address. Seder keeps these counters in memory.
- **Validation.** Every field goes through the same validator as content, including
  length, format and option limits. Unknown fields are rejected.

### Rate limiting

Seder limits by the client's address. That is the TCP peer, unless the peer is listed
in `TRUSTED_PROXIES`. A listed peer's `X-Forwarded-For` (first entry) or `X-Real-IP`
header is used instead. Two consequences follow:

- **Behind a reverse proxy,** list the proxy in `TRUSTED_PROXIES` and have it overwrite
  those headers. Without this, every visitor shares the proxy's address and one bucket.
- **Without a proxy,** leave `TRUSTED_PROXIES` unset. Clients cannot choose their address
  by setting a header.

## E-mail

After a valid submission is stored, Seder sends the e-mail in the background, so a
slow mail server never delays the response. Set the SMTP variables in
[Configuration](@/getting-started/configuration.md#mail-forms) to turn it on.

If `SMTP_HOST` is not set, submissions are still stored and shown in **Admin →
Forms**. Only the e-mail is skipped.

## Webhooks

When `webhook_url` is set, Seder posts this JSON to it for each valid submission:

```json
{
  "event_id": "4e81d0a29f6c47b1a0c58e3b7d1f2a90",
  "event": "form.submitted",
  "form": "contact",
  "submission": {
    "id": "0194f1c2-…",
    "submitted_at": "2026-12-23T14:30:00Z",
    "data": { "name": "Ada Lovelace", "email": "ada@example.com", "topic": "general", "message": "Hello from the website." }
  }
}
```

Set `webhook_secret` (literal or `${ENV_VAR}`) to sign form webhooks with the same
`X-Seder-Signature`, `X-Seder-Timestamp`, and `X-Seder-Signature-V2` headers used by
content lifecycle webhooks. See [Webhooks](@/developer-guide/webhooks.md).

## The Admin Forms Inbox

Each form has a page under **Admin → Forms**. Submissions are either **unread** or
**read**. Open one in the drawer, then mark it read or unread. Filter by status,
and export the current view to CSV from `/admin/forms/{key}/export.csv`. For the
editorial workflow, see [Forms inbox](@/user-guide/forms-inbox.md).
