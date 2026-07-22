# 10. Forms and submissions

- Status: accepted
- Date: 2026-07-22
- Amended by: ADR 0014 (uploads go to private storage, not the media
  library)

## Context

A CMS without a form story pushes every contact form to external SaaS.
The research (`research/forms.md`) compared Drupal Webform, Payload
form-builder, Wagtail contrib.forms, Statamic and Grav forms, and found:
a form definition is a subset of a content type definition; everyone stores
submissions as queryable records; the essential handler set is email +
webhook; conditionals and multi-step are the complexity cliff.

## Decision

Forms are a core feature, code-defined in YAML:

- A `forms:` grammar (separate file, `reference/forms-yaml.md`) reusing the
  field type subset from `contenttypes.yaml` plus form-specific options
  (placeholder, choices). Definitions deserialise into the same typed field
  structures.
- **Server-side validation of submissions uses the same validator** as
  content — the `schema` crate's second customer. The definition on the
  server is the only validation authority; consumers may add client-side
  checks for UX.
- Headless contract: `GET /api/v1/forms/{key}` exposes the definition for
  consumer-side rendering; `POST /api/v1/forms/{key}/submissions` accepts
  submissions, validated, with RFC 9457 errors per field.
- Submissions are stored records (per-form store), queryable and
  exportable (CSV), with read/unread status. Retention and deletion of
  submissions are configurable (PII concern).
- Handlers v1: email notification (template interpolation), webhook
  (POST payload to URL), confirmation message. Spam protection: honeypot
  field + rate limiting on the submission endpoint; a captcha verification
  hook (Turnstile/reCAPTCHA) as configuration.

## Consequences

- Forms do not participate in revisions or localisation v1; labels may be
  localised later via the same mechanism as content fields.
- Rejected: UI-built forms (contradicts ADR 0004); handler/plugin
  extensibility (ADR: no plugin system); conditional logic and multi-step
  wizards — deferred to the roadmap, grammar must not preclude them.
- The admin needs a submissions inbox (list, detail, export, mark read) —
  added to admin scope.
