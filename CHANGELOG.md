# Changelog

All notable changes to Seder are documented here. This project follows
Semantic Versioning while it is pre-1.0; minor releases may include changes
to the product contract.

## [0.9.0] - 2026-12-13

### Added

- Repeatable `collection` fields with bounded, ordered entries. Editors can
  add, remove and reorder items, and validation identifies individual items
  in error paths.
- Typed `block` fields for ordered text, quotation and other inline
  variants. Editors can move entries without losing the variant's data.
- Reusable components with independent editing and publication. The example
  CTA can be inserted alongside inline blocks and shared across pages.
- Record suggestions for single-reference fields in the admin. Schema loading
  reports any relation whose target type is undeclared.
- Ordered multiple-reference editing with record suggestions, including in
  nested collection entries and typed blocks.
- `textarea` fields for multiline text and `select` fields with ordered
  choices.
- Opt-in multiple selection with ordered option keys, a choice limit and
  editable ordering in the admin. When acknowledging schema drift, Seder
  checks the shape of stored select values in drafts and published snapshots.
- Publishing fields for slugs, dates, datetimes and numbers. Slugs can be
  generated from a declared text field, overridden or regenerated.
  Datetimes use UTC, and numbers accept integers and fractions.
- Validated `email` and `url` fields in the YAML schema, admin and GraphQL.
  Addresses retain their original spelling and support internationalised domains.
- A responsive admin layout with light and dark themes, self-hosted fonts
  and icons, and a documented design system.
- An opt-in development component catalogue at `/design-system`. It includes
  47 searchable examples, variant controls, light and dark previews, and
  copyable HTML. The local Compose app enables the route.
- `task dev:force` to acknowledge an intentional schema change against the
  local development database.

### Changed

- GraphQL deletion rejects records still referenced by another record's
  current document or published snapshot and identifies the referring field.
- The example article schema demonstrates the new fields and shared CTA.
- Seder checks field configuration at startup and reports invalid
  definitions with their field paths.
- Admin forms and catalogue examples share field rendering, styles and
  collection controls. Adding, removing and moving collection items
  preserves a useful keyboard focus target.
- The Compose app includes a development login and, along with PostgreSQL,
  publishes its port on the host loopback address.

### Fixed

- PostgreSQL can create the first revision of a new record.

### Upgrade notes

- Review YAML changes before adopting the new example on an existing
  database. For local Compose, acknowledge the changed schema with
  `task dev:force` as described in the development guide.
- Correct undeclared relation targets before startup. When changing a select
  between single and multiple values, migrate incompatible values in current
  documents and published snapshots before acknowledging the schema.

## [0.8.0] - 2026-12-12

### Added

- A shared application crate for validated content operations and rendering.
- A server-rendered, registry-driven article editor with authenticated
  sessions, CSRF checks, draft creation, preview and publication.
- SQLite and PostgreSQL revision snapshots with published-version reads;
  editing a published record leaves its public snapshot available.
- Public article rendering with MiniJinja HTML autoescaping.
- Optional bearer-token protection for GraphQL mutations. Set
  `GRAPHQL_ADMIN_TOKEN` to enable mutations; without it, GraphQL writes are
  disabled.
- Accepted architecture records for application services, rendered sites,
  and the initial authentication and lifecycle boundary.

### Changed

- The workspace version is now `0.8.0`.
- GraphQL, admin forms and public rendering use the shared application
  services for content validation and persistence.
- Records created through the editorial interface begin as drafts. Existing
  GraphQL create/update mutations retain immediate publication by default for
  compatibility; callers can pass `publish: false` to save a draft.
- Existing SQLite records are migrated to an initial published snapshot.
- Project status, architecture, reference and workflow documentation now
  distinguish the implemented Slice 1 scope from planned work.

### Security and operational notes

- Configure both `ADMIN_USERNAME` and `ADMIN_PASSWORD` to enable the admin
  login. There is no default account. Password hashes use Argon2id.
- Admin sessions are held in memory and expire after seven days; restarting
  the process invalidates them. Full persisted user management and roles are
  not part of this release.
- `COOKIE_SECURE` defaults to enabled. Set it to `0` only for local plain
  HTTP development.
- The public renderer currently exposes `/articles/{id}` and the default
  record template. Theme discovery, template inheritance and configurable
  routing are planned work.
- PostgreSQL adapter tests were not run against a configured test database
  for this release.

[0.9.0]: https://github.com/guttenbergovitz/seder/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/guttenbergovitz/seder/compare/v0.7.0...v0.8.0
