# Seder CMS

**A little order in a world of content.**

**Documentation:** [guttenbergovitz.github.io/seder](https://guttenbergovitz.github.io/seder/) — Quick start, User guide, Content modelling, Field types reference, and API guides.

Seder is a self-hosted, headless-first CMS written in Rust. It compiles to a
single `seder` binary, runs on SQLite out of the box (with full PostgreSQL
parity), and pairs a declarative YAML content model with a calm, humanist
editorial workspace. Consuming applications own the frontend.

## Capabilities (`v0.39.0`)

- **Declarative YAML content model (`contenttypes.yaml`):** define collections,
  singletons, reusable components, hierarchical or flat taxonomies, and forms
  in one file or modular YAML imports. Supports publishing scalars (`text`,
  `textarea`, `slug` with per-type/locale uniqueness, `date`, `datetime`,
  `number`, `integer`, `boolean`, `email`, `url`), single and multiple
  `select`, ordered relations with target filters and deletion protection,
  repeatable `collection` (list or grid display), typed `block` variants,
  structured ProseMirror `richtext` (tables, library images, click-to-load
  embeds), `table`, `video`, `location` with geocoding, bounded `json`,
  read-only `constants`, and an opt-in `seo` preset.
- **Safe schema evolution:** startup and `task schema:plan` compare semantic
  schema changes against stored drafts and published snapshots, with explicit
  data migrations (`seder migrate`) for renames, conversions, and localisation
  toggles.
- **Multi-language localisation:** instance-level `locales` and fallback chains
  with per-content-type policies (`shared`, field-level `fields` overlays, or
  full `document` editions), independent locale publication, translation
  completeness tracking, and `hreflang` alternates.
- **Headless APIs — REST, GraphQL, and native MCP:**
  - **REST (`/api/v1`):** published reads, slug lookup, authenticated draft
    CRUD, signed consumer draft-preview URLs, translations, revisions, audit
    log, locale-aware full-text search & autocomplete, and public form
    submissions.
  - **GraphQL (`/graphql`):** public queries, typed filtering/sorting, inverse
    relation lookups, full-text search, and authenticated mutations.
  - **Native MCP server (`/mcp`):** Streamable HTTP JSON-RPC 2.0 endpoint for
    AI agents and layout builders with schema introspection, live dry-run
    validation (`validate_document`), search, preview, and configurable
    read-only or draft-authoring policy under **Settings → Agent access (MCP)**.
- **Native full-text search & autocomplete:** opt-in `searchable: true` fields
  (including flattened `richtext` bodies) backed by SQLite FTS5 and PostgreSQL
  `tsvector` + GIN across REST, GraphQL, MCP, and Admin `⌘K` search.
- **Configurable forms & SMTP mailer:** define `forms:` in YAML reusing the
  shared field validator, accept submissions via `/api/v1/forms/{key}/submissions`
  (rate limit, silent honeypot, RFC 9457 validation errors), send non-blocking
  SMTP email (`lettre`, pure Rust) and webhook notifications, and triage
  submissions in the **Admin Forms Inbox** with drawers and CSV export.
- **Custom roles, ownership conditions & field-level permissions:** Directus-style
  **Settings → Roles & permissions** matrix persisted in SQLite and PostgreSQL
  with record-level scopes (`all` / `own` / `none`) and field-level rules
  (`editable` / `readonly` / `hidden`) enforced consistently across Admin,
  REST, GraphQL, and MCP.
- **Media library & image variants:** local uploads with alternative text and
  focal points, drag-and-drop gallery, inline upload drawers in editors, and
  focal-point derivatives served by embedded
  [Murklet](https://github.com/guttenbergovitz/murklet).
- **Humanist editorial workspace & design system:** server-rendered, self-hosted
  light/dark admin UI with collapsible icon rail, Sanity-style searchable
  records pane, configurable editor tabs/collapsible sections, revision history
  and restore, scheduled publication/expiry, `⌘K` command palette, and a live
  Atomic Design component catalogue at `/design-system` (69 specimens).

See [STATUS.md](STATUS.md) for the verified scope, [CHANGELOG.md](CHANGELOG.md)
for release history, and the [ADR index](documentation/adr/README.md) for
accepted architectural decisions.

## Quick start

Requirements: Rust `1.100.1` (pinned in `rust-toolchain.toml`),
[Task](https://taskfile.dev), and a Docker-compatible runtime for `task dev`.

```sh
task --list        # Discover project tasks
task dev           # Run Seder + PostgreSQL via Docker Compose
task check         # Format, Clippy (-D warnings), Rust tests, check & docs
```

With `task dev` running:

- **Admin workspace:** `http://127.0.0.1:3000/admin/login`
- **GraphQL playground:** `http://127.0.0.1:3000/graphql`
- **Component catalogue:** `http://127.0.0.1:3000/design-system`

### Running directly (SQLite)

```sh
cargo run --locked --bin seder -- init          # Scaffold starter contenttypes.yaml
ADMIN_USERNAME=admin ADMIN_PASSWORD=change-me \
  cargo run --locked --bin seder                # Start on 127.0.0.1:3000
```

Useful CLI subcommands:

- `seder init` — scaffold a starter schema and configuration.
- `seder schema-plan` — dry-run semantic schema checks against stored records.
- `seder migrate` — run explicit schema data migrations.
- `RECOVERY_PASSWORD=... seder reset-admin <username>` — recover administrator access.

[`.env.example`](.env.example) lists every supported environment variable
(database, auth, `SMTP_*` mailer, `MCP_MODE`, `ENABLE_PUBLIC_HTML`, `TRASH_RETENTION_DAYS`,
`ENABLE_COMPONENT_CATALOGUE`). Seder reads the process environment only; see
the [configuration reference](documentation/reference/configuration.md),
[development guide](documentation/guides/development.md), and
[deployment guide](documentation/guides/deployment.md).

## Define content and forms

Schemas live in [`contenttypes.yaml`](contenttypes.yaml) (or
[split across imported YAML files](documentation/reference/contenttypes-yaml.md#splitting-a-schema-into-files)):

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    seo: true
    admin:
      layout: sections
    fields:
      title: {type: text, required: true, max_length: 120, searchable: true}
      slug: {type: slug, uses: title}
      body: {type: richtext, searchable: true}
      cover_image: {type: image, admin: {placement: sidebar}}

forms:
  contact:
    name: Contact
    honeypot: website
    notify:
      subject: "New enquiry from {{ name }}"
      reply_to: "{{ email }}"
    fields:
      name: {type: text, required: true, max_length: 120}
      email: {type: email, required: true}
      message: {type: textarea, required: true, max_length: 2000}
```

See the [`contenttypes.yaml` reference](documentation/reference/contenttypes-yaml.md)
for every field type, presentation option, and localisation policy.

## Consume the APIs

- **REST (`/api/v1`):**
  ```sh
  curl http://127.0.0.1:3000/api/v1/content/articles
  curl "http://127.0.0.1:3000/api/v1/search?q=harbour"
  ```
  Authenticated writes and draft reads use personal API bearer tokens minted
  under **My account** (`/admin/account`). See the
  [REST API reference](documentation/reference/rest-api.md) and
  [authentication reference](documentation/reference/api-authentication.md).
- **GraphQL (`/graphql`):**
  ```graphql
  query {
    listDocuments(type: "articles", options: {limit: 10}) { id data }
  }
  ```
  See the [GraphQL reference](documentation/reference/graphql-api.md).
- **MCP (`/mcp`):** JSON-RPC 2.0 over Streamable HTTP with
  `Authorization: Bearer <personal-api-token>`. Defaults to `read_only` and can
  be configured under **Settings → Agent access (MCP)** (ADR 0077).

## Documentation

- [Product charter](documentation/product/charter.md): mission and developer experience principles.
- [Status](STATUS.md): verified release capabilities, test status, and remaining work.
- [Roadmap](documentation/ROADMAP.md): completed product slices and next horizons (durable tasks live in Beads).
- Architecture: [overview](documentation/architecture/00-overview.md), [content model](documentation/architecture/02-content-model.md), [storage](documentation/architecture/03-storage.md), and [admin](documentation/architecture/05-admin.md).
- [ADR index](documentation/adr/README.md): accepted architectural decisions and proposals.
- [Design system](documentation/design-system/README.md): tokens, typography, layout primitives, and [component catalogue](documentation/design-system/catalogue.md).
- [Glossary](GLOSSARY.md): Seder content-model terminology.
- [Contributor instructions](AGENTS.md): repository workflow, Rust idioms, design-system rules, and Beads conventions.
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
