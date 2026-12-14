# Seder CMS

**A little order in a world of content.**

Seder is an independent Rust CMS project, evolving toward a lightweight,
self-hosted, headless CMS inspired by Bolt's declarative content model and
editorial experience. Consuming applications own the frontend.

## Seder 0.19.0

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
REST content delivery and locale editions remain on the
[roadmap](documentation/ROADMAP.md). The built-in theme serves the admin.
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
Compose credentials and how to check an intentional schema change.
Preview the shared admin controls at `http://127.0.0.1:3000/design-system`.

To run outside Compose, use `cargo run --locked -p api` from the project
root. Set `ADMIN_USERNAME` and `ADMIN_PASSWORD` together to enable the admin
login. Set `GRAPHQL_ADMIN_TOKEN` to enable GraphQL mutations.
[`.env.example`](.env.example) lists every setting; Seder reads the process
environment only, so load a copy with `set -a; . ./.env; set +a` or
`docker run --env-file .env`. The
The [configuration reference](documentation/reference/configuration.md)
describes each setting. The content schema can be
[split into files](documentation/reference/contenttypes-yaml.md#splitting-a-schema-into-files).
The [deployment guide](documentation/guides/deployment.md) covers
production with Docker or a plain binary.

## Define content

Content types live in [`contenttypes.yaml`](contenttypes.yaml). Each type
lists its fields; the admin forms, validation and GraphQL documents follow
from it:

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true, max_length: 100}
      body: {type: richtext}
      cover_image: {type: image}
```

The [`contenttypes.yaml` reference](documentation/reference/contenttypes-yaml.md)
lists every field type and option. This release also ships an existing
[MiniJinja record template](themes/default/templates/record.html) used by
the HTML routes. The transition to API delivery is tracked in the roadmap.

## Use the API

GraphQL is served at `/graphql`, with a playground on `GET /graphql`. Reads
return published content; mutations need
`Authorization: Bearer <GRAPHQL_ADMIN_TOKEN>`:

```graphql
query {
  listDocuments(type: "articles", options: {limit: 10}) { id data }
}
```

See the [GraphQL reference](documentation/reference/graphql-api.md) and the
[authentication reference](documentation/reference/api-authentication.md).

## Product and contributor documentation

- [Product charter](documentation/product/charter.md): mission and target developer experience.
- [Capability assessment](documentation/product/assessment.md): historical Slice 0 findings and baselines.
- [Roadmap](documentation/ROADMAP.md): product slices and acceptance intent; durable work is tracked in Beads.
- Architecture: [overview](documentation/architecture/00-overview.md), [content model](documentation/architecture/02-content-model.md), [storage](documentation/architecture/03-storage.md) and [admin](documentation/architecture/05-admin.md).
- [ADR process](documentation/adr/README.md): accepted decisions and proposals.
- [Design system](documentation/design-system/README.md): admin colours, typography, tokens, layout and components.
- [Glossary](GLOSSARY.md): Seder content-model terms.
- [Contributor instructions](AGENTS.md): repository workflow, Rust idioms and Beads conventions.
- [Changelog](CHANGELOG.md): user-facing release history.

## Licence

© 2026 Krzysztof Krzyś. Seder is licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE), or
- [MIT Licence](LICENSE-MIT),

at your option. Unless you explicitly state otherwise, any contribution
intentionally submitted for inclusion in Seder, as defined in the Apache-2.0
licence, shall be dual licensed as above, without any additional terms or
conditions.

Bundled fonts use the SIL Open Font Licence and icons the Lucide ISC
licence; their notices are in `crates/api/src/admin/assets`.

---

In memory of Bob den Otter, creator of Bolt CMS. A focused and kind man.
