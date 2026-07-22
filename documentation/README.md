# Documentation

## Conventions

- All documentation is written in British English.
- Tone: no-nonsense. State facts, decisions and constraints. Omit filler.
- Every architectural decision is recorded in `adr/` before code is written, not after.
- Documents describe the current state. Plans live in `roadmap.md` and nowhere else.
- When code changes behaviour described here, the document is updated in the same commit.

## Standards and sane defaults

The project follows established standards rather than inventing conventions:

- **OpenAPI 3.1** — the specification is derived from content type definitions. The REST reference is generated from it, never maintained by hand.
- **HTTP semantics per RFC 9110** — correct verbs, status codes and caching (`ETag` / `If-None-Match`). Errors are returned as RFC 9457 problem details. Timestamps are RFC 3339. Pagination is cursor-based.
- **schema.org** — content types may declare a schema.org mapping; published content is then exposed as JSON-LD where the mapping exists.
- **GraphQL** — the schema is derived from the same content type definitions as REST, with identical naming and semantics. One source of truth, two interfaces.

## Structure

```
documentation/
├── README.md                  ← this file: index, conventions
│
├── architecture/              ← how the system is built, current state
│   ├── 00-overview.md         ← the whole system on one page: goals, non-goals, diagram
│   ├── 01-crates.md           ← cargo workspace: schema, storage, api, admin, dependency rules
│   ├── 02-content-model.md    ← content types, fields, Repeater, Block, relations, taxonomies
│   ├── 03-storage.md          ← storage abstraction, SQLite / PostgreSQL / MySQL, JSONB, FTS, migrations
│   ├── 04-api.md              ← REST and GraphQL: versioning, filtering, depth, auth, webhooks
│   ├── 05-admin.md            ← thin admin panel as a client of the public API
│   └── 06-media.md            ← local disk and S3-compatible object storage, image presets
│
├── adr/                       ← Architecture Decision Records, numbered, never rewritten
│   ├── 0001-rust.md           ← why Rust, despite Go being the pragmatic choice
│   ├── 0002-headless-first.md
│   ├── 0003-multi-database.md ← storage abstraction over SQLite, PostgreSQL and MySQL
│   ├── 0004-yaml-content-types.md
│   ├── 0005-graphql.md        ← GraphQL alongside REST from the start
│   ├── 0006-api-standards.md  ← OpenAPI 3.1, RFC 9110/9457/3339, cursor pagination, schema.org
│   ├── 0007-unified-record-engine.md ← collections / singletons / taxonomies on one engine
│   ├── 0008-localisation.md   ← per-field translation, fallback chains
│   ├── 0009-versioning.md     ← snapshot revisions, drafts, retention, scheduling
│   ├── 0010-forms.md          ← code-defined forms, submissions, handlers, spam protection
│   ├── 0011-navigation.md     ← menus as records, reference links, localised labels
│   ├── 0012-media.md          ← media records, focal point, named presets, on-request derivatives
│   ├── 0013-localisation-storage.md ← overlay documents per locale; revisions include overlays
│   ├── 0014-private-uploads.md ← form uploads in a private storage zone, authenticated access
│   ├── 0015-derivative-concurrency.md ← single-flight, pool-bounded derivative generation
│   └── 0016-schema-evolution.md ← schema hash, maintenance mode, explicit migrations
│
├── research/                  ← analysis of existing systems, input to ADRs
│   ├── drupal.md              ← entity/bundle model, per-field translation, revisions
│   ├── wagtail.md             ← StreamField, revisions as JSON snapshots, workflows
│   ├── directus.md            ← database-first, singletons, versioning, uniform query API
│   ├── bolt.md                ← contenttypes.yaml grammar, fields, taxonomies, localisation
│   ├── grav.md                ← blueprints, flex objects, flat-file model
│   ├── forms.md               ← Webform, Payload form-builder, Wagtail, Statamic, Grav forms
│   ├── navigation.md          ← Bolt menu.yaml, Drupal menu links, headless menu patterns
│   ├── media.md               ← image styles, hotspots, renditions, presets, transforms
│   └── synthesis.md           ← deltas against our specification, decisions to take
│
├── reference/                 ← specifications consulted during daily work
│   ├── contenttypes-yaml.md   ← full grammar of the configuration file
│   ├── forms-yaml.md          ← forms grammar, submissions, handlers, spam protection
│   ├── field-types.md         ← catalogue of field types: validation and storage representation
│   ├── rest-api.md            ← generated from the OpenAPI specification, do not edit by hand
│   ├── graphql-schema.md      ← how the GraphQL schema is derived from content types
│   └── schema-org.md          ← mapping of content types and fields to schema.org types
│
├── guides/                    ← step-by-step instructions
│   ├── development.md         ← setup, cargo-watch/bacon, tests, commit conventions
│   └── deployment-aws.md      ← release build, container image, ECS/Fargate, RDS, S3, secrets
│
└── roadmap.md                 ← milestones: done, next, explicitly out of scope
```

## Reading order for newcomers

1. `architecture/00-overview.md` — what this is and what it is not.
2. `adr/` — why it is built this way.
3. `reference/contenttypes-yaml.md` — the heart of the system.
4. The rest as needed.
