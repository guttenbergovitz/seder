# contenttypes.yaml — specification

Status: normative. This document defines the contract between configuration
and the system. The schema registry must reject any file that violates it.

Implements: ADR 0004 (YAML-defined types), ADR 0007 (unified record engine),
ADR 0008 (localisation), ADR 0009 (versioning).

## 1. File and loading

- Location: `contenttypes.yaml` at the project root, path overridable via
  configuration.
- Parsed once at startup. Any error — syntax, unknown type, broken
  reference — aborts startup with a precise diagnostic (file, key, reason).
  The system never serves traffic with a partially valid schema.
- Definitions deserialise into typed structures. Unknown keys are errors, not
  silently ignored.

## 2. Top-level structure

```yaml
locales: <Locales>          # optional, see §9

collections:
  <type_key>: <RecordType>

singletons:
  <type_key>: <RecordType>

taxonomies:
  <type_key>: <RecordType>
```

- `type_key`: lowercase, snake_case, plural for collections and taxonomies
  (`articles`, `tags`), singular for singletons (`site_settings`). Unique
  across all three sections.
- One record engine serves all three kinds (ADR 0007). A `RecordType` is
  defined identically in every section; the section determines behaviour:

| Kind        | Records           | API shape                          | Extras                    |
|-------------|-------------------|------------------------------------|---------------------------|
| collection  | many              | list + detail endpoints            | —                         |
| singleton   | exactly one       | single-object endpoint, no id      | created on first write    |
| taxonomy    | many (terms)      | list + detail endpoints            | built-in `name`, `slug`; `hierarchical` flag |

## 3. Record type definition

```yaml
articles:
  name: Articles              # required, plural display name
  singular_name: Article      # required
  description: News and blog posts   # optional
  schema_org: Article         # optional, see reference/schema-org.md
  fields: { ... }             # required, at least one field
  taxonomies: [tags]          # optional, collections only; references taxonomy keys
  default_status: draft       # optional, default draft; draft | published
  versioning:                 # optional
    max_revisions: 100        # optional, default unbounded
```

Notes:

- `taxonomies` attaches a taxonomy to a collection. Assignments are stored
  relationally, not inside the JSON document.
- Taxonomy types may omit `fields`; they then carry only the built-in
  `name` and `slug`. They may also declare additional fields (term
  descriptions, images), like any record type. `hierarchical: true` adds a
  self-referencing `parent`.
- Singletons accept neither `taxonomies` nor `hierarchical`.

Every record carries system fields, managed by the system and never declared
in `fields`:

| Field          | Type      | Notes                                    |
|----------------|-----------|------------------------------------------|
| `id`           | UUID v7   | assigned at creation                     |
| `status`       | enum      | `draft` \| `published`                   |
| `created_at`   | RFC 3339  |                                          |
| `updated_at`   | RFC 3339  |                                          |
| `published_at` | RFC 3339  | null until first publication             |
| `publish_at`   | RFC 3339  | optional scheduled publication (ADR 0009)|

These names are reserved. Declaring a field with one of them is an error.

## 4. Field definition — common keys

```yaml
title:
  type: text          # required, see §5
  label: Title        # optional, defaults to humanised field name
  required: true      # optional, default false
  default: ""         # optional, must validate against the field type
  localized: true     # optional, default false; see §9
  help: Shown in listings.   # optional, admin hint
```

Field names: lowercase, snake_case, unique within their containing structure
(record type, set, repeater, block definition).

## 5. Field types

Scalar types and their stored JSON representation:

| Type       | JSON value | Options                                             |
|------------|-----------|------------------------------------------------------|
| `text`     | string    | `max_length`                                         |
| `slug`     | string    | `from: <field>` auto-generates; unique per type      |
| `textarea` | string    | `max_length`                                         |
| `markdown` | string    | —                                                    |
| `html`     | string    | sanitised on write                                   |
| `integer`  | number    | `min`, `max`                                         |
| `float`    | number    | `min`, `max`                                         |
| `boolean`  | boolean   | —                                                    |
| `date`     | string    | ISO 8601 date                                        |
| `datetime` | string    | RFC 3339                                             |
| `email`    | string    | format-validated                                     |
| `url`      | string    | format-validated                                     |
| `select`   | string    | `options: [..]` required; value must be in options   |
| `image`    | object    | media reference: `{id, alt}`                         |
| `file`     | object    | media reference: `{id}`                              |
| `relation` | UUID or array of UUIDs | `target: <type_key>` required; `multiple: bool` |

Structural types:

### 5.1 `set` — a fixed group of fields

```yaml
seo:
  type: set
  fields:
    meta_title: { type: text, max_length: 70 }
    meta_description: { type: textarea, max_length: 160 }
```

Stored as a single object. Not repeatable. Sets may nest sets but not
repeaters or blocks.

### 5.2 `repeater` — an ordered list of one field group

```yaml
links:
  type: repeater
  min_items: 0          # optional
  max_items: 10         # optional
  fields:
    label: { type: text, required: true }
    href:  { type: url, required: true }
```

Stored as an array of objects. Repeaters may nest sets and relations but not
repeaters or blocks. One level of nesting keeps validation, storage and the
API predictable; this is a deliberate constraint.

### 5.3 `block` — an ordered list of typed blocks

```yaml
body:
  type: block
  min_items: 1
  blocks:
    text:
      fields:
        content: { type: markdown, required: true }
    quote:
      fields:
        content: { type: textarea, required: true }
        cite:    { type: text }
    figure:
      fields:
        image:   { type: image, required: true }
        caption: { type: text }
```

Stored as an array of objects, each carrying a `type` discriminator equal to
its block name:

```json
[
  {"type": "text", "content": "..."},
  {"type": "figure", "image": {"id": "...", "alt": "..."}, "caption": "..."}
]
```

Block definitions accept the same field types as record types, except
`block` itself. Repeaters inside blocks are permitted; blocks inside blocks
are not.

## 6. Relations

```yaml
author:
  type: relation
  target: team_members
  multiple: false       # default false
```

- `target` may name a collection or a taxonomy.
- Stored as the target record's UUID, or an array of UUIDs when
  `multiple: true`.
- Relations are resolved at read time via the `depth` API parameter
  (`architecture/04-api.md`); they are never denormalised into the stored
  document.
- Deleting a target record referenced elsewhere is rejected while references
  exist. Cascade rules are out of scope for the initial grammar.
- Relation fields are not localisable (ADR 0008); the same targets apply to
  every locale.

## 7. Taxonomies as record types

```yaml
taxonomies:
  sections:
    name: Sections
    singular_name: Section
    hierarchical: true
    fields:
      description: { type: textarea }
```

- Terms are full records: they validate, revise and localise like any other.
- `hierarchical: true` adds `parent`, a self-relation with cycle detection.
- Attaching a taxonomy to a collection (`taxonomies: [sections]`) creates a
  relational assignment usable for filtering on every storage engine.

## 8. Versioning

- Every save of any record creates a snapshot revision; a pointer marks the
  published revision (ADR 0009).
- `versioning.max_revisions` bounds retained revisions per record type;
  autosave revisions are pruned first.
- `default_status` sets the status of newly created records.
- `publish_at` schedules publication; a background job moves the published
  pointer when due.

## 9. Localisation

```yaml
locales:
  default: en
  available: [en, pl, pt-BR, pt]
  fallbacks:
    pt-BR: [pt, en]
    pt: [en]
```

- Fields declare `localized: true`. All other values are shared across
  locales (ADR 0008).
- The main JSON document holds the default-locale value. Translated values
  live in **overlay documents** — one JSON document per `(record, locale)`
  containing only the localised fields, deep-merged onto the main document
  at read time (ADR 0013).
- Read resolution: requested locale → its fallback chain → default locale.
- Editing resolution mirrors read resolution: when editing a non-default
  locale, an untranslated field presents its resolved fallback value as the
  baseline. The field becomes a translation only on explicit modification
  and save in that locale; inherited fields track fallback changes until
  then.
- Structural fields (set, repeater, block) are localisable as a whole: a
  localised block field has per-locale block lists, not per-locale
  sub-fields.
- `relation`, `image`, `file` and system fields are never localised.
- Unknown locales in `available`/`fallbacks`, fallback chains missing the
  default locale, and cycles in chains are startup errors.

## 10. schema.org mapping

`schema_org` on a record type declares the schema.org type for published
records. Field-level mappings live under a `map` key:

```yaml
articles:
  schema_org: Article
  fields:
    title:
      type: text
      map: headline
```

Mapped records are exposed as JSON-LD (see `reference/schema-org.md`).
Unknown schema.org types or properties are startup errors.

## 11. Startup validation rules

The registry rejects the file when any of the following holds:

1. Unknown field type, unknown top-level key, unknown option key.
2. Duplicate `type_key` across sections, or a field name colliding with a
   reserved system field.
3. `relation.target` naming a non-existent collection or taxonomy.
4. `taxonomies` entry naming a non-existent taxonomy, or declared on a
   singleton or taxonomy.
5. `select` without `options`, or with a `default` outside `options`.
6. `default` failing the field's own validation.
7. Nesting violations: set containing repeater/block, repeater in repeater,
   block in block.
8. `localized: true` on a non-localisable field type (§9).
9. Locale configuration errors (§9).
10. `schema_org` type or `map` property not present in the bundled
    schema.org vocabulary.

## 12. Complete example

```yaml
locales:
  default: en
  available: [en, pl]
  fallbacks:
    pl: [en]

collections:
  team_members:
    name: Team members
    singular_name: Team member
    schema_org: Person
    fields:
      name: { type: text, required: true, localized: true, map: name }
      role: { type: text, localized: true, map: jobTitle }
      photo: { type: image, map: image }

  articles:
    name: Articles
    singular_name: Article
    description: News and blog posts
    schema_org: Article
    taxonomies: [tags, sections]
    default_status: draft
    versioning: { max_revisions: 100 }
    fields:
      title: { type: text, required: true, localized: true, max_length: 120, map: headline }
      slug: { type: slug, from: title, localized: true }
      summary: { type: textarea, localized: true, max_length: 300, map: description }
      author: { type: relation, target: team_members }
      published_on: { type: date, map: datePublished }
      body:
        type: block
        localized: true
        min_items: 1
        blocks:
          text:
            fields:
              content: { type: markdown, required: true }
          quote:
            fields:
              content: { type: textarea, required: true }
              cite: { type: text }
          figure:
            fields:
              image: { type: image, required: true }
              caption: { type: text }

singletons:
  site_settings:
    name: Site settings
    singular_name: Site settings
    fields:
      site_name: { type: text, required: true, localized: true }
      tagline: { type: text, localized: true }
      social:
        type: repeater
        max_items: 8
        fields:
          label: { type: text, required: true }
          href: { type: url, required: true }

taxonomies:
  tags:
    name: Tags
    singular_name: Tag
  sections:
    name: Sections
    singular_name: Section
    hierarchical: true
    fields:
      description: { type: textarea, localized: true }
```
