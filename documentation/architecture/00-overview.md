# Overview

## What this is

A headless-first content management system written in Rust. Content types are
defined in YAML files kept under version control. The same definitions drive
storage, validation, a REST API, a GraphQL schema and an OpenAPI
specification. The admin panel is a thin client of the public API.

## Goals

- **Code-defined content model.** Record types — collections, singletons and
  taxonomies on one engine — are declared in `contenttypes.yaml`. No schema
  is created through a user interface. Changes are diffable and deployable.
- **Headless-first.** The API is the product. The system renders no public
  frontend.
- **Recursive field types.** Repeater and Block fields allow nested,
  repeatable content structures defined by the schema.
- **Localisation.** Per-field translation with locale fallback chains;
  one record identity across languages.
- **Versioning.** Every save is a snapshot revision; drafts are unpublished
  revisions; publication can be scheduled.
- **Forms.** Code-defined forms with server-side validation, stored
  submissions and email/webhook handlers.
- **Multi-database.** SQLite, PostgreSQL and MySQL behind one storage
  abstraction. SQLite for development and small installations; PostgreSQL is
  the recommended production engine.
- **Two API interfaces, one source of truth.** REST documented by a derived
  OpenAPI 3.1 specification, and GraphQL with a schema derived from the same
  definitions.
- **Cloud-deployable.** Stateless binary, externalised configuration, media on
  local disk or S3-compatible object storage. AWS is the reference
  environment.

## Non-goals

- A plugin system. Excluded deliberately at this stage.
- Importers from other CMS platforms (Bolt, WordPress). Out of scope.
- A public, server-rendered website. Consumers build their own frontends.
- UI-driven schema editing. Schema lives in files.

## System diagram

```
            contenttypes.yaml
                   │
                   ▼
            ┌────────────┐
            │   schema   │  typed definitions, validation
            └────────────┘
              │    │    │
        ┌─────┘    │    └──────┐
        ▼          ▼           ▼
   ┌────────┐  ┌───────┐  ┌──────────┐
   │storage │  │  api  │  │ openapi  │
   └───┬────┘  └───┬───┘  └──────────┘
       │           │
       ▼           ▼
  SQLite /     REST + GraphQL
  Postgres /       ▲
  MySQL            │
               ┌───┴────┐      ┌─────────────┐
               │ admin  │      │  consumers  │
               └────────┘      └─────────────┘

  media: local disk │ S3-compatible object storage
```

## Crates

| Crate     | Responsibility                                        |
|-----------|-------------------------------------------------------|
| `schema`  | YAML parsing, typed field definitions, validation. No I/O. |
| `storage` | Persistence abstraction, query building, migrations, search. |
| `api`     | REST and GraphQL handlers, auth, OpenAPI derivation.  |
| `admin`   | Server-rendered admin panel, client of the public API. |
| `media`   | Storage drivers (disk, S3), image presets.            |

Details: `01-crates.md`.

## Where things are decided

- Content model: `02-content-model.md`, `reference/contenttypes-yaml.md`.
- Storage engines and trade-offs: `03-storage.md`, `adr/0003-multi-database.md`.
- API behaviour: `04-api.md`, `adr/0006-api-standards.md`.
- Decisions and their rationale: `adr/`.
