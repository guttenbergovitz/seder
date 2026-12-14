# ADR 0068: Inline creation and editing of related records

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

Relation fields, taxonomy assignments and reusable component blocks currently
only pick from records that already exist (ADR 0042, ADR 0061). When an editor
drafting an article needs a new vocabulary term, author or reusable component,
they must open another page, create and save that record, and then return and
search for it.

Reference CMSs solve this friction in three main ways: Drupal's Inline Entity
Form (nested sub-forms inside the host form), Directus's slide-over drawer for
creating or editing a related item, and Sanity Studio's stacked panes. Seder's
admin is server-rendered with progressive enhancement and keeps each record's
revision and publication lifecycle independent.

## Options considered

### Option A: Nested sub-forms inside the host record form (Inline Entity Form)

- Benefits: Single save action for host and child records.
- Costs and risks: Breaks standard HTML form nesting; entangles validation,
  revision numbers and publication lifecycles of independent records; adds
  high complexity when combined with repeatable collections and typed blocks.

### Option B: Slide-over drawer backed by server-rendered record form fragments

- Benefits: Preserves Seder's server-rendered architecture and independent
  record lifecycles; keeps unsaved edits in the host form intact; reuses the
  existing field renderers, inline `FieldFeedback` and application services;
  works uniformly for relations, vocabulary terms and reusable components.
- Costs and risks: Requires fragment endpoints, JSON completion responses on
  save, CSRF handling and a bounded nesting depth (initially depth 1) to avoid
  unbounded drawer stacks.

### Option C: Full client-side stacked workspace (Sanity Studio model)

- Benefits: Fluid multi-level navigation across arbitrary reference graphs.
- Costs and risks: Requires a heavy client-side SPA state layer and duplicates
  form rendering in JavaScript, contradicting Seder's lightweight admin
  architecture.

## Decision

Adopt a slide-over drawer backed by server-rendered record form fragments
(Option B) for creating and quick-editing related records, vocabulary terms
and reusable components from reference pickers.

A reference picker offers an inline "Create new" action (and "Edit" for a
selected item) when the signed-in user is permitted to write the target type.
Opening the action loads the target type's editor form into a shared
design-system drawer. Submitting the drawer form runs the standard record
application service: validation errors re-render inline inside the drawer with
`FieldFeedback`, while a successful save returns the saved record's `id`,
`label` and `status`, closes the drawer and selects or refreshes the item in
the host picker without disturbing unsaved host edits.

Where a relation declares a target filter (ADR 0062), the drawer pre-fills
equality filter fields where possible and validates eligibility through the
existing write rules. Without JavaScript, the picker falls back to ordinary
links to `/admin/{type}/new` and `/admin/records/{id}/edit`.

## Consequences

- Keeps host and target publication lifecycles explicit and separate; editors
  can save a draft or publish inside the drawer using the same rules as the
  full editor.
- Limits drawer nesting to one level initially; deeper jumps open in a
  separate view or tab.
- Shares the same design-system drawer primitive as ADR 0067 and respects
  per-type permissions introduced under ADR 0066.
