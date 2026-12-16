# ADR 0082: OpenAPI 3.1 specification, TypeScript codegen, and REST relation expansion

- **Status:** Accepted
- **Date:** 2026-12-16

## Context

Seder declares its entire content model in `contenttypes.yaml`, yet REST
consumers (`/api/v1`) currently have no machine-readable contract or generated
client types, and reading records with relations or media requires follow-up
requests (or switching to GraphQL). Competing headless CMS platforms such as
Payload and Strapi win developer adoption largely through first-class TypeScript
types and single-request relation population.

At the same time, Seder must remain a single Rust binary with zero runtime Node
dependencies and must enforce `TypePolicy` (`all`/`own`/`none` and
`editable`/`readonly`/`hidden`) identically across REST, GraphQL, MCP, and
Admin.

## Options considered

### Option A: Keep REST minimal and direct consumers to GraphQL for typing and relations

- Benefits: Zero additional surface area in REST or the CLI.
- Costs and risks: Forces REST-first frontends (Astro, SvelteKit, static
  generators, mobile apps) to hand-maintain TypeScript interfaces and issue
  N+1 queries for media and relations.

### Option B: Generate OpenAPI 3.1 and TypeScript types directly from `ContentRegistry`, and add bounded `?expand=` to REST

- Benefits:
  - `GET /api/v1/openapi.json` is generated deterministically in-process from
    the loaded YAML `ContentRegistry` with no external build step.
  - `seder codegen ts` emits zero-dependency `.d.ts` interfaces for every
    collection, singleton, taxonomy, component, block variant, and form directly
    from `contenttypes.yaml`.
  - Bounded `?expand=field1,field2` (with optional dot notation up to depth 2,
    e.g. `?expand=cover,author.avatar`) resolves published media derivatives and
    related records in one request whilst enforcing `TypePolicy` and cycle
    protection.
- Costs and risks:
  - Requires keeping OpenAPI schema generation aligned with REST response
    shapes and field types.
  - Unbounded `?expand=` could create expensive fan-out queries if depth and
    fan-out limits are not enforced strictly.

## Decision

Adopt Option B:

1. **Runtime OpenAPI 3.1:** expose `GET /api/v1/openapi.json` reflecting the
   active `ContentRegistry` (public delivery endpoints, authenticated CRUD,
   search, forms, and typed schemas for each declared content type).
2. **CLI TypeScript codegen:** add `seder codegen ts [--out <path>]` to emit
   deterministic TypeScript type definitions (collections, singletons,
   taxonomies, components, blocks, SEO, media, and REST response envelopes)
   from `SCHEMA_PATH` without requiring a running database.
3. **Bounded REST relation expansion:** support `?expand=<csv>` on published
   single-record and list endpoints with a maximum depth of `2`, explicit cycle
   detection, and full `TypePolicy` field filtering on expanded targets.
   Expanded values attach alongside or replace raw IDs using a consistent
   `_expanded` envelope (or configurable contract finalised before acceptance)
   so existing REST clients remain backwards-compatible.

## Consequences

- REST consumers gain compile-time type safety and single-request hydration
  without leaving the single-binary model.
- Existing REST payloads remain unchanged when `?expand=` is omitted.
- Public HTTP caching (`ETag` / `Cache-Control`) must account for `?expand=`
  parameters (which are already part of the effective request URI) and avoid
  serving private or draft target records through public expansion.
