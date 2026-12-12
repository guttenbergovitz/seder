# forms.yaml — specification

Status: proposed contract, not implemented. ADR 0010 records the intended
form feature; no forms parser, submission API or admin inbox currently exists.
This grammar must not be treated as an implemented contract.

Forms reuse the field machinery of `contenttypes.yaml` (ADR 0004): same
deserialisation, same validator. This document defines only the differences
and the form-specific sections.

## 1. File and loading

- Location: `forms.yaml` at the project root, path overridable via
  configuration. Absent file = no forms, not an error.
- Parsed once at startup alongside `contenttypes.yaml`; any error aborts
  startup with a precise diagnostic. Unknown keys are errors.
- Form keys: lowercase, snake_case, unique (`contact`, `newsletter`).

## 2. Top-level structure

```yaml
forms:
  <form_key>: <Form>
```

A form is **not** a record type: no revisions, no localisation (v1), no
schema.org mapping. Submissions are stored per form (§6).

## 3. Form definition

```yaml
contact:
  name: Contact form            # required, display name
  description: Shown in the admin submissions inbox.   # optional
  fields: { ... }               # required, at least one field
  confirmation: { ... }         # required, see §5
  handlers: { ... }             # optional, see §6
  spam: { ... }                 # optional, see §7
  submissions: { ... }          # optional, see §8
```

## 4. Fields

Subset of the content field types (`reference/contenttypes-yaml.md` §5),
with form-specific keys added:

| Type      | Notes                                                        |
|-----------|--------------------------------------------------------------|
| `text`    | `max_length`, `pattern`                                      |
| `textarea`| `max_length`                                                 |
| `email`   | format-validated                                             |
| `url`     | format-validated                                             |
| `tel`     | form-only type; loose format validation (digits, `+`, `-`, spaces) |
| `integer` | `min`, `max`                                                 |
| `float`   | `min`, `max`                                                 |
| `boolean` | a single checkbox                                            |
| `select`  | `options: [..]` required; `multiple: bool`; `display: dropdown \| radio \| checkboxes` is a rendering hint for consumers |
| `date`    | ISO 8601 date                                                |
| `file`    | upload; `max_size` (bytes), `accept` (MIME types or extensions) |

Common keys per field:

```yaml
email:
  type: email
  label: Your email       # optional, humanised name otherwise
  required: true          # optional, default false
  placeholder: name@example.com   # optional, form-only
  default: ""             # optional, must validate
  help: We reply within two days. # optional
```

Excluded from forms (v1): `slug`, `markdown`, `html`, `image`, `relation`,
`set`, `repeater`, `block`. Structural and content-presentation types have
no place in a public submission contract.

Field names: lowercase, snake_case, unique per form. Reserved: `id`,
`submitted_at`, `status`, and the honeypot field name (§7).

## 5. Confirmation

Exactly one of:

```yaml
confirmation:
  message: Thank you — we will be in touch.   # consumer displays this
```
```yaml
confirmation:
  redirect: https://example.com/thanks        # consumer navigates
```

The confirmation is part of the API response to a successful submission and
of the public form definition.

## 6. Handlers

Executed in order after a valid submission. Handler failure does not roll
back the stored submission; failures are logged and surfaced in the admin.

```yaml
handlers:
  email:
    - to: office@example.com          # string or list; may interpolate
      subject: "Contact: {{ name }}"  # {{ field_name }} interpolation
      reply_to: "{{ email }}"         # optional
  webhook:
    - url: https://crm.example.com/intake   # POST, JSON body
      headers:
        Authorization: Bearer ${CRM_TOKEN}  # env interpolation
```

Rules:

- `{{ field_name }}` may reference only fields declared in the same form.
  Unknown placeholders are startup errors.
- `${VAR}` references environment variables; undefined variables are
  startup errors. Secrets never appear in the API.
- The webhook body: `{ "form": "<form_key>", "submitted_at": "...",
  "data": { ...field values } }`.

## 7. Spam protection

```yaml
spam:
  honeypot: true                       # default true
  rate_limit:
    requests: 5                        # per window, per client IP
    window: 60s
  captcha:
    provider: turnstile                # turnstile | recaptcha
    site_key: ${TURNSTILE_SITE_KEY}
```

- Honeypot: the public definition includes a generated field name
  (`_hp_<random per form>`). Any submission carrying a value for it is
  accepted with a fake success and discarded — bots must not learn.
- Rate limit defaults to `5 / 60s` per IP per form when omitted.
- Captcha: the consumer obtains a token from the provider widget and sends
  it as `captcha_token`; the server verifies it with the provider. The
  secret key is server configuration, never in YAML beyond env references.

## 8. Submissions

```yaml
submissions:
  store: true                 # default true; false = handlers only
  retention_days: 90          # optional; omitted = kept indefinitely
```

- Stored submissions carry: `id`, `submitted_at` (RFC 3339), `status`
  (`unread` | `read`), field values, uploader IPs are **not** stored.
- A scheduled job deletes submissions older than `retention_days` (PII).
- File uploads are stored in a **private storage zone**, never in the
  media library: no public URL, access only via an authenticated endpoint
  bound to the submission (ADR 0014). Deleting a submission deletes its
  files.

## 9. API contract

- `GET /api/v1/forms/{key}` — public definition: fields (with labels,
  placeholders, options, validation constraints), confirmation, honeypot
  field name, captcha provider and site key when configured. Never:
  handlers, rate limits, secrets.
- `POST /api/v1/forms/{key}/submissions` — body: field values plus
  `captcha_token` when configured. `201` with `{ "id": ..., "confirmation":
  ... }` on success; `422` as RFC 9457 problem details with a per-field
  `errors` map.
- Submissions administration (list, detail, mark read, CSV export) is
  authenticated, under `/api/v1/forms/{key}/submissions`, and consumed by
  the admin panel.

## 10. Startup validation rules

The registry rejects the file when any of the following holds:

1. Unknown field type, unknown key, unknown option.
2. Duplicate form key; field name colliding with reserved names.
3. `select` without `options`, or `default` failing validation.
4. Both or neither of `confirmation.message` / `confirmation.redirect`.
5. Handler placeholders or env references failing §6 rules.
6. `captcha.provider` without `site_key`; unknown provider.
7. `rate_limit.requests` below 1; `retention_days` below 1.

## 11. Complete example

```yaml
forms:
  contact:
    name: Contact form
    description: General enquiries from the site footer.
    fields:
      name: { type: text, required: true, max_length: 120 }
      email: { type: email, required: true, placeholder: name@example.com }
      topic:
        type: select
        required: true
        display: radio
        options: [support, sales, press]
      message: { type: textarea, required: true, max_length: 2000 }
      attachment: { type: file, accept: [".pdf", ".png"], max_size: 5242880 }
      consent: { type: boolean, required: true, label: I accept the privacy policy }
    confirmation:
      message: Thank you — we reply within two working days.
    handlers:
      email:
        - to: office@example.com
          subject: "Contact form: {{ topic }} from {{ name }}"
          reply_to: "{{ email }}"
      webhook:
        - url: https://crm.example.com/intake
          headers: { Authorization: Bearer ${CRM_TOKEN} }
    spam:
      honeypot: true
      rate_limit: { requests: 5, window: 60s }
      captcha: { provider: turnstile, site_key: ${TURNSTILE_SITE_KEY} }
    submissions:
      store: true
      retention_days: 90

  newsletter:
    name: Newsletter signup
    fields:
      email: { type: email, required: true }
    confirmation:
      redirect: https://example.com/subscribed
    handlers:
      webhook:
        - url: https://mailer.example.com/subscribe
    submissions:
      store: false
```
