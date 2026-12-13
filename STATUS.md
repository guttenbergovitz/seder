# Seder CMS status

**Last assessed:** 2026-12-13

**Rust toolchain:** 1.100.1 (pinned)
**Workspace version:** 0.9.0

## Verified implementation

The workspace has four crates: `schema` loads and validates the ordered YAML
content registry; `storage` provides SQLite and PostgreSQL document
repositories; `application` centralises content lifecycle, validation and
MiniJinja rendering; `api` serves GraphQL, authenticated server-rendered
administration and public article pages.

Slice 1 is implemented for the current constrained workflow. Editors can
create drafts, preview them, publish, and continue editing while the prior
published snapshot remains public. SQLite persistence survives repository
reopen. The admin provides a responsive, self-hosted light/dark interface with
local fonts and SVG icons. The capability assessment records the scope and
remaining gaps.

The schema supports the repeatable `collection` field plus `textarea` and
`select`. Collections retain order, validate indexed
nested paths and limits, and have add, remove and move controls. Textareas
count Unicode scalar values; selects validate stored values against ordered
options and render escaped labels. See ADRs 0030 and 0031 and the
[content model glossary](GLOSSARY.md).

The publishing scalar increment adds `slug`, `date`, `datetime` and
`number` to the YAML registry, GraphQL writes and admin forms. Slugs can be
generated from a source field or overridden, datetimes are stored in UTC,
and bounded numbers accept integers and fractions. See [ADR
0032](documentation/adr/0032-publishing-scalar-fields.md).

The development build includes a [component
catalogue](documentation/design-system/catalogue.md) with 44 examples,
variant controls and copyable HTML. Compose enables the opt-in route.
Some admin views still use page-specific markup. The remaining migration
is tracked in `seder-aze.21`.

## Verification state

On Rust 1.100.1, `task check` passes formatting, Clippy with warnings denied,
all workspace tests, all-targets compilation and Rust documentation. The run
includes 7 admin tests, 18 GraphQL tests, 3 application tests, 19 schema tests
and 6 SQLite tests. The default run skips the five PostgreSQL tests.
All five passed separately against a fresh PostgreSQL 16 database with
`RUST_TEST_THREADS=1 task test-postgres`. Concurrent initialisation of a
fresh PostgreSQL database remains open in Beads issue `seder-aze.19`.

Chrome verification covered draft save, preview, publication and public
rendering, invalid form values, mobile light and dark themes, and slug
generation and regeneration without JavaScript. The catalogue was checked
at 390 and 1440 CSS pixels in both themes, including variant controls,
copying HTML and reordering sample items.

ADR 0024, 0026, 0028-0032 are accepted and implemented to their stated scope.
ADR 0025 (standalone default deployment) and ADR 0027 (forms API exception)
remain proposals. Semantic schema migration planning, remaining field types,
full theme support, media management, persisted users/roles, durable sessions
and project initialisation remain planned. See the
[roadmap](documentation/ROADMAP.md) and
[capability assessment](documentation/product/assessment.md).
