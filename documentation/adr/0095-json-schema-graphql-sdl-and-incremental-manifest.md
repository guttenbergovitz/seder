# ADR 0095: Standalone JSON Schema 2020-12, GraphQL SDL export, and incremental SSG manifest

- **Status:** Accepted
- **Date:** 2026-12-23

## Context

[ADR 0093](0093-content-engineering-guarantees-contract.md) positions Seder on
verifiable contracts and clean consumer primitives rather than maintaining
generator-specific frontend plugins (for Hugo, Zola, Astro, or Next.js).
[ADR 0094](0094-api-contract-idempotency-and-standards-alignment.md) aligned
the live REST, GraphQL, localisation, and OpenAPI 3.1 contracts and guarded
them with automated spec-vs-implementation tests.

Three standards and consumer primitives remain to complete the contract
surface:

1. **Standalone JSON Schema (Draft 2020-12) for content and configuration:**
   - Consumers validating exported YAML/JSON records, building Astro/Zod
     collections, or linting content pipelines in CI should not have to parse a
     full OpenAPI document to obtain JSON Schema definitions.
   - Schema authors editing `contenttypes.yaml` benefit from a machine-readable
     JSON Schema for the YAML schema format itself (`# yaml-language-server: $schema=...`),
     giving immediate editor validation and autocompletion in VS Code, Zed, and
     IntelliJ without custom IDE plugins.
2. **Deterministic GraphQL SDL export:**
   - GraphQL consumers (`graphql-codegen`, Relay, Apollo, CI breaking-change
     detectors) expect a database-free `.graphql` SDL artefact generated
     directly from the binary alongside `seder codegen ts` and
     `seder codegen openapi`.
3. **Incremental build manifest for static and hybrid consumers:**
   - Static site generators (Hugo, Zola, Astro) can skip unnecessary rebuilds
     when the CMS exposes a lightweight, cacheable manifest listing every
     published item's `id`, `type`, `slug`, `locale`, `revision`, deterministic
     `content_hash`, and outbound `references`, paired with a `schema_version`
     digest and strong HTTP `ETag` (`304 Not Modified`).

## Decision

Extend `seder codegen` and `/api/v1` with the following database-free codegen
targets and public read endpoints, all documented in OpenAPI 3.1:

1. **`seder codegen json-schema` and `GET /api/v1/schema.json`:**
   - Emit a standalone **JSON Schema Draft 2020-12** document
     (`"$schema": "https://json-schema.org/draft/2020-12/schema"`) containing
     `$defs` for every content type (`{Type}Data`, `{Type}Record`) and form
     (`{Form}FormSubmission`), plus shared value types (`SederRichTextDoc`,
     `SederLocationValue`, `SederVideoValue`, `SederSeoValue`,
     `SederRecordEnvelope`).
   - Serve the same document at `GET /api/v1/schema.json` with public cache
     headers and a strong body-hash `ETag` (`304 Not Modified`).
2. **`seder codegen config-schema`:**
   - Emit a **JSON Schema Draft 2020-12** describing Seder's `contenttypes.yaml`
     schema format (`imports`, `locales`, `collections`, `singletons`,
     `taxonomies`, `components`, `forms`, `webhooks`, all 22 field types,
     `localisation`, `workflow`, `permissions`, `admin`, and `constants`) so
     editors and CI tools can validate schema files offline.
3. **`seder codegen graphql`:**
   - Emit the deterministic GraphQL Schema Definition Language (SDL) from
     `graphql::limited_schema_builder()` without opening a database.
4. **`GET /api/v1/manifest` (incremental SSG primitive):**
   - Public, read-only endpoint accepting optional `?type=` and `?locale=`
     (with strict unknown-parameter rejection returning `400`).
   - Returns:
     - `schema_version`: `"sha256:..."` digest of the canonical loaded schema,
     - `items`: deterministically sorted list of published records, each
       carrying `id`, `type`, `slug`, `locale`, `resolved_locale`, `revision`,
       `updated_at`, `content_hash` (SHA-256 of the canonical public JSON view,
       with `hidden_from_public` stripped), and `references` (`[{ type, id }]`
       for public relation and media references).
   - Emits a strong SHA-256 body-hash `ETag`, `Cache-Control`, and honours
     `If-None-Match` with `304 Not Modified`.
   - Propagates storage errors as `500 Internal Server Error` (never silent
     partial output).

## Consequences

- **No extra dependencies:** JSON Schema Draft 2020-12 reuses the existing
  field schema mapper in `crates/api/src/codegen.rs`; GraphQL SDL uses
  `async-graphql`'s built-in `.sdl()`; the manifest reuses `ContentService`,
  `record_references`, and `sha2`.
- **Zero generator lock-in:** Hugo, Zola, Astro, Next.js, or custom scripts can
  poll `GET /api/v1/manifest` with `If-None-Match`, compute exact changed pages
  plus reverse-dependency invalidations from `references`, and fetch only the
  changed records via REST, Markdown, or GraphQL.
- **Full OpenAPI & route-matrix coverage:** `/api/v1/schema.json` and
  `/api/v1/manifest` are included in `generate_openapi` and guarded by the
  existing OpenAPI route-coverage and REST policy-matrix tests.
