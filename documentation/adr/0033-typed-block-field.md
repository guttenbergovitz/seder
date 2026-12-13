# ADR 0033: Typed block field

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

A page can contain a text section, a quotation and a call to action in an
order chosen by its editor. A Seder `set` holds one fixed object, and each
entry in a Seder `collection` uses the same field definitions. Bolt 5.2
supports mixed entries through its Collection editor, and Payload has a
dedicated Blocks field. See the [field comparison](../research/field-type-parity.md).

This decision specifies inline entries. The extension for sharing a component
such as a CTA across pages is described in [proposed ADR
0038](0038-reusable-content-components.md).

## Options considered

### Use a collection with optional fields for all variants

- Benefits: the existing schema, editor and persistence work as they are.
- Costs: the editor shows unrelated fields on each entry, and the schema
  cannot require fields or reject invalid combinations per variant.

### Add a distinct block field with named variants

- Benefits: each entry declares its variant and has its own field
  definitions, validation and editor controls. Entries remain in one order.
- Costs: schema loading, write preparation, validation and form rendering
  need to select the appropriate definition for each entry.

## Decision

Add a record-level `block` field with a non-empty `blocks` map. Each key
identifies a variant with its own `fields` map. The declaration order sets
the order of options in the admin. Variant keys must be non-empty and
remain stable after records use them.

```yaml
body:
  type: block
  limit: 20
  blocks:
    text:
      fields:
        content:
          type: textarea
          required: true
    quote:
      fields:
        content:
          type: textarea
          required: true
        attribution:
          type: text
```

Store the field as a JSON array with a `type` and a `data` object per entry.
Keeping the variant key outside the payload lets authors use `type` as a
normal field name inside any variant.

```json
[
  {"type": "text", "data": {"content": "The story begins here."}},
  {"type": "quote", "data": {"content": "Keep going.", "attribution": "Ada"}}
]
```

Follow the [collection field limits](0030-repeatable-collection-field.md):
`limit` defaults to 100 and accepts 1 through 100. Apply the existing
structured depth limit. The initial scope supports the existing scalar,
relation and `set` fields in payloads, with no `block` or `collection`
descendants. The registry rejects unsupported nesting at startup. The
existing `required` option requires a non-null array. An empty array is valid.

Admin and GraphQL writes share preparation, validation and relation checks.
Reject missing or unknown variant keys, malformed payloads and undeclared
fields. Report errors with indexed paths such as `body[1].data.content`.
The editor chooses a variant on insertion, renders its fields, and reuses
the collection controls for removing and moving entries. Retain the selected
variants, submitted values and order when a form fails validation.

## Consequences

- Existing JSON document storage and the GraphQL document boundary carry the
  block array as-is. Templates can read the stored variant and payload.
- Variant keys become part of a content type's data contract. Renaming or
  removing a variant from a populated field may require a schema migration.
- Rich text and media can become payload fields after their own contracts
  are implemented.
