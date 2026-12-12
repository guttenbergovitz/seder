# Seder CMS

**A little order in a world of content.**

In memory of Bob den Otter, creator of Bolt CMS. A focused and kind man.

Seder is an independent Rust CMS project, evolving toward a lightweight,
self-hosted, content-first system inspired by Bolt's declarative content
model, editorial experience and template-driven rendering.

## Current state

The first editorial workflow is implemented: YAML-defined collections drive
server-rendered admin forms, authenticated editors can save drafts, preview and
publish them, and public routes render published records. GraphQL remains
available for public reads and authenticated content mutations. SQLite is the
default; PostgreSQL has an adapter but needs a configured database for parity
verification. Project initialisation, theme inheritance, media management,
roles and user management remain future work. See the
[capability assessment](documentation/product/assessment.md) and
[status](STATUS.md) for verified details.

The product direction is in the [charter](documentation/product/charter.md).
See the [changelog](CHANGELOG.md) for release history and the [ADR index](documentation/adr/README.md)
for accepted decisions and proposals.

## Development

Requirements: Rust 1.100.1 (provided by `rust-toolchain.toml`), Task and a
Docker-compatible runtime for `task dev`.

```sh
task --list
task dev
task test
```

The API listens on port 3000 by default. `DATABASE_URL` selects a SQLite path
or PostgreSQL connection; `SCHEMA_PATH` selects the content type YAML. See
`.env.example` and [the development guide](documentation/guides/development.md).

The server listens on port 3000 by default. Set ADMIN_USERNAME and
ADMIN_PASSWORD together to enable /admin/login; there is no default account.
Set GRAPHQL_ADMIN_TOKEN to enable GraphQL mutations. For local plain-HTTP
development, set COOKIE_SECURE=0. DATABASE_URL selects a SQLite path or
PostgreSQL connection, SCHEMA_PATH selects the content type YAML, and
TEMPLATE_PATH selects the HTML record template. Run with
cargo run --locked -p api from the project root. See the
[development guide](documentation/guides/development.md) and
[authentication reference](documentation/reference/api-authentication.md).

## Product and contributor documentation

- [Product charter](documentation/product/charter.md): mission and target developer experience.
- [Capability assessment](documentation/product/assessment.md): verified implementation, gaps, test results and baselines.
- [Roadmap](documentation/ROADMAP.md): product slices and acceptance intent; durable work is tracked in Beads.
- [ADR process](documentation/adr/README.md): accepted decisions and proposals.
- [Contributor instructions](AGENTS.md): repository workflow, Rust idioms and Beads conventions.
- [Changelog](CHANGELOG.md): user-facing release history.

## Licence

Not yet specified.
