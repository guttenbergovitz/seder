# ADR 0054: Field labels, help and editor visibility

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

The admin derives every field label from its schema key (`publication_date`
becomes "Publication date") and offers no help text. Renaming a key to get
a better label would change stored data and the API. Some fields are
maintained by integrations or imports and should not be edited by hand, or
should not appear in the editor at all. [ADR 0044](0044-field-placement-and-derived-defaults.md)
reserved the field-level `admin` block for this metadata.

Seder has no roles or field permissions yet. Hiding a field in the editor
must not be mistaken for access control.

## Options considered

### Presentation keys in the field's `admin` block

- Benefits: schema keys and option values stay independent of editor text;
  one validated block for all presentation metadata. Payload
  (`admin.description`, `admin.hidden`, `admin.readOnly`), Directus and
  Strapi use this model.
- Costs and risks: hidden and read-only fields need defined write
  semantics in the editor.

### Field permissions with roles

- Benefits: enforced at the write boundary for every client.
- Costs and risks: needs users, roles and policy storage that Seder does
  not have; far larger than the presentation need.

## Decision

The `admin` block accepts four presentation keys:

- `label`: editor label, 1 to 100 characters, on top-level and nested
  fields. Without it the label is derived from the key as before.
- `help`: plain-text guidance of up to 500 characters, on top-level and
  nested fields. The editor shows it below the control and links it with
  `aria-describedby`.
- `hidden: true`: the editor does not show a top-level field.
- `readonly: true`: the editor shows a top-level field's value without a
  control.

`hidden` and `readonly` exclude each other and are rejected on nested
fields, whose positions change as items are added or reordered.

Write semantics: the editor never submits a hidden or read-only field.
Saving an existing record keeps its stored value, and creating a record
leaves the field absent, so `default` and `fallback` apply. GraphQL and
other API writes are unaffected; these keys are presentation, and
permission enforcement belongs at the write boundary when roles exist. A
required hidden or read-only field therefore needs a `default` or a
`fallback`, or new records cannot be saved from the editor.

`label` and `help` are strings now. A later locale-aware editor may also
accept a map from locale to text for both keys; the string form stays
valid as the default text.

## Consequences

- Editors see business labels and guidance without schema key changes.
- Integration-owned fields can be shown read-only or hidden in the editor.
- Hiding a field is not a security control; API clients can still write it.
- Locale-specific editor text and role-based field permissions are
  separate future work.
