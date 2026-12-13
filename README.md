# Seder CMS

**A little order in a world of content.**

In memory of Bob den Otter, creator of Bolt CMS. A focused and kind man.

Seder is an independent Rust CMS project, evolving toward a lightweight,
self-hosted, content-first system inspired by Bolt's declarative content
model, editorial experience and template-driven rendering.

## Current state

YAML-defined content types drive server-rendered admin forms with multiline
text, constrained choices, repeatable collections, slugs, dates, datetimes
and numbers.
Authenticated editors can save drafts, preview and publish them, and public
routes render published records. GraphQL remains
available for public reads and authenticated content mutations. SQLite is the
default. The PostgreSQL adapter has a separate integration test suite.
Project initialisation, theme inheritance, media management,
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

With `task dev`, open `http://127.0.0.1:3000/admin/login`. The
[development guide](documentation/guides/development.md) covers the local
Compose credentials and how to acknowledge an intentional schema change.
Preview the shared admin controls at `http://127.0.0.1:3000/design-system`.

To run outside Compose, use `cargo run --locked -p api` from the project
root. Set `ADMIN_USERNAME` and `ADMIN_PASSWORD` together to enable the admin
login. Set `GRAPHQL_ADMIN_TOKEN` to enable GraphQL mutations. See
[`.env.example`](.env.example) and the [authentication
reference](documentation/reference/api-authentication.md).

## Product and contributor documentation

- [Product charter](documentation/product/charter.md): mission and target developer experience.
- [Capability assessment](documentation/product/assessment.md): verified implementation, gaps, test results and baselines.
- [Roadmap](documentation/ROADMAP.md): product slices and acceptance intent; durable work is tracked in Beads.
- [ADR process](documentation/adr/README.md): accepted decisions and proposals.
- [Design system](documentation/design-system/README.md): admin colours, typography, tokens, layout and components.
- [Glossary](GLOSSARY.md): Seder content-model terms.
- [Contributor instructions](AGENTS.md): repository workflow, Rust idioms and Beads conventions.
- [Changelog](CHANGELOG.md): user-facing release history.

## Licence

Not yet specified.
