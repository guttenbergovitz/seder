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
| `integer` | `min: integer?`, `max: integer?`, `default: integer?` | JSON signed 64-bit integer and configured bounds. |
| `boolean` | `default: boolean?` | JSON boolean. |
| `set` | `fields: map<string, field>` | JSON object; rejects unknown nested keys and validates nested fields. |
| `relation` | `to: string`, `multiple: boolean?` | A string ID, or an array of string IDs when `multiple` is true. GraphQL create/update also checks that referenced records exist and match `to`. |

Absent and `null` values pass for optional fields. Defaults are deserialised
but are not applied by the validator. The field kinds shown in the product
mandate, such as slug, rich text, image, date and decimal, are not currently
supported.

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
