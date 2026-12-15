# Seder CMS status

**Last assessed:** 2026-12-14

**Rust toolchain:** 1.100.1 (pinned)
**Release:** 0.27.0

## Verified implementation

The workspace has four crates: `schema` loads and validates the ordered YAML
content registry; `storage` provides SQLite and PostgreSQL document
repositories; `application` centralises content lifecycle, validation and
MiniJinja rendering; `api` serves GraphQL, authenticated server-rendered
administration and public article pages.

Editors can
create drafts, preview them, publish, and continue editing while the prior
published snapshot remains public. SQLite persistence survives repository
reopen. The admin provides a responsive, self-hosted light/dark interface with
local fonts and SVG icons. The capability assessment records the scope and
remaining gaps.

Admin navigation groups can be expanded or collapsed, with browser-local
state and a compact disclosure on narrow screens.

Admin Settings includes an opt-in development editor for the configured
content schema. Administrators can check YAML, save and reload it, or
reload an external edit from disk. Compatible changes update admin and
GraphQL in a single process without a restart. Schema files can explicitly
import other YAML files, which the editor can select and validate together.
See the
[configuration reference](documentation/reference/configuration.md#edit-the-development-schema).

Single-record content types can be edited directly under Settings and
queried by type after publication using GraphQL `getSingleton`. The example
schema includes project settings. See [ADR 0065](documentation/adr/0065-singleton-records.md).

Admin accounts, roles (`admin`, `editor`, `viewer`), revocable database
sessions and personal API bearer tokens are stored in SQLite and PostgreSQL
under [ADR 0066](documentation/adr/0066-persistent-admin-identities.md).
`ADMIN_USERNAME` and `ADMIN_PASSWORD` bootstrap the initial administrator on
an empty user store only. Administrators manage accounts under
`/admin/settings/users`, and operators can recover access with
`RECOVERY_PASSWORD=... api reset-admin <username>`.

The schema supports the repeatable `collection` field plus `textarea` and
`select`. Collections retain order, validate indexed
nested paths and limits, and have add, remove and move controls. Textareas
count Unicode scalar values; selects validate stored values against ordered
options and render escaped labels. See ADRs 0030 and 0031 and the
[content model glossary](GLOSSARY.md).
Multiple select values retain their order and use a shared validator across
the admin and GraphQL. Schema acknowledgement checks stored select shapes
against the new definition in current documents and published snapshots.

The `block` field supports ordered inline variants with independent field
definitions. The shared editor lets authors add, move and remove blocks.
Admin and GraphQL validate variant payloads and references at indexed paths.
The example article renders text and quotation blocks in draft preview and
on the public page. See [ADR 0033](documentation/adr/0033-typed-block-field.md).

Reusable component types have their own records and publication lifecycle.
Reference blocks resolve current components in preview and published
components on public pages, following each component type's own localisation
policy. See
[ADR 0038](documentation/adr/0038-reusable-content-components.md).

Instance locale configuration (`locales`) and per-content-type localisation
policies (`shared`, `fields` overlay mode under
[ADR 0008](documentation/adr/0008-localisation.md) and
[ADR 0013](documentation/adr/0013-localisation-storage.md), and `document`
edition mode under
[ADR 0037](documentation/adr/0037-localisation-policy-per-content-type.md))
are implemented across `schema`, `storage` (`record_translations` in SQLite
and PostgreSQL), `application`, REST (`/api/v1`), GraphQL and the admin
editor's locale switcher. Editorial and public fallback chains (`none`,
`default`, `chain`), explicit empty overrides, independent block ordering,
locale-aware publication and `alternates` (`hreflang`) metadata are supported.

Editorial maturity features ([ADR 0072](documentation/adr/0072-editorial-maturity.md))
are implemented: non-destructive revision history and restore in the admin
editor and `/api/v1`, optimistic concurrency (`ETag`/`If-Match` and hidden
`__expected_revision` returning `409 Conflict` on stale saves), per-content-type
`permissions` overrides in YAML, and a persisted `audit_events` log visible at
`/admin/settings/audit` and `/api/v1/audit`.

Self-hosted distribution (`seder` binary, `seder init` starter project
scaffolding, `--version`/`--help`, GitHub Actions release binary workflow in
`.github/workflows/release.yml`, and backup/restore/upgrade operations in
[deployment.md](documentation/guides/deployment.md)) is in place with no
required frontend build tooling.

Ordered YAML schema data migrations (`seder migrate [--dir <path>] [--dry-run]`,
`schema_migrations` table with SHA-256 checksum verification, `rename_field`,
`convert_field`, and `toggle_localized` across drafts, published snapshots and
translations) are implemented on top of ADR 0055 startup checks
([ADR 0016](documentation/adr/0016-schema-evolution.md)).

Integration-managed structured data (`type: json` with `shape`, `write: api | all`,
`max_bytes`, `max_depth`, and localisation support) and configuration-owned
read-only `constants` on content types are implemented across schema validation,
REST, GraphQL, templates and the admin editor
([ADR 0073](documentation/adr/0073-integration-data-and-constants.md)).

Geographic `type: location` fields (validated `lat`/`lng`, optional `label`,
`address` and OpenStreetMap/Google Maps/Apple Maps `map_url`), keyless
click-to-load `location` template rendering, and cached Photon forward/reverse
geocoding (`PHOTON_URL`, `/admin/location-geocode`) are implemented
([ADR 0074](documentation/adr/0074-location-field.md)).

Markdown authoring has been evaluated and decided in
[ADR 0075](documentation/adr/0075-markdown-evaluation.md) (structured
`richtext` remains canonical; raw Markdown uses `textarea`). Allowlisted
Mastodon post embeds (`MASTODON_INSTANCES`, `/api/oembed`, same quotation
rendering as X and Bluesky) are implemented under
[ADR 0076](documentation/adr/0076-mastodon-embeds.md).

The registry validates relation targets across record kinds and nested fields.
Relation fields and component block references use a combobox that searches
drafts by a record label, set per type as a field or `{field}` pattern, and
multiple references can be reordered in the editor. The editor and GraphQL
save stable IDs and use the same write-time target checks. See
[ADR 0039](documentation/adr/0039-declared-relation-targets.md) and
[ADR 0042](documentation/adr/0042-record-labels-and-reference-pickers.md).

The development branch exposes typed scalar and list-membership predicates
through GraphQL. The shared list service applies locale and field conditions
before deterministic ordering and pagination over published snapshots.
Existing JSON equality filters remain available. See the
[GraphQL reference](documentation/reference/graphql-api.md#typed-list-queries).
The same query can list published records that directly reference a
published term or document, including nested references. See
[ADR 0059](documentation/adr/0059-inverse-content-references.md).

The development branch exposes vocabularies in the admin. A taxonomy can
opt in to a same-vocabulary parent picker with `hierarchical: true`.
Parent changes are checked against the draft, published and scheduled
graph within the storage transaction. Flat vocabularies use their declared
fields. See [ADR 0060](documentation/adr/0060-optional-vocabulary-hierarchy.md).

A content type's `taxonomies` list supplies category and tag fields for
assigning existing terms. Assignments share the relation picker, revision
storage and GraphQL contract. Explicit fields can choose single or multiple
terms ([ADR 0061](documentation/adr/0061-taxonomy-assignments-as-relations.md)).

Relation fields can filter editorial choices by scalar target values.
The admin and GraphQL retain stable IDs and check the same rule on save and
publication ([ADR 0062](documentation/adr/0062-filtered-record-choices.md)).

GraphQL deletion reports the referring record and field when a current
document or published snapshot still targets it. SQLite and PostgreSQL
coordinate reference checks and writes across database connections. See
[ADR 0040](documentation/adr/0040-restrict-deletion-of-referenced-records.md).

The publishing scalar increment adds `slug`, `date`, `datetime` and
`number` to the YAML registry, GraphQL writes and admin forms. Slugs can be
generated from a source field or overridden, datetimes are stored in UTC,
and bounded numbers accept integers and fractions. See [ADR
0032](documentation/adr/0032-publishing-scalar-fields.md).

The registry, admin and GraphQL support validated `email` and `url` strings.
Writes and defaults preserve the original spelling, including
internationalised domains. See [ADR
0036](documentation/adr/0036-validated-text-and-multiple-choices.md).

The development build includes a [component
catalogue](documentation/design-system/catalogue.md) with 52 examples,
variant controls and copyable HTML. Compose enables the opt-in route.
The editor shares buttons, icon actions, panels and ordered-list controls
with the catalogue. Inline validation and help are linked to their controls
in top-level fields, SEO fields and nested collection and block fields.

## Verification state

On Rust 1.100.1, `task check` passes formatting, Clippy with warnings denied,
all workspace tests, all-targets compilation and Rust documentation. The run
includes 28 API unit tests, 39 GraphQL tests, 18 application tests,
55 schema tests and 13 SQLite tests. The default run skips the thirteen
PostgreSQL tests and one live oEmbed test, which passed separately against
YouTube, Vimeo, Dailymotion, X and Bluesky. The 31 Playwright tests in
`crates/api/frontend` (ADR 0046) passed in Chromium, covering rich text
with library images, tables and map embeds, the `video` field, merged cells, the `table` field, collection grids with and without
JavaScript, field labels, help and hidden or read-only fields, reference
search, tabs and the sidebar with and without JavaScript, derived values,
the SEO preview, scheduling, media upload with the focal point, and cover
and gallery picking. Schema change checks were also exercised with the
built binary against a temporary SQLite database. PostgreSQL
schema initialisation is serialised with an advisory lock, so concurrent
first connections to a fresh database succeed (`seder-aze.19`); the nine
PostgreSQL tests passed in parallel against a fresh PostgreSQL 16 database
for 0.13.0; 0.14.0 does not change storage and they were not rerun.

Chrome verification covered draft save, preview, publication and public
rendering, invalid form values, mobile light and dark themes, and slug
generation and regeneration without JavaScript. The catalogue was checked
at 390 and 1440 CSS pixels in both themes, including variant controls,
copying HTML and reordering sample items. The collection editor passed
keyboard reordering, inline validation and recovery in both themes at
390, 768, 1024 and 1440 CSS pixels. A stylesheet loaded after the base assets
overrode tokens for primary actions, icon actions, the publishing panel and
inline errors in both themes.
The multiple select was checked in Chrome at 390 CSS pixels in dark mode
and 1440 in light mode, including saving, clearing all choices, retaining
values after a validation error, and reordering the component specimen and
its HTML.
Typed blocks passed Chrome checks at the same widths and themes, including
add, remove, keyboard reordering, indexed validation with form recovery,
draft preview, publication and the catalogue's HTML preview.
The single-reference input passed Chrome checks at the same widths and
themes, including draft suggestions, rejected IDs and reopening a saved
reference.
Ordered references passed the same Chrome layout checks. The browser test
moved a block and its nested references, recovered submitted values after a
validation error, cleared a list, and verified the published GraphQL data
and the catalogue example.
The same Chrome layouts covered creating a CTA in the component editor,
placing it at different positions in two hosts, previewing a draft change,
republishing it for both public hosts and rejecting deletion while used.

For 0.10.0, headless Chrome at 1100 to 1200 CSS pixels covered the rich
text toolbar, block moves, links, saving and reloading; reference search
for single, multiple and component references with labels after reload;
the API response dialog with folding and copying; and the Publishing panel
through publish now, unsaved changes, Cmd+S, discard, Cmd+Enter, unpublish
and the leave warning. Light and dark themes were checked for the editor,
pickers, dialog and record list; the panel's dark theme was not captured.

The browser suite covers editing nested rich text, previewing a draft,
publishing it, and replacing obsolete reference suggestions. CI runs it
against a fresh in-memory SQLite database. See the
[development guide](documentation/guides/development.md#browser-regression-tests).

Top-level fields support named editor tabs and sidebar placement. Fields
can set editor labels and help, and top-level fields can be hidden or
read-only in the editor, which keeps their stored values
([ADR 0054](documentation/adr/0054-field-labels-help-and-editor-visibility.md)).
A changed content schema is compared field by field and every stored
version is validated before start; `task schema:plan` reports the outcome
without writing (`seder-aze.4`,
[ADR 0055](documentation/adr/0055-semantic-schema-change-checks.md)).
`video` fields store YouTube, Vimeo and Dailymotion videos with oEmbed
metadata looked up in the admin, and render a player that loads on click
(`seder-aze.24.9`, [ADR 0056](documentation/adr/0056-video-field-and-rich-text-embeds.md)).
Rich text can embed those videos, X and Bluesky posts as quotations, and
Google Maps and OpenStreetMap maps that load on click (`seder-aze.24.23`).
The editor submits all fields in one form and reveals a tab with a validation
error. Scalar fallback values are resolved at read time in GraphQL and themes.
The editor shows inherited values, and clearing an override restores its
fallback under ADR 0044.

## Remaining work

GraphQL and the REST content API (`/api/v1`,
[ADR 0069](documentation/adr/0069-rest-content-api.md)) are implemented over
the shared application services. Built-in public HTML routes (`/{type}/{id}`)
are deprecated under [ADR 0071](documentation/adr/0071-public-html-transition.md),
emit `Deprecation: true` headers and can be disabled with `ENABLE_PUBLIC_HTML=0`.
The built-in theme serves the admin. A future preview may display a draft
rendered by the consuming application.

| Area | Remaining scope |
| --- | --- |
| Editorial fields | Mastodon embeds and a location field. |
| Localisation | Per-type modes and fallback, translated fields, complete locale editions and locale-aware publication. |
| Content delivery and schema | Migration files for renames and conversions. |
| Administration and distribution | Audit history and project initialisation. |

The Publishing panel keeps the saved state visible while edits are in
progress. Publishing includes validated form changes. Discard changes and
Unpublish are confirmed from Manage publication. Preview opens the
formatted API response and provides access to the themed draft page.
GraphQL exposes `firstPublishedAt` and `lastPublishedAt` under
[ADR 0043](documentation/adr/0043-system-publication-metadata.md).
The SEO preset is available for opted-in types. The editor previews search
metadata using unsaved form values. GraphQL and the default theme receive
resolved values from the requested snapshot.
Editors can schedule publication and expiry of a saved revision in UTC. The
API process applies due actions at startup and every five seconds, keeps
failed publications visible for review, and exposes the schedule to
authorised GraphQL clients
([ADR 0047](documentation/adr/0047-scheduled-publication.md)).

The built-in media library accepts uploads of common image formats and PDF,
protects upload-only file facts, serves published originals and works with
relation fields and deletion checks
([ADR 0049](documentation/adr/0049-media-uploads-and-original-delivery.md)).
`file` and `image` fields reference media singly or in ordered lists,
reject non-images in image fields and resolve published assets for GraphQL
and themes ([ADR 0050](documentation/adr/0050-file-and-image-fields.md)).
Rich text can include library images with per-use alternative text and
captions ([ADR 0051](documentation/adr/0051-images-in-rich-text.md)), and
tables with header rows or columns and captions
([ADR 0053](documentation/adr/0053-tables-in-rich-text-and-the-table-field.md)).
`table` fields store one such table with configurable cell kinds, header
placement, size limits and caption (`seder-aze.24.19`). Collections of single-value fields can be edited as a
grid with `admin: {display: table}` (`seder-aze.24.20`). Table cells can be
merged, and GraphQL `tableGrid` expands merged tables into a rectangular grid
(`seder-aze.24.21`).
Image variants come from an embedded Murklet 0.10.0 at
`/media/{id}/{preset}.{ext}`, cropped at the focal point
([ADR 0048](documentation/adr/0048-image-delivery-through-embedded-murklet.md),
[ADR 0052](documentation/adr/0052-media-derivative-urls-and-presets.md)).

Text-only structured rich text is implemented as the `richtext` field
(`seder-aze.24.3`, [ADR 0041](documentation/adr/0041-text-only-rich-text.md)).
The APIs deliver the validated JSON document tree. The default theme and
its draft preview use the `rich_text` template filter to render formatted
HTML. Media nodes follow the asset work. See the
[roadmap](documentation/ROADMAP.md) and [ADR index](documentation/adr/README.md).
