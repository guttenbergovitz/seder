# Seder CMS roadmap

This document records product slices and their intended outcomes. It is not a
list of implementation tasks: durable work, dependencies and status live in
[Beads](guides/beads.md). The current verified state is in
[the capability assessment](product/assessment.md).

## Slice 0: repository assessment

**State:** assessment and baseline repair are recorded. Formatting, filter
tests, Clippy, workspace checks and Rust docs pass. PostgreSQL integration
tests remain unverified without a configured test database.

- Verify code against current documentation.
- Record Bolt behaviour with source references and distinguish observation,
  inference and Seder proposals.
- Inventory missing capabilities and conflicting ADRs.
- Capture build, runtime and dependency baselines.
- Propose a dependency-aware first editorial workflow.

Deliverables: [assessment](product/assessment.md), [Bolt research](research/bolt-5.2.md),
[product charter](product/charter.md), and proposed ADRs for service boundaries,
standalone deployment, template-rendered sites and the forms API exception.

## Slice 1: first editorial workflow

**State:** implemented and verified for the constrained scope described in
ADR 0029. The executable acceptance flow is covered by the API workflow test;
PostgreSQL parity remains unverified without a configured database.

A developer defines an article collection in YAML, starts Seder, signs in,
creates and edits a draft, previews it, publishes it, opens its public URL,
and confirms it remains after restart. GraphQL, admin and public rendering
share application services and publication rules. SQLite is the default.

## Field-system increment: core editorial fields

**State:** implemented and verified. Beads issues `seder-aze.12` and
`seder-aze.13` record the work.

Add the repeatable `collection` field, distinct from the fixed-object `set`
field, then add multiline text and constrained choice fields. These follow
Bolt's established editorial model while retaining Seder's typed registry and
validation rules. See [ADR 0030](adr/0030-repeatable-collection-field.md) and
[ADR 0031](adr/0031-textarea-and-select-fields.md).

## Field-system increment: publishing scalar fields

**State:** implemented and verified. Beads issue `seder-aze.17` records the
work.

`slug`, `date`, `datetime` and `number` work across registry and nested
validation, admin forms, shared defaults, GraphQL writes and the editorial
workflow. Slugs support Unicode-aware generation from a source field with
manual overrides; datetimes normalise to UTC; numbers accept integer and
fractional JSON values. Unique slug constraints, automatic routing, temporal
bounds, scheduling, polymorphic blocks, media and rich text remain separate
work. See [ADR 0032](adr/0032-publishing-scalar-fields.md).

Verification covered registry and nested value validation, GraphQL writes,
and draft preview and publication in Chrome with an isolated SQLite
database. The admin checks included slug generation with JavaScript
disabled, manual overrides, clearing to regenerate, UTC datetime precision
and recovery from invalid input.

## Admin design-system increment: component library

**State:** catalogue and shared primitives implemented. The remaining admin
component migration is tracked in Beads issue `seder-aze.21`.

Extract shared server-rendered buttons, form fields, validation messages,
panels and editable-list controls from the existing admin. Use them in
the collection editor first, then reuse them for typed blocks. Document
component variants and states with examples from the admin. Use BEM for
new and migrated component classes and keep utility classes limited to
documented cross-component needs. Document the CSS custom properties that
themes can override, and verify a token override and both built-in themes
on the migrated views. See the [admin design system](design-system/README.md).

The development catalogue at `/design-system` is implemented. Its examples
share editor renderers, styles and browser behaviour. Contributors can
search the Atomic Design groups and layout primitives, change specimen
variants, switch themes, adjust the preview width and copy the resulting
HTML. See the [catalogue guide](design-system/catalogue.md).

## Field-system increment: typed blocks

**State:** planned. Beads issue `seder-aze.20` tracks the increment.

Add a `block` field for an ordered sequence of named variants, each with its
own field definitions. Editors can mix sections such as text and quotations
in a single field, choose a variant when adding an entry, and reorder entries
without changing their values. Admin and GraphQL writes should share
validation and preserve the sequence through preview and publication.
See [proposed ADR 0033](adr/0033-typed-block-field.md).

## Slice 2: safe schema evolution

Compare validated registry semantics, report incompatible changes, inspect
affected records, and produce dry-run migration plans. Never silently discard
content; retain schema history sufficient to explain changes.

## Slice 3: themes and content queries

Load installable themes with safe template resolution and deterministic
fallback. Provide shared typed filtering, sorting, pagination, routes and
template content queries.

## Slice 4: relations and taxonomies

Add complete relationship editing and integrity, inverse queries, ordered
relations and hierarchical categories/tags.

## Slice 5: localisation

Support field-level translations, configured locales, fallback, translation
completeness, locale-aware publication and routing.

## Slice 6: media and rich content

Add local media uploads, metadata, selection and safe deletion. Add rich text
with an explicit sanitisation and rendering policy.

## Slice 7: editorial maturity

Add revision history and restore, durable scheduling, optimistic concurrency,
collection-level capabilities and audit events.

## Slice 8: distribution

Ship direct release binaries, `seder init`, a working starter website,
backup/restore and upgrade guidance. Keep frontend build tooling optional for
deployment and operation. PostgreSQL remains supported.

## Ordering constraints

The first workflow depends on a shared application boundary, the minimum
authentication and session policy, explicit content lifecycle rules, storage
support, and a public rendering route. Its scope can keep templates and query
features intentionally small. Schema evolution follows before the broad
theme/query work; relationships and taxonomies precede translation-heavy
content management. Decisions that change system boundaries or public
contracts must be accepted in ADRs before implementation.
