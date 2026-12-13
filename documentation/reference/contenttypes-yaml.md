# `contenttypes.yaml` current grammar

**Status:** This documents the grammar currently deserialised by `crates/schema`.
It is a prototype contract, not the full target grammar in the product charter.
The root [example file](../../contenttypes.yaml) uses this grammar.

## Loading and registry

The file is parsed with Serde YAML into `schema::Registry`. Unknown fields are
rejected by `deny_unknown_fields` on registry, record type and field enums.
Top-level `collections`, `singletons` and `taxonomies` maps default to empty.
Their keys and field order are retained in `IndexMap` values.

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
        max_length: 180
        default: Untitled
      views:
        type: integer
        min: 0
        max: 1000000
        default: 0
      featured:
        type: boolean
        default: false
      author:
        type: relation
        to: authors
        multiple: false
      metadata:
        type: set
        fields:
          source:
            type: text
      sections:
        type: collection
        limit: 12
        fields:
          heading:
            type: text
            required: true
          featured:
            type: boolean
    taxonomies: []
    versioning: false
```

`name`, `singular_name` and `fields` are required for each record type.
`taxonomies` defaults to an empty list and `versioning` to `false`.
Collection, singleton and taxonomy entries currently use the same
`RecordType`; the registry does not enforce category-specific configuration
rules.

## Supported field variants

All field variants accept `required`, defaulting to `false`.

| `type` | Additional keys | Value validation |
| --- | --- | --- |
| `text` | `max_length: integer?`, `default: string?` | JSON string; checks `max_length` when present. |
| `textarea` | `max_length: integer?`, `default: string?` | JSON string; checks `max_length` by Unicode scalar value count and renders a multiline editor. |
| `select` | `options: map<string, string>`, `default: string?` | JSON string matching a declared option key; the map value is the editor label. Empty option maps, empty keys and unknown defaults are rejected. |
| `slug` | `max_length: integer?`, `default: string?`, `uses: string?` | JSON string of lowercase ASCII letters and digits separated by single hyphens. The length limit applies after normalisation. |
| `date` | `default: string?` | JSON string containing a calendar date in strict `YYYY-MM-DD` form. |
| `datetime` | `default: string?` | RFC 3339 JSON string with an explicit offset. Writes and defaults are stored in UTC with a `Z` suffix. The admin edits datetimes in UTC. |
| `number` | `min: number?`, `max: number?`, `default: number?` | Finite JSON number, including integers and fractions. Bounds are inclusive and use binary floating-point comparisons. |
| `integer` | `min: integer?`, `max: integer?`, `default: integer?` | JSON signed 64-bit integer and configured bounds. |
| `boolean` | `default: boolean?` | JSON boolean. |
| `set` | `fields: map<string, field>` | JSON object; rejects unknown nested keys and validates nested fields. |
| `collection` | `fields: map<string, field>`, `limit: integer?` | Ordered array of JSON objects; rejects unknown fields in each entry, validates nested values and enforces the configured limit. When omitted, the limit is 100. |
| `relation` | `to: string`, `multiple: boolean?` | A string ID, or an array of string IDs when `multiple` is true. GraphQL create/update also checks that referenced records exist and match `to`. |

Absent and `null` values pass for optional fields. The application service
applies defaults to missing publishing scalar values, including those in
existing set objects and collection entries, before validation. Scalar
defaults must conform to the declared format and limits. Number bounds and
defaults must be finite, and the minimum cannot exceed the maximum.
Collection `limit` must be between 1
and 100. Collection fields cannot contain another collection, and all
structured field nesting is limited to four levels. The field kinds shown in
the product mandate, such as rich text, image and exact decimal, remain on
the roadmap. The `text` and `textarea` `max_length`
constraints count Unicode scalar values.

On a write, a supplied slug is transliterated, lowercased and joined with
hyphens. For example, `Zażółć gęślą jaźń` becomes `zazolc-gesla-jazn`.
A top-level slug can declare `uses` in place of a default. The source must
name a top-level `text` or `textarea` field on the same record type. When a
slug with a source is omitted on creation or explicitly submitted as an
empty string, the service generates it from the current source value. An
update that omits an existing slug retains it even if the source changes.
The admin offers a live suggestion and clearing the input requests
regeneration with or without JavaScript. Uniqueness and slug-based routing
are outside this contract. See [ADR 0032](../adr/0032-publishing-scalar-fields.md).

The admin collection editor renders each entry's declared fields and provides
controls to add, remove and move entries. `set` remains one fixed object;
`collection` is the repeatable ordered structure. See [ADR
0030](../adr/0030-repeatable-collection-field.md) and the [Seder
glossary](../../GLOSSARY.md) for the terminology and design rationale.
Textarea and select decisions are recorded in [ADR
0031](../adr/0031-textarea-and-select-fields.md).

## Validation boundaries

`schema::validate::validate` checks that the selected type exists, the record
value is an object, unknown fields are rejected, and present field values
match the supported scalar or nested shapes. It returns field paths and
messages.

This is not yet a full schema registry validation pass. It does not resolve
all relation targets at registry load, apply field defaults, report source
locations, compare registry semantics, or provide configuration reload
recovery. GraphQL create/update adds a storage lookup for relation IDs;
`validateDocument` only performs schema value validation.

See [the capability assessment](../product/assessment.md) for verified gaps
and the [product charter](../product/charter.md) for the target direction.
