# Findings: Payload

Scope: Payload 3.x (TypeScript, Next.js), verified against
`custody/payload/packages/payload/src`. The closest living analogue to our
design: code-defined schema, headless-first, derived REST + GraphQL.

## Content model

- **Collections** (record types) and **globals** (single-record types) —
  the same distinction as Directus's collections/singletons, and the second
  independent confirmation that singletons belong in our grammar.
- Config is TypeScript code, not YAML. Everything — storage, REST, GraphQL,
  admin, TypeScript types — derives from it. Proof at scale that single
  source of truth derivation works.

## Fields

Field type union (`src/fields/config/types.ts:1798-1816`):

`array` (our repeater), `blocks`, `checkbox`, `code`, `collapsible`, `date`,
`email`, `group` (our set), `join`, `json`, `number`, `point`, `radio`,
`relationship`, `richText`, `row`, `select`, `slug`, `tabs`, `text`,
`textarea`, `ui`, `upload`.

Notes:

- A block definition has a `slug`. A stored `blocks` entry carries it in
  `blockType`. [Blocks field](https://payloadcms.com/docs/fields/blocks)
- `collapsible`, `row`, `ui` and unnamed tabs organise the admin without
  storing an object of their own. A named tab nests data under its name.
  Seder keeps form organisation separate from field types. [Fields
  overview](https://payloadcms.com/docs/fields/overview)
- `relationship` supports polymorphic targets (multiple collections) and
  `join` exposes the reverse side of a relation — both worth noting for our
  relation field's future.
- `point` (geo) exists; we skip it initially.

## Localisation

- Per-field: `localized: true` on a field config.
- Config-level `localization.locales` and **`fallbackLocale`, including
  fallback chains** (locale → locale list) (`src/config/types.ts:579-641`).
  Fallback chains are a refinement beyond Drupal/Bolt and solve the
  regional-variant problem (`pt-BR` → `pt` → `en`).
- Request-level override of fallback behaviour.

## Versioning and drafts

- First-class, per collection: `versions` with `drafts`, `autosave`
  (with interval) and **`maxPerDoc` retention**
  (`src/versions/types.ts:37-103`).
- Versions are stored in a parallel `_<collection>_versions` store as full
  document snapshots; drafts are unpublished versions — the Wagtail model
  plus autosave and bounded retention.
- `locked-documents` and `queues` exist at the top level of `src/`
  (edit locking, background jobs) — out of our current scope, noted for the
  roadmap.

## API

- REST and GraphQL generated from config; `depth` parameter controls
  relational expansion; `draft=true` selects draft versions. Our planned
  semantics match — validated by an implementation with real adoption.

## Worth taking

- **Globals/singletons** (now three sources: Payload, Directus, and absence
  in Bolt felt as a gap).
- **Locale fallback chains.**
- **`maxPerDoc`-style version retention** — unbounded revision history is a
  storage leak; make retention a config concern from the start.
- Autosave as an explicit versions feature, not a hack.
- Polymorphic relationships as a known future extension.

## Deliberately not taking

- Presentational field types in the data grammar.
- Config in the host language (TypeScript) — our YAML stays runtime-parsed;
  Payload's approach requires its whole codegen/typegen machinery.
- The hooks system (beforeChange, afterRead, …) — powerful, but it is a
  plugin system in waiting, which we excluded deliberately.
