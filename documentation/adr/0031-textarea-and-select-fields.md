# ADR 0031: Textarea and select fields

- **Status:** Accepted
- **Date:** 2026-12-12

## Context

The field system currently provides single-line text but no multiline editor,
and it cannot constrain a value to a declared set of choices. Bolt 5 includes
textarea and select fields as common editorial controls. Seder should provide
these behaviours through its typed registry without copying Bolt's full YAML
contract.

## Options considered

### Keep using `text` and validate choices in application code

- Benefits: avoids adding field variants.
- Costs and risks: field-specific validation and editor controls would drift
  outside the registry contract.

### Add typed `textarea` and `select` variants

- Benefits: the registry drives validation, defaults, admin forms and API
  writes consistently.
- Costs and risks: each new variant adds exhaustive handling across the Rust
  workspace.

## Decision

Add `textarea` as a string field with `required`, optional `max_length` and
optional string `default`. Length is measured in Unicode scalar values. The
editor renders a multiline control.

Add `select` as a string-valued field with an ordered `options` map from stored
value to editor label, plus optional `required` and `default`. At least one
option is required, option values cannot be empty, and a default must match a
declared stored value. The editor displays labels and writes option values.

The field names and configuration are Seder's own. They are inspired by
Bolt's editorial behaviour and are not intended to parse Bolt configuration
unchanged.

## Consequences

- GraphQL and admin writes share option membership and length validation.
- Ordered option declarations produce predictable editor ordering.
- Defaults are applied by the shared application service.
- Existing field definitions and persisted record shapes are unchanged.
- HTML sanitisation and rich-text rendering remain separate decisions.
