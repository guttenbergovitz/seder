# Findings: Directus

Scope: Directus 9–11, as the reference for database-first architecture and
pragmatic API design in a headless system (Node.js).

## Content model

- **Database-first**: Directus wraps an *existing* SQL database. Collections
  are tables, fields are columns, relations are foreign keys — discovered and
  managed through the app. The inverse of our approach (we derive storage
  from declarations; Directus derives declarations from storage).
- Collections, fields and relations are UI-manageable, but the entire data
  model is exportable as a **schema snapshot** (YAML/JSON) that can be
  diffed and applied across environments — their answer to code-defined
  structure.
- **Singletons** (one-record collections, e.g. "homepage settings") are a
  first-class collection kind. Simple, obviously useful, absent from Bolt and
  our current grammar.
- No special taxonomy concept: categories are an ordinary collection with a
  self-relation. Consistent with the Drupal/Wagtail conclusion that taxonomy
  is not special.

## Fields and relations

- Field types are pragmatic: inputs (text, JSON, datetime), selections,
  **relational types as first-class fields** (many-to-one, one-to-many,
  many-to-many, many-to-any), and **presentation/group fields** that exist
  only for the admin layout. Relational fields with explicit junction tables
  make relation metadata (ordering, extra columns) natural — our UUID-array
  relations cannot express that.
- **Translations field type**: a dedicated interface backed by a junction
  collection holding per-language field values. Localisation is modelled as
  an ordinary relation — no special engine machinery.

## Versioning and workflow

- **Content versioning** (since 10.10): named versions of a record (e.g.
  "draft", "campaign-summer"), each a full delta stored separately,
  promotable to the main record via review. Verified:
  `api/src/database/migrations/20230823A-add-content-versioning.ts`,
  `api/src/services/versions.ts`. Versions exist alongside the published
  main record, not as a linear history.
- **Activity/revisions log**: every change recorded; revisions revertible
  (`api/src/services/revisions.ts`, `api/src/services/activity.ts`).
- Roles and permissions are granular to collection/field/action — an area we
  have not yet scoped at all.

## API

- Auto-generated REST and GraphQL from the schema — the same derivation we
  committed to, validated at scale.
- Global query parameters (`fields`, `filter`, `deep`, `sort`, `search`) work
  uniformly across collections. `deep` controls relational expansion —
  functionally our `depth`.

## Worth taking

- **Singletons** as a collection kind. Cheap, high-value.
- Many-to-many with junction metadata (ordering of related items) — likely
  needed for e.g. curated article lists; decide in synthesis.
- Uniform query parameters across all collections.
- Permissions granularity as a known upcoming scope, not an afterthought.

## Deliberately not taking

- Database-first model management. Our YAML registry is the source of truth;
  Directus's discovery machinery exists to serve the opposite philosophy.
- UI-defined schema (snapshots notwithstanding).
- Versioning as named parallel versions — we prefer Wagtail-style linear
  revisions with draft state; named versions can layer on later if needed.
