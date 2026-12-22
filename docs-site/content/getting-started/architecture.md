+++
title = "Architecture and stack"
description = "Core architectural principles, workspace boundaries, and the rationale behind Seder's technology choices."
weight = 5
+++

Seder is designed to stay small, predictable, and easy to operate for years without accumulating external services or framework churn. This page explains the main architectural decisions and why each piece of the stack was chosen.

## Core architectural principles

### 1. Headless-first, single binary

Consuming applications (Next.js, Astro, SvelteKit, Nuxt, native apps, or static site generators) own public presentation and caching. Seder focuses on content modelling, editorial workflows, media, and delivery APIs (`/api/v1`, `/graphql`, `/mcp`), compiled into a single `seder` executable.

**Why:** keeping the CMS as one self-contained binary removes the operational overhead of managing a separate Node runtime, reverse-proxied frontend build, Redis queue, or search daemon just to run a content repository.

### 2. YAML for structure, database for operational state

Content types, fields, taxonomies, localisation policies, and forms are declared in YAML (`contenttypes.yaml` and optional `imports:`). Editorial records, translations, revisions, user accounts, sessions, personal API tokens, custom roles, MCP access mode, and form submissions live in SQLite or PostgreSQL.

**Why:** schema changes belong in Git where they can be reviewed, diffed, and checked against stored data (`seder schema-plan`) before deployment. Operational state — publishing a draft, rotating an API token, adjusting a role's field permissions, or triaging a form submission — must happen live in Admin without a code release.

### 3. Centralised domain rules

Admin HTML handlers, REST (`/api/v1`), GraphQL (`/graphql`), and MCP (`/mcp`) are thin transport layers over one shared `application` crate. Validation, localisation fallback resolution, publication lifecycle, search indexing, and role/field policy enforcement (`TypePolicy`) live in one place.

**Why:** an editor in Admin, a script using REST, a frontend querying GraphQL, and an AI agent connected over MCP all obey the exact same validation, ownership (`own` / `all` / `none`), and field-visibility (`editable` / `readonly` / `hidden`) rules. Behaviour cannot drift between surfaces.

### 4. SQLite by default, PostgreSQL with full parity

Seder ships with bundled SQLite out of the box and supports PostgreSQL through the same `Repository` trait. Both backends implement identical semantics for transactions, singleton uniqueness, taxonomy cycle prevention, `record_translations`, and native full-text search (SQLite FTS5 and PostgreSQL `tsvector` + GIN).

**Why:** local development and single-node deployments start in seconds with zero external database setup, while teams that need multi-instance hosting or managed database infrastructure can switch `DATABASE_URL` to PostgreSQL without changing their schema or queries.

### 5. Server-rendered Admin UI with progressive enhancement

The Admin workspace is rendered on the server in Rust using shared UI primitives and semantic CSS tokens, enhanced selectively with small browser scripts (for ProseMirror rich text, inline drawers, focal-point picking, and the `⌘K` command palette).

**Why:** server-rendered HTML keeps the workspace fast, accessible, and resilient without maintaining a sprawling client-side state layer or JavaScript framework upgrade cycle. Reusable UI patterns are developed first in the `/design-system` catalogue and verified in both light and dark themes.

### 6. Explicit safety boundaries

Several deliberate limits protect editorial data and operators:

- **Draft and published separation:** saving a draft never mutates the live published snapshot until an authorised user publishes or schedules it.
- **Structured rich text:** `richtext` stores validated ProseMirror JSON rather than arbitrary raw HTML, preventing broken markup and XSS across consuming frontends.
- **Safe schema evolution:** startup refuses silent data loss unless a schema change is explicitly acknowledged (`ACCEPT_SCHEMA_CHANGE=1`) or migrated (`seder migrate`).
- **Guarded agent access:** `/mcp` defaults to read-only and never auto-publishes records, even in `draft_write` mode.
- **Short-lived preview tokens:** decoupled draft previews use stateless HMAC-SHA256 tokens scoped to a single record and locale instead of exposing admin credentials to browsers.

For the full list of implemented guarantees and explicit operational limits, see [System guarantees](@/developer-guide/guarantees.md).

## Workspace layout

The Rust workspace is split into four crates with a strict one-way dependency flow (`api → application → storage` and `schema`):

| Crate | Responsibility |
| --- | --- |
| `crates/schema` | Parses `contenttypes.yaml` and modular imports, validates all 22 field types, resolves fallbacks and SEO presets, normalises rich text and slugs, and computes semantic schema diffs. Has no database or HTTP dependencies. |
| `crates/storage` | Defines the `Repository` trait and implements it with full parity in SQLite (`rusqlite`) and PostgreSQL (`tokio-postgres`), including FTS5 / `tsvector` search indexes and migrations. |
| `crates/application` | Implements `ContentService`, publication lifecycle, scheduled release, localisation resolution, `TypePolicy` permission evaluation, media storage with Murklet derivatives, oEmbed lookups, and the SMTP mailer. |
| `crates/api` | Compiles the `seder` binary: HTTP routing (`axum`), REST `/api/v1`, GraphQL `/graphql`, native MCP `/mcp`, signed preview tokens, server-rendered Admin workspace, `/design-system` catalogue, and CLI subcommands. |

## Technology stack

Seder prefers the Rust standard library and focused, well-maintained crates over large meta-frameworks.

| Layer | Choice | Rationale |
| --- | --- | --- |
| Language & runtime | Rust (pinned toolchain) + `tokio` | Memory safety, low memory footprint, predictable latency, and single-binary deployment with no external runtime. |
| HTTP server | `axum` | Ergonomic, strongly typed extractors built directly on `tower` and `hyper`, keeping REST, GraphQL, MCP, and Admin in one router. |
| GraphQL | `async-graphql` | Generates schema types and queries dynamically from `Registry` while sharing `ContentService` with REST and Admin. |
| Storage | `rusqlite` (bundled) & `tokio-postgres` | Zero-dependency SQLite by default and direct, async PostgreSQL support without an opaque ORM layer. |
| Serialisation | `serde`, `serde_json`, `serde_yaml` | Strict schema parsing (`deny_unknown_fields`) catches configuration typos immediately on startup. |
| Security & crypto | `argon2`, `sha2`, `getrandom`, `rustls` | Modern password hashing (Argon2id), constant-time HMAC-SHA256 preview tokens, and pure-Rust TLS (`rustls` + `ring`) avoiding OpenSSL system dependencies. |
| Email & templates | `lettre` (rustls) & `minijinja` | Pure-Rust async SMTP delivery for form notifications with clean Jinja-style template interpolation. |
| Image derivatives | Embedded `murklet` | Generates focal-point cropped thumbnails and responsive variants in-process without requiring ImageMagick or an external image proxy. |
| Rich text editor | ProseMirror | Mature, schema-enforced structured document editing that outputs clean JSON ASTs instead of raw HTML. |
| Verification & docs | Cargo tests, Playwright, Zola | Unit and integration tests cover every crate; Playwright verifies real Admin workflows in Chromium across light and dark themes; Zola builds this static handbook with zero runtime JS frameworks. |

{% notice() %}
Architectural choices that alter a system boundary, dependency, data model, or API contract are recorded as Architecture Decision Records (ADRs) in the repository under `documentation/adr/`.
{% end %}
