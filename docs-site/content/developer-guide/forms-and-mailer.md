+++
title = "Forms and SMTP mailer"
description = "Define YAML forms, accept validated public submissions, and deliver SMTP email or webhook notifications."
weight = 5
+++

Forms are declared in `contenttypes.yaml` (or an imported YAML file) under `forms:` and reuse Seder's shared field definitions and server-side validator.

## Define a form

```yaml
forms:
  contact:
    name: Contact
    description: General enquiries from the website.
    submit_label: Send message
    confirmation: Thank you — we will reply shortly.
    honeypot: website
    notify:
      to: team@example.com
      subject: "New enquiry from {{ name }}"
      reply_to: "{{ email }}"
    webhook_url: https://hooks.example.com/seder-contact
    fields:
      name: {type: text, required: true, max_length: 120}
      email: {type: email, required: true}
      message: {type: textarea, required: true, max_length: 2000}
```

## Public REST contract

- `GET /api/v1/forms/{form_key}` — returns the public form schema (field types, labels, limits, honeypot field name, submit label) so your frontend can render the form dynamically.
- `POST /api/v1/forms/{form_key}/submissions` — validates `{ "data": { ... } }` on the server:
  - Invalid input returns `422 Unprocessable Entity` with RFC 9457 per-field errors.
  - Requests exceeding the per-IP rate limit (`10` submissions per `60s`) receive `429 Too Many Requests`.
  - Bots filling the `honeypot` field receive a silent `202 Accepted` without storing data or sending email.
  - Valid submissions are persisted to `form_submissions` (`201 Created`) and appear immediately in **Admin → Forms**.

## SMTP and webhook delivery

After saving the submission, Seder dispatches notifications asynchronously in the background so slow mail servers never block your frontend's HTTP response:

- **SMTP (`lettre`, pure Rust, rustls):** set `SMTP_HOST`, `SMTP_PORT`, `SMTP_FROM`, and optional `SMTP_USERNAME` / `SMTP_PASSWORD` / `SMTP_TLS`. `notify.subject` and `notify.reply_to` support MiniJinja template interpolation from submitted fields.
- **Webhooks:** when `webhook_url` is set, Seder sends a JSON `POST` payload containing the submission ID, form key, timestamp, and validated data.
