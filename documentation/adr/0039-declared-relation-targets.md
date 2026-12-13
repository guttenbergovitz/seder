# ADR 0039: Declared relation targets

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

[ADR 0007](0007-unified-record-engine.md) shares relations across the three
record kinds. A relation stores stable record IDs and names one target
type. The editor needs human-readable targets, and a misspelt target type
should fail configuration validation before it can affect writes.

## Options considered

### Resolve types at startup and suggest records in the editor

- Benefits: configuration errors surface with field paths. Editors can
  locate records by their labels while storage keeps stable IDs.
- Costs: the editor needs a bounded record query for each displayed target.

### Leave target discovery to write-time validation

- Benefits: no editor query is needed.
- Costs: editors supply IDs from outside the form. Unknown types fail
  only after a value is submitted.

## Decision

Validate every relation's `to` against the loaded registry. Collections,
singletons and taxonomies are valid targets, including the source type itself.
Continue checking record existence and type at write time.

Use the authenticated record query to suggest up to 100 current records per
target type for single-reference inputs. Prefer the record's non-blank
`title`, then `name`, then its ID for the label. The editor can enter an ID
directly, including for a record beyond the suggestion page. The field stores
the chosen ID.

## Consequences

- The same schema rule applies within sets, collection entries and block
  variants. Existing configurations with an undeclared target must declare
  or correct it before startup.
- The suggestion list can include drafts because it is available through the
  authenticated editor. Public reads follow the existing publication rules.
- Ordered multi-reference editing and deletion and inverse-reference rules
  are separate parts of the relations work.
