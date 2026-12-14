# Overview

## Current implementation

Seder is a Rust workspace with four crates: `schema`, `storage`, `application`
and `api`. The API serves the GraphQL contract and a server-rendered admin
workflow. Content is stored as revision snapshots in SQLite or PostgreSQL;
public reads resolve through the published revision pointer. See the
[capability assessment](../product/assessment.md) and [status](../../STATUS.md)
for verified behaviour and remaining gaps.

The admin workflow with scheduled publication, bootstrap authentication, the
media library with image variants, schema change checks and the public record
renderer are implemented. Project initialisation, REST/OpenAPI endpoints,
multiple user roles, localisation, template inheritance and theme fallback
remain planned. Their direction is captured in the
[product charter](../product/charter.md) and [roadmap](../ROADMAP.md).

## Target architecture

Seder keeps a headless GraphQL API and can render a published record as a
public page. The API, admin and renderer use shared application services and
storage rules. ADR 0024 and ADR 0026 are accepted. This diagram shows the
implemented Slice 1 boundary, not the complete target system.

```mermaid
flowchart TD
  Config[Configuration] --> Registry[Validated schema registry]
  Registry --> Services[Application services]
  GraphQL[GraphQL transport] --> Services
  Admin[Admin interface] --> Services
  Templates[Public renderer] --> Services
  Services --> Storage[Storage interface]
  Storage --> SQLite
  Storage --> PostgreSQL
```

## Product goals

- **Code-defined content model.** Record types — collections, singletons and
  taxonomies on one engine — are declared in `contenttypes.yaml`. No schema
  is created through a user interface. Changes are diffable and deployable.
- **Headless-capable.** GraphQL remains available to external consumers;
  developers may also use Seder's public renderer.
- **Recursive field types.** Repeater and Block fields allow nested,
  repeatable content structures defined by the schema.
- **Localisation.** Per-field translation with locale fallback chains;
  one record identity across languages.
- **Versioning.** Every save is a snapshot revision; drafts are unpublished
  revisions; publication can be scheduled.
- **Forms.** Code-defined forms with server-side validation, stored
  submissions and email/webhook handlers.
- **Multi-database.** SQLite and PostgreSQL are supported by the current
  storage crate; SQLite is the proposed default for small self-hosted sites.
- **Shared content rules.** The application crate serves GraphQL, admin and
  rendering interfaces without internal HTTP calls.

## Non-goals

- A plugin system. Excluded deliberately at this stage.
- Importers from other CMS platforms (Bolt, WordPress). Out of scope.
- A visual page builder or arbitrary application runtime.
- UI-driven schema editing. Schema lives in files.

## Current crates

| Crate     | Responsibility                                        |
|-----------|-------------------------------------------------------|
| `schema`  | YAML parsing, typed field definitions, validation. No I/O. |
| `storage` | SQLite and PostgreSQL JSON records, revisions and publication pointers. |
| `application` | Shared content validation, lifecycle services and MiniJinja rendering. |
| `api`     | Axum GraphQL, admin authentication, forms and public record routes. |

Future slices extend these boundaries with broader query planning, schema
evolution, media, localisation and theme support.
