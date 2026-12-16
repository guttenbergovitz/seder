+++
title = "Forms and SMTP mailer"
description = "Complete reference for YAML forms, server-side validation, spam protection, SMTP email, webhooks, and the Admin Forms Inbox."
weight = 6
+++

Forms let consuming frontends submit structured user input — contact enquiries, event registrations, feedback, or applications — without adding a separate backend service. Forms are declared in `contenttypes.yaml` (or an imported file) under `forms:` and reuse Seder's shared [field types](@/developer-guide/field-types.md) and server-side validator.

## Define a form in YAML

```yaml
forms:
  contact:
    name: Contact enquiries
    description: General enquiries from the public website.
    submit_label: Send message
    confirmation: Thank you — we will reply within two working days.
    honeypot: website
    retention_days: 365
    notify:
      to:
        - team@example.com
        - triage@example.com
      subject: "New enquiry from {{ name }}"
      reply_to: "{{ email }}"
    webhook_url: https://hooks.example.com/seder-contact
    fields:
      name: {type: text, required: true, max_length: 120}
      email: {type: email, required: true}
      topic:
        type: select
        required: true
        options:
          general: General question
          press: Press & media
          support: Technical support
      message: {type: textarea, required: true, max_length: 2000}
```

## Form options reference

Every entry under `forms:` accepts the following keys (`deny_unknown_fields` applies):

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `name` | string | required | Human-readable form title shown in the Admin Forms Inbox and public schema endpoint. |
| `description` | string | unset | Optional summary exposed in the public schema endpoint. |
| `submit_label` | string | `"Submit"` | Suggested submit button label for consuming frontends. |
| `confirmation` | string | unset | Confirmation message returned to the client after a valid submission. |
| `honeypot` | string | unset | Optional hidden trap field name. If a client submits a non-empty value for this key, Seder returns a silent `202 Accepted` without storing data or sending notifications. |
| `retention_days` | integer | unset | Documented retention period in days for operational hygiene. |
| `notify` | map | unset | Email notification settings (see table below). |
| `webhook_url` | string | unset | Optional HTTP(S) URL that receives an asynchronous JSON `POST` on every valid submission. |
| `fields` | map | required | Ordered map of field definitions using Seder's standard [field types](@/developer-guide/field-types.md). |

### `notify:` options

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `to` | list of strings | `SMTP_DEFAULT_TO` | One or more recipient email addresses. |
| `subject` | string | derived from form name | MiniJinja template interpolated with submitted field values (for example `"Enquiry from {{ name }}"`). |
| `reply_to` | string | unset | MiniJinja template for the `Reply-To` header (for example `"{{ email }}"`). |

## Public REST contract

### 1. Fetch form schema

```sh
curl https://cms.example.com/api/v1/forms/contact
```

Returns the public definition (`key`, `name`, `description`, `submit_label`, `confirmation`, `honeypot`, and `fields` with types, labels, options, and validation limits) so your frontend can render matching inputs and client-side hints.

### 2. Submit a form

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

### Response codes and protections

| Status | Meaning |
| --- | --- |
| `201 Created` | Submission validated and saved to `form_submissions`; SMTP and webhook notifications queued in the background. |
| `202 Accepted` | The configured `honeypot` field was filled. Returned silently to avoid tipping off bots; nothing is stored or emailed. |
| `404 Not Found` | No form with that key is declared in `contenttypes.yaml`. |
| `422 Unprocessable Entity` | Validation failed. Returns an RFC 9457 Problem Details JSON body listing per-field errors. |
| `429 Too Many Requests` | The caller exceeded the per-IP rate limit (`10` submissions per `60` seconds). |

## Asynchronous SMTP and webhook delivery

After persisting a valid submission, Seder dispatches notifications in a background task so slow mail servers or downstream webhooks never block your frontend's HTTP response:

- **SMTP mailer (`lettre`, pure Rust, rustls):** enable by setting `SMTP_HOST`, `SMTP_PORT`, `SMTP_FROM`, and optional `SMTP_USERNAME` / `SMTP_PASSWORD` / `SMTP_TLS` (`starttls`, `tls`, or `none`). See [Configuration](@/getting-started/configuration.md#smtp-mailer-forms-notifications).
- **Webhooks:** when `webhook_url` is configured, Seder sends a JSON `POST` payload containing the submission `id`, `form_key`, `submitted_at` timestamp, and validated `data` object.

{% notice() %}
If `SMTP_HOST` is unset, submissions are still validated, saved to the database, and visible in **Admin → Forms** without failing the HTTP request.
{% end %}

## Managing submissions in Admin

All accepted submissions appear under **Admin → Forms** (the Forms Inbox), where authorised editors can filter by form, inspect individual entries in a slide-over drawer, mark submissions as read or archived, and export filtered rows to CSV. See [Forms inbox](@/user-guide/forms-inbox.md) for the editorial workflow.
