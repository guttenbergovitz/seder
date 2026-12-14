# Seder CMS roadmap

This document records product slices and their intended outcomes. It is not a
list of implementation tasks: durable work, dependencies and status live in
[Beads](guides/beads.md). The current verified state is in [STATUS.md](../STATUS.md).
The [capability assessment](product/assessment.md) preserves the Slice 0
baseline.

## Slice 0: repository assessment

**State:** assessment and baseline repair are recorded. Formatting, filter
tests, Clippy, workspace checks and Rust docs were repaired. The release
verification in [STATUS.md](../STATUS.md) also records PostgreSQL tests.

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
ADR 0029. The API workflow test exercises editorial actions with SQLite.
The PostgreSQL repository has a separate integration suite.

A developer defines an article collection in YAML, starts Seder, signs in,
creates and edits a draft, previews it, publishes it, opens its public URL,
and confirms it remains after restart. GraphQL, admin and public rendering
share application services and publication rules. SQLite is the default.

## Development settings: project content

**State:** implemented. Beads issue `seder-aze.40` records singleton
cardinality, direct administration and published GraphQL lookup under
[ADR 0065](adr/0065-singleton-records.md).

## Development settings: content schema

**State:** implemented. Beads issue `seder-aze.37` records the work.

Authenticated Settings offers YAML validation, saving and in-process reload
when explicitly enabled for development. Admin, GraphQL and scheduled
publication share the active registry. Explicit YAML imports compose a model
from multiple files, and Settings edits one selected file at a time. See
[ADR 0063](adr/0063-development-schema-editor.md).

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

**State:** implemented (`seder-aze.21`).

Editorial forms use shared button and icon actions, field labels and
feedback, record panels and ordered-list controls. Collections, typed blocks
and ordered references use the same list shell. The design system documents
component states and the CSS custom properties available to themes.
See the [admin design system](design-system/README.md).

The development catalogue at `/design-system` is implemented. Its examples
share editor renderers, styles and browser behaviour. Contributors can
search the Atomic Design groups and layout primitives, change specimen
variants, switch themes, adjust the preview width and copy the resulting
HTML. See the [catalogue guide](design-system/catalogue.md).

## Field-system increment: typed blocks

**State:** implemented in Beads issue `seder-aze.20`.

The `block` field holds an ordered sequence of named variants, each with its
own field definitions. Editors can mix sections such as text and quotations
in a single field, choose a variant when adding an entry, and reorder entries
without changing their values. Admin and GraphQL writes share
validation and preserve the sequence through preview and publication.
See [ADR 0033](adr/0033-typed-block-field.md).

## Field-system increment: field capability gaps

**State:** in progress. Beads epic `seder-aze.24` tracks implementation, based
on the [field comparison](research/field-type-parity.md).

### Implementation sequence and boundaries

| Increment | Scope and dependencies |
| --- | --- |
| Email and URL | Implemented in `seder-aze.24.1`. The registry, admin and GraphQL validate address strings and preserve their spelling. See [ADR 0036](adr/0036-validated-text-and-multiple-choices.md). |
| Multiple selections | Implemented in `seder-aze.24.2`. The admin and GraphQL save ordered multiple selections using stable option keys. Schema acknowledgement checks existing select shapes before accepting a new hash. See [ADR 0036](adr/0036-validated-text-and-multiple-choices.md). |
| Typed blocks | Implemented in `seder-aze.20`. Ordered variants have distinct field definitions and use the shared ordered-list editor. See [ADR 0033](adr/0033-typed-block-field.md). |
| Reusable content components | Implemented in `seder-aze.24.13` for shared values. Multiple hosts can place the same separately published component in their block lists. Locale-specific editions and fallback remain in the localisation slice. See [ADR 0038](adr/0038-reusable-content-components.md). |
| Structured rich text | Implemented in `seder-aze.24.3` as a text-first subset of [ADR 0022](adr/0022-richtext.md), specified in [ADR 0041](adr/0041-text-only-rich-text.md). The APIs deliver the validated ProseMirror JSON tree; an optional helper renders escaped HTML for server-rendered themes. |
| Publication metadata | Implemented in `seder-aze.24.14` under [ADR 0043](adr/0043-system-publication-metadata.md). Storage records first and latest publication times; the Publishing panel adapts its actions to the status, publishing saves the form first, and GraphQL shows status and times. Scheduling and expiry are implemented in `seder-aze.24.17`. |
| Field placement and derived defaults | `seder-aze.24.15` implements [ADR 0044](adr/0044-field-placement-and-derived-defaults.md). Editor tabs and the sidebar share a form. Scalar fallbacks resolve in previews, themes and GraphQL, including list filters and sorts. `seder-aze.24.10` adds labels, help, hidden and read-only presentation to the same `admin` block ([ADR 0054](adr/0054-field-labels-help-and-editor-visibility.md)). |
| SEO preset | Implemented in `seder-aze.24.16` under [ADR 0045](adr/0045-seo-preset.md). `seo: true` enables the editor tab, read-time defaults and overrides for search and social metadata. Social images follow the media library. |
| Files, images and galleries | `seder-aze.8.1` provides upload, original delivery, selection and lifecycle under [ADR 0012](adr/0012-media.md). Derivatives come from embedded Murklet under [ADR 0048](adr/0048-image-delivery-through-embedded-murklet.md) and [ADR 0052](adr/0052-media-derivative-urls-and-presets.md), implemented in `seder-aze.8.2`. `seder-aze.24.4` implements `file` and `image` fields with bounded ordered lists ([ADR 0050](adr/0050-file-and-image-fields.md)). `seder-aze.24.5` adds image nodes to rich text ([ADR 0051](adr/0051-images-in-rich-text.md)). |
| Tables | [ADR 0053](adr/0053-tables-in-rich-text-and-the-table-field.md) shares one cell model between rich text and a `table` field. `seder-aze.24.18` implements rich text tables and `seder-aze.24.19` the `table` field with cell kinds, header and size options; `seder-aze.24.20` adds a grid display for typed `collection` rows; `seder-aze.24.21` enables merged cells and the GraphQL `tableGrid` helper. |
| Record-backed choices | Implemented in `seder-aze.24.6`. Relation filters restrict the admin picker and are checked by shared writes. Values are stable record IDs. See [ADR 0062](adr/0062-filtered-record-choices.md). |
| Slugs | Implemented in `seder-aze.24.7` under [ADR 0070](adr/0070-slug-uniqueness-and-lookup.md). Non-empty top-level slugs are unique per `(type, field, locale)` across drafts and published snapshots, and published records resolve via GraphQL `getDocumentBySlug` and REST `GET /api/v1/content/{type}/by-slug/{slug}`. Consumers own frontend routing. |
| External embeds and auxiliary values | `seder-aze.24.9` implements the `video` field under [ADR 0056](adr/0056-video-field-and-rich-text-embeds.md); `seder-aze.24.23` adds rich text embeds of videos, posts and maps, and a location field with geocoding is planned in `seder-aze.24.22`. `seder-aze.24.11` covers integration-managed JSON and configuration-owned constants, with explicit write semantics for each. |

Markdown is a separate evaluation in `seder-aze.24.12`. Exact decimal, time
and geographic types remain research candidates pending a concrete use case.

For each persisted field, specify its YAML keys, JSON shape, defaults, limits,
compatibility with stored data and indexed error paths where applicable.
Verify registry validation, admin round-trips, GraphQL writes and reads, and
draft preview and publication. For rendered content, verify that outputs
come from validated values and that user text and attributes are escaped.

### SEO and scheduling workflows

- **SEO** (`seder-aze.24.16`). Show a search result preview first in the SEO
  tab. Use the current Content fields and the resolved defaults, including
  unsaved edits. Label the preview as an approximation. Show the effective
  title and description next to their overrides, identify inherited values
  and let editors clear an override to restore its source. Put canonical
  URL, indexing and social overrides in labelled secondary groups. The
  same record form saves Content and SEO, and validation brings editors to
  the first tab with an error.
- **Scheduling** (`seder-aze.24.17`, implemented under [ADR 0047](adr/0047-scheduled-publication.md)). Expose Schedule publication next to
  the immediate release actions for records with a saved draft. Collect a
  publish time and an optional expiry with an explicit time zone. Show the
  upcoming time and actions to change or cancel it in the Publishing panel.
  Keep current public availability visible while a schedule is pending.
  Show which revision is scheduled and how saving another draft affects
  it. Confirm the effect of Publish now on an existing schedule before
  submitting. Surface a failed job with the next available editorial
  action. Record revision and time-zone policy in the scheduling ADR before
  implementing the job.

### Localisation constraints for new fields

[Proposed ADR 0037](adr/0037-localisation-policy-per-content-type.md) puts
the localisation mode and fallback policy in the definition of each
collection, singleton and reusable component type. Beads issue
`seder-aze.7.1` tracks shared values, translated fields and complete
document editions, with separate fallback rules for missing public editions.

[ADR 0008](adr/0008-localisation.md) defines one logical record with shared
fields and localisable values. [ADR 0013](adr/0013-localisation-storage.md)
stores translations in overlays at the same declared field paths. Keep the
same value representation in the default document and in an overlay.
Multiple selections, sets, collections, blocks and rich-text documents
replace one whole field value during fallback. Array indices may identify
validation errors; they do not identify translation units.

Keep schema keys, option keys, variant names, template keys and record and
asset IDs stable across languages. Use human-readable labels independently
of stored identifiers. Preserve Unicode text and keep language policy out
of general value validation unless a field's contract requires it.
Direct relationship and media reference fields are shared in the initial
localisation model. Define the treatment of embedded asset references and
per-use alt text or captions before localising media inside rich text.

Capture cases for the localisation slice in `seder-aze.7`: a missing locale
value inherits through the fallback chain, saving unrelated fields preserves
inheritance, and an explicit empty string, array or document overrides
fallback when valid for the field. Reordering blocks in one locale preserves
the other locale's value. New field increments preserve these semantics
without requiring the full localisation UI or overlay storage in advance.

## Slice 2: safe schema evolution

Compare validated registry semantics, report incompatible changes, inspect
affected records, and produce dry-run migration plans. Never silently discard
content; retain schema history sufficient to explain changes.

`seder-aze.4` implements the comparison, the validation of stored content and
the `schema-plan` dry run under
[ADR 0055](adr/0055-semantic-schema-change-checks.md). The database keeps
the last accepted definition, not a full history. Planned: migration files
for renames, conversions and `localized` toggles (ADR 0016).

## Slice 3: content queries and delivery APIs

Shared typed queries are available through GraphQL (`seder-aze.5`).
They support scalar equality, membership in lists of reference IDs or
choices, deterministic ordering and locale-aware pagination. REST content
delivery and storage-side query planning remain separate work.
See [ADR 0058](adr/0058-shared-typed-content-queries.md).

Consumers own public rendering, routing and presentation under
[ADR 0057](adr/0057-headless-content-delivery.md). The two-phase transition
and deprecation policy for the existing built-in HTML routes is defined in
[ADR 0071](adr/0071-public-html-transition.md) (`seder-aze.32`):
`GET /{type}/{id}` sends `Deprecation: true` headers and can be disabled via
`ENABLE_PUBLIC_HTML=0` without affecting `/admin`, `/graphql`, `/api/v1` or
`/media`.

Persisted admin identities, role-based permissions (`admin`, `editor`,
`viewer`), revocable database sessions, personal API bearer tokens and the
`reset-admin` recovery command are implemented under
[ADR 0066](adr/0066-persistent-admin-identities.md) (`seder-aze.42`). The
REST content API under `/api/v1` is implemented over that shared identity and
authorisation foundation in `seder-aze.31`
([ADR 0069](adr/0069-rest-content-api.md),
[REST API reference](reference/rest-api.md)).

## Slice 4: relations and taxonomies

Registry target validation and admin suggestions for single references are
implemented in `seder-aze.6.1`. See [ADR 0039](adr/0039-declared-relation-targets.md).
Deletion protection for current documents and published snapshots is
implemented in `seder-aze.6.2`. See [ADR 0040](adr/0040-restrict-deletion-of-referenced-records.md).
The ordered multiple-reference editor is implemented in `seder-aze.6.3`,
including nested lists in collections and typed blocks. Inverse lookup of
published references is available in GraphQL (`seder-aze.35`). It can list
the records using a term through declared references in the published
snapshot. Vocabularies opt in to parent terms using `hierarchical: true`
(`seder-aze.36`, [ADR 0060](adr/0060-optional-vocabulary-hierarchy.md)).
A type's vocabulary declarations supply category and tag assignment fields
in the editor and API. Editors choose existing terms, and GraphQL can find
published records referencing a term (`seder-aze.6`,
[ADR 0061](adr/0061-taxonomy-assignments-as-relations.md)).

## Slice 5: localisation

Support configured locales, translated fields, complete document editions,
fallback, translation completeness, locale-aware publication and routing.
Verify that each reusable component resolves by its own type policy with
the resolved host edition's locale as its starting point.

## Slice 6: media and rich content

Add local media uploads, metadata, selection and safe deletion, serving
originals first. Generate image derivatives through embedded Murklet
([ADR 0048](adr/0048-image-delivery-through-embedded-murklet.md),
[ADR 0052](adr/0052-media-derivative-urls-and-presets.md)). Use
structured JSON for rich text and derive HTML through an explicit rendering
policy. See the [field implementation sequence](#implementation-sequence-and-boundaries).

## Slice 7: editorial maturity

Add revision history and restore, durable scheduling, optimistic concurrency,
collection-level capabilities and audit events. A later preview may show the
consumer-rendered draft in the admin before publication.

## Slice 8: distribution

Ship direct release binaries, `seder init`, a starter content configuration,
backup/restore and upgrade guidance. PostgreSQL remains supported.

## Ordering constraints

The first workflow depends on shared application services, authentication,
explicit content lifecycle rules and storage. Schema evolution precedes shared
query work. Relationships and taxonomies precede translation-heavy content
management. Decisions that change system boundaries or public
contracts must be accepted in ADRs before implementation.
