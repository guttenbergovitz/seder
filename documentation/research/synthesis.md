# Synthesis

Six systems reviewed against sources: Bolt, Drupal, Grav, Wagtail, Directus,
Payload (`research/*.md`). This document collects what converged, what it
changes in our specification, and which decisions need ADRs.

## 1. Convergent findings

Claims confirmed independently by at least three implementations:

1. **Taxonomy is not special.** Drupal: a vocabulary is a bundle of an
   ordinary fieldable entity. Directus: categories are a collection with a
   self-relation. Wagtail/Directus hierarchy: self-referencing parent.
   Bolt's special-cased `behaves_like` taxonomy is the outlier.
2. **Localisation is per-field.** Drupal (content translation), Bolt
   (`localize: true` + translation table), Payload (`localized: true`).
   Wagtail's per-record copies are the outlier and share nothing structural.
3. **Versioning = JSON snapshot + live pointer.** Wagtail
   (`revisions.py:89-115`), Payload (`_<collection>_versions` snapshots).
   Full history without schema complexity; directly applicable to our
   JSON-document storage. Directus's named parallel versions are a
   different, heavier model.
4. **API derives from the schema.** Payload (REST + GraphQL from config),
   Directus (same), Drupal (JSON:API from the entity model). Our derivation
   plan is the mainstream, proven path.
5. **Single-record types exist everywhere except Bolt.** Payload *globals*,
   Directus *singletons*. A real gap in our grammar.
6. **EAV storage is the trap.** Bolt's per-field-row model is its heaviest
   legacy cost; everyone else stores documents or columns. Our single-JSON
   document stands.

## 2. Deltas against `reference/contenttypes-yaml.md`

| # | Change | Driver | Impact |
|---|--------|--------|--------|
| D1 | Unify content types and taxonomies on one record engine; taxonomy becomes a built-in record kind with self-hierarchy | F1 | `02-content-model.md`, storage |
| D2 | Add **singletons** as a third record kind | F5 | grammar, API (single-object endpoints) |
| D3 | Add **localisation**: `localized: true` per field, `locales` config, **fallback chains**, translations stored outside the main document | F2 | grammar, storage, API (`locale`, fallback params) |
| D4 | Add **versioning**: revisions as JSON snapshots, drafts as unpublished revisions, live pointer, `max_revisions` retention, `published_at`-style scheduling | F3 | storage, API (`?draft=true`), admin |
| D5 | Add `default_status` per content type | Bolt | grammar (trivial) |
| D6 | Keep reject-on-delete for relations (dangling references in Bolt and Drupal are the default and a defect source) | F6 | storage (already specified) |
| D7 | Note **polymorphic relations** and **locale aliases** as future extensions, not grammar now | Payload | roadmap only |

Explicitly rejected after review: presentational field types (Payload's
`row`/`tabs`/`ui`, Grav's form-blueprints), per-record localisation,
named parallel versions, page tree with routing, config-in-host-language,
hooks/plugin system.

## 3. Consequences for the architecture

- The **record engine** is one concept with three kinds: `collection`,
  `singleton`, `taxonomy`. All share: fields, revisions, localisation,
  relations. This replaces the separate `content_types`/`taxonomies`
  implementations with bundles of one engine — Drupal's core insight, minus
  its config-entity machinery.
- **Storage**: record table (id, type, status, timestamps, JSON document) +
  translations table (record id, locale, field path, value) + revisions
  table (record id, JSON snapshot, created_at, author) + relation join
  table. Uniform across SQLite/PostgreSQL/MySQL; JSON operators only where
  the capability matrix allows.
- **API**: `locale` + `fallback` params, `draft=true`, singleton endpoints
  (`/api/v1/{type}` without id), revision endpoints.

## 4. Decisions to take (proposed ADRs)

- **0007 — unified record engine with three kinds** (D1, D2). Includes the
  naming question: keep `content_types`/`taxonomies` in YAML as syntactic
  sugar over the engine, or expose `collections`/`singletons`/`taxonomies`
  directly.
- **0008 — localisation model** (D3): per-field, translation table, fallback
  chains; which field types are localisable (scalars and structural, not
  relations?).
- **0009 — versioning model** (D4, D5): snapshot revisions, drafts, live
  pointer, retention, scheduled publishing.

Each ADR should state what was rejected (per-record localisation; named
versions; EAV) with pointers to this file.
