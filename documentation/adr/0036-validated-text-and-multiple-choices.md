# ADR 0036: Validated text and multiple choices

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

The [field comparison](../research/field-type-parity.md) identifies two
editorial needs within the current document model: contact and web addresses
with shared validation, and multiple selections from a fixed option set.
Existing `select` fields store one string key.

## Options considered

### Extend the existing text and selection contracts

- Benefits: email and web addresses remain strings in JSON, and a
  multi-valued select can reuse the existing option declarations.
- Costs: the registry must validate the default against the selected
  cardinality. A cardinality change affects the stored value shape.

### Add generic lists and editor-defined validators first

- Benefits: one general mechanism could express more input and list shapes.
- Costs: it would require choosing a validation extension interface and a
  generic list editor before these specific contracts can be delivered.

## Decision

Add dedicated `email` and `url` field declarations with string values.
Validate an email as one address without a display name or list syntax.
Preserve the address spelling and document the supported international
address forms before implementation. Accept absolute HTTP and HTTPS URLs for
the initial `url` field. URL validation checks syntax and scheme without
retrieving the destination. Apply the same rules to defaults and to values
submitted through the admin and GraphQL.

Use an opt-in `multiple: true` option on `select` for an ordered JSON array
of declared option keys. The default is an array when `multiple` is true
and a string for an existing single select. Reject duplicate keys, unknown
keys and arrays over the configured `limit`. Default the limit to 100 and
accept limits from 1 through 100. A required multiple select must contain
at least one choice. An optional multiple select may hold an empty array.

```yaml
topics:
  type: select
  multiple: true
  limit: 3
  options:
    news: News
    guide: Guide
  default: [news]
```

The option keys are stable identifiers. They retain their meaning when
labels change and can be shared across editorial languages. Choices backed
by records use the separate relationship contract.

## Consequences

- Existing single selects keep their YAML and JSON contracts.
- Changing select cardinality is a schema change requiring an explicit
  migration or a compatibility check before it is applied to stored data.
- Admin controls guide input. Shared server validation enforces the value
  contract and reports paths to invalid values.
- A declared localised field can use the same value shape in the default
  document and in a locale overlay. A multi-selection is an entire field
  value for fallback purposes. See [ADR 0008](0008-localisation.md) and
  [ADR 0013](0013-localisation-storage.md).
