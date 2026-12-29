<div align="center">

<img src="docs-site/static/seder-logo.svg" width="160" alt="Seder logo">

# Seder CMS

**A little order in a world of content.**

</div>

Seder is a self-hosted, headless-first CMS written in Rust. It compiles to a
single `seder` binary, runs on SQLite out of the box or on PostgreSQL, and pairs
a declarative YAML content model with a calm editorial workspace. Your frontend
stays yours: Seder serves content through REST, GraphQL and MCP, and gets out of
the way.

**Documentation:** [guttenbergovitz.github.io/seder](https://guttenbergovitz.github.io/seder/)

## What you get

- **A content model in one file.** Collections, singletons, components,
  taxonomies and forms live in `contenttypes.yaml`, or in modular YAML imports.
  Admin forms, validation, REST, GraphQL and MCP schemas are generated from it.
- **Safe schema evolution and store verification.** `seder schema-plan` shows
  what a change does to stored data before you start the server. `seder migrate`
  handles renames, type conversions and localisation toggles explicitly with
  canonical history checks, an exclusive migrator lock and pre-apply SQLite
  backups (`--backup`). `seder verify` proves full store integrity read-only.
- **Localisation.** Instance-wide locales and fallback chains, per-type policies
  (shared, field overlays or full regional editions), independent publication
  per locale, and `hreflang` alternates.
- **Three headless interfaces.** REST under `/api/v1`, GraphQL at `/graphql`,
  and a native Model Context Protocol server at `/mcp` for agents.
- **Search built in.** Full-text search and autocomplete with SQLite FTS5 or
  PostgreSQL `tsvector`, diacritic-insensitive, across the APIs and the `⌘K`
  palette.
- **External sources.** Copy products from a PIM, or items from any JSON API, into
  a collection on a schedule. Fields are mapped explicitly, and an item that
  leaves the source is unpublished with a notice, never silently. Each source
  signs in its own way: a bearer token, a header or query key, HTTP Basic or
  OAuth 2.
- **Records inside text.** Editors place a product, an author or any other record
  as a card between two paragraphs. The text keeps a reference, so a changed name
  appears everywhere.
- **Forms.** Public submissions declared in YAML, validated on the server,
  protected by rate limiting and a honeypot, triaged in the Admin inbox, and
  forwarded by SMTP or webhook.
- **Roles and permissions.** Custom roles with record scopes (`all`, `own`,
  `none`) and field rules (`editable`, `readonly`, `hidden`), enforced the same
  way in Admin, REST, GraphQL and MCP.
- **Revisions, scheduling and trash.** Every save is a revision. Publishing and
  expiry can be scheduled. Deleted records go to the Trash and can be restored
  as drafts.
- **Media.** Uploads with focal points and crop boxes, and responsive variants
  rendered by the embedded [Murklet](https://github.com/guttenbergovitz/murklet)
  engine. No ImageMagick, no sidecar service.
- **Single sign-on, optionally.** Sign in through any OpenID Connect provider
  such as Google, Microsoft Entra ID, Keycloak or Authentik. Local passwords
  keep working as a break-glass route.

## Quick start

You need Rust (the version is pinned in `rust-toolchain.toml`). For the
PostgreSQL workflow you also need [Task](https://taskfile.dev) and a
Docker-compatible runtime.

```sh
cargo run --locked --bin seder -- init          # scaffold contenttypes.yaml and .env.example
ADMIN_USERNAME=admin ADMIN_PASSWORD=change-me-please COOKIE_SECURE=0 \
  cargo run --locked --bin seder                # serve on port 3000
```

Then open `http://127.0.0.1:3000/`. The welcome page links to the workspace at
`/admin/dashboard` and to the GraphQL playground at `/graphql`.

`ADMIN_USERNAME` and `ADMIN_PASSWORD` create the first administrator only when
the user table is empty. Afterwards, manage accounts under **Settings → Users &
access**.

With Docker and PostgreSQL:

```sh
task dev        # Seder and PostgreSQL via Docker Compose, on port 3000
task --list    # every other task
```

## Define content

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    seo: true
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

The [content modelling guide](https://guttenbergovitz.github.io/seder/developer-guide/content-modelling/)
covers every record kind and option, and the [field types reference](https://guttenbergovitz.github.io/seder/developer-guide/field-types/)
covers all 23 field types.

## Use the APIs

```sh
# Published articles
curl "http://127.0.0.1:3000/api/v1/content/articles?limit=10&locale=en"

# Full-text search
curl "http://127.0.0.1:3000/api/v1/search?q=harbour"

# Authenticated write, with a personal API token from My account.
# Give each token only the rights it needs, and an expiry date.
curl -X POST http://127.0.0.1:3000/api/v1/content/articles \
  -H "Authorization: Bearer $SEDER_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"data": {"title": "Harbour notes"}, "publish": false}'
```

- Writes are partial: a field you leave out keeps its value, and `null` clears it. Publishing
  is explicit on every interface: `publish: true` publishes on save, and omitting it saves a
  draft.
- **REST** (`/api/v1`) serves published content, slug lookups, drafts,
  revisions, translations, signed previews and form submissions.
- **GraphQL** (`/graphql`) offers typed queries, filtering, search and
  mutations, including editorial review and revision-pinned publishing
  (`publishDocument(expectedRevision)`). The playground is at `GET /graphql`.
- **MCP** (`/mcp`) gives agents schema introspection, dry-run validation and
  search. It is read-only by default. Draft writing is an explicit choice under
  **Settings → Agent access (MCP)**, and MCP never publishes on its own.

## Configure and operate

The server reads its configuration from environment variables only. The full
list, with defaults, is in the [configuration reference](https://guttenbergovitz.github.io/seder/getting-started/configuration/).
[`.env.example`](.env.example) shows the common ones.

Useful commands:

| Command | Purpose |
| --- | --- |
| `seder` | Start the server. |
| `seder init [dir]` | Scaffold a starter schema and `.env.example`. |
| `seder schema-plan` | Report what the next start does with schema changes. |
| `seder verify [--json]` | Verify stored records, slugs, relations, media and search index without writing. |
| `seder migrate [--dir d] [--dry-run] [--backup file]` | Run explicit data migrations (with optional pre-apply SQLite backup), or preview lossless/destructive operations. |
| `seder backup <file> [--force]` | Take a consistent online SQLite backup. |
| `seder restore <file> [--force]` | Restore a verified SQLite backup over `DATABASE_URL` (stop the server first). |
| `seder content export\|import [--dry-run] [--prune]` | Export deterministic content snapshots or import them in one transaction. |
| `seder roles export\|import [--dry-run] [--prune]` | Export role snapshots atomically or promote custom roles in one transaction. |
| `seder source preview\|sync <name>` | Try an external source without storing anything, or run it now. |
| `seder codegen ts\|openapi` | Generate TypeScript types or an OpenAPI 3.1 document. |
| `RECOVERY_PASSWORD=… seder reset-admin <user>` | Recover administrator access. |

For production, see the [deployment guide](https://guttenbergovitz.github.io/seder/developer-guide/deployment/).

## Documentation

- [Product charter](documentation/product/charter.md): mission and principles.
- [Status](STATUS.md): verified capabilities, test status and open work.
- [Changelog](CHANGELOG.md): release history.
- [Roadmap](documentation/ROADMAP.md): completed slices and next horizons.
- [Architecture](documentation/architecture/00-overview.md): overview, content model, storage and admin.
- [ADR index](documentation/adr/README.md): accepted decisions and proposals.
- [Design system](documentation/design-system/README.md) and
  [component catalogue](documentation/design-system/catalogue.md).
- [Glossary](GLOSSARY.md) and [contributor guide](AGENTS.md).

## Licence

© 2026 Krzysztof Krzyś. Seder is dual-licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE), or
- [MIT licence](LICENSE-MIT),

at your option. Unless you state otherwise, any contribution you submit is
dual-licensed in the same way, without additional terms.

Bundled fonts use the SIL Open Font Licence. Icons use the Lucide ISC licence.
Their notices are in `crates/api/src/admin/assets`.

---

In memory of Bob den Otter, creator of Bolt CMS.
