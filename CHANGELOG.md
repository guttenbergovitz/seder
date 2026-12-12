# Changelog

All notable changes to Seder are documented here. This project follows
Semantic Versioning while it is pre-1.0; minor releases may include changes
to the product contract.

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

[0.8.0]: https://github.com/guttenbergovitz/seder/compare/v0.7.0...v0.8.0
