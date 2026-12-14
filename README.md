# Seder CMS

**A little order in a world of content.**

In memory of Bob den Otter, creator of Bolt CMS. A focused and kind man.

Seder is an independent Rust CMS project, evolving toward a lightweight,
self-hosted, content-first system inspired by Bolt's declarative content
model, editorial experience and template-driven rendering.

## Seder 0.14.0

YAML content types drive server-rendered forms for validated publishing
fields, single and multiple choices, ordered relations, repeatable
collections, typed blocks, structured rich text with tables and a `table`
field, embeds of videos, posts and maps, a `video` field with oEmbed
previews, and custom labels, help and hidden or read-only fields. Editors pick
referenced records by name, publish from the editor with status-aware
actions, schedule publication and expiry, and can inspect the API response
of a draft. Types can arrange fields in tabs and a publishing sidebar,
derive blank values from other fields, and opt in to an SEO preset.
Editors can reuse a component such as a CTA across pages and publish it
independently. A media library stores uploads with alternative text and a
focal point; `file` and `image` fields and rich text reference them, and an
embedded [Murklet](https://github.com/guttenbergovitz/murklet) serves
focal-point image variants. Schema changes are checked against stored
content before start, with a dry run in `task schema:plan`. Draft previews and public pages
use the corresponding content versions. SQLite is the default, with a
PostgreSQL adapter and separate integration tests. GraphQL supports public
reads and authenticated writes.

The development build includes a catalogue with 52 component examples.
The example Articles collection includes the SEO preset and its search preview.
Locale editions and fallback, and
installable themes remain on the [roadmap](documentation/ROADMAP.md).
See [STATUS.md](STATUS.md) for the verified release scope and remaining work.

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
- [Capability assessment](documentation/product/assessment.md): historical Slice 0 findings and baselines.
- [Roadmap](documentation/ROADMAP.md): product slices and acceptance intent; durable work is tracked in Beads.
- [ADR process](documentation/adr/README.md): accepted decisions and proposals.
- [Design system](documentation/design-system/README.md): admin colours, typography, tokens, layout and components.
- [Glossary](GLOSSARY.md): Seder content-model terms.
- [Contributor instructions](AGENTS.md): repository workflow, Rust idioms and Beads conventions.
- [Changelog](CHANGELOG.md): user-facing release history.

## Licence

Not yet specified.
