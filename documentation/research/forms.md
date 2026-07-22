# Findings: form builders

Scope: form builders in the reviewed ecosystems, for a headless form feature:
definition, rendering contract, submission handling, spam protection.

## Drupal Webform

Reference: [drupal.org/project/webform](https://www.drupal.org/project/webform)
(the user's pointer; the module is the category's ceiling).

- Forms are **YAML-editable config**: every form has a source view; elements
  are a typed tree with properties, validation and defaults.
- ~60+ element types, **conditional logic** (show/require/disable per state),
  **multi-step wizard pages**, computed tokens.
- **Handlers** executed on submission: email, remote post, and custom PHP;
  multiple handlers per form, themselves conditionally triggered.
- Submissions stored as entities: search, per-user drafts, **export (CSV)**,
  access control, per-form submission limits and scheduling.
- Spam: honeypot, timed submission checks, CAPTCHA integration.

The power is real; so is the cost — Webform is one of the largest Drupal
modules. Most of its mass lives in conditionals, wizards and handler
extensibility.

## Payload form-builder plugin

Verified: `packages/plugin-form-builder/src/collections/Forms/`.

- Forms are **UI-built content** (a `forms` collection): `title`, `fields`,
  `submitButtonLabel`, `confirmationType` (message/redirect), `emails`
  with `emailTo`/`cc`/`bcc`/`replyTo`/`subject` supporting template
  interpolation (`replaceDoubleCurlys`).
- Field types (`Forms/fields.ts`): `text`, `textarea`, `number`, `email`,
  `checkbox`, `radio`, `select`, `date`, `state`, `country`, `message`
  (static text), `upload`, `payment`.
- Submissions are a `form-submissions` collection — ordinary records,
  inheriting Payload's auth and admin.
- No conditionals, no multi-step, no spam protection beyond what the
  consumer adds.

## Wagtail contrib.forms

Verified: `wagtail/contrib/forms/` present in source.

- Form content on page models (`AbstractFormField`): field type, label,
  required, choices — editor-built, stored per page.
- Submissions in a `FormSubmission` table, listing + CSV export in admin,
  optional email on submit.
- No conditionals or wizards.

## Statamic and Grav

- **Statamic**: forms defined by **blueprints** (the same YAML grammar as
  content), submissions stored as flat files, email notifications,
  honeypot built in. The cleanest proof that a form is a near-subset of a
  content type definition.
- **Grav form plugin**: forms declared in page frontmatter YAML; an
  **actions pipeline** (save, email, redirect, message) runs on submit.
  Code-defined end to end; no submission admin in core.

## Convergent findings

1. **A form definition is a subset of a content type definition**: named
   fields, types, required, options, defaults. Statamic builds forms on its
   content blueprint grammar unchanged.
2. **Everyone stores submissions as queryable records with export.**
   Payload gets admin/auth for free by making submissions ordinary records.
3. **The essential handler set is small**: email + webhook/redirect cover
   nearly all real use; Webform's handler extensibility is where complexity
   explodes.
4. **Conditionals and multi-step are the complexity cliff.** Payload and
   Wagtail ship without them and cover the mainstream.
5. **Spam protection is table stakes**: honeypot at minimum, rate limiting
   and a captcha hook for public endpoints.

## Implications for this project

- Forms are **code-defined in YAML** (consistent with ADR 0004), reusing the
  field grammar subset and — critically — the same validator. Server-side
  submission validation is the `schema` crate's second customer.
- Headless contract: `GET /api/v1/forms/{key}` returns the definition for
  consumer-side rendering; `POST` to the same path submits, validated
  server-side against the definition.
- Submissions are stored records (built-in per-form store), exportable,
  with read/unread status; PII handling (retention, deletion) is a stated
  concern, not an afterthought.
- Handlers v1: email + webhook + confirmation message. Conditionals and
  multi-step: deferred, roadmap.
