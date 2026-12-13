# ADR 0030: Repeatable collection field

- **Status:** Accepted
- **Date:** 2026-12-12

## Context

The current registry supports a `set` field, which stores one object with a
fixed set of sub-fields. Editors need to compose page sections and other
repeatable structured content without creating a separate record type for
every entry. Bolt 5's Collection field demonstrates an established editorial
model for this need: entries contain declared fields and can be added and
ordered in the editor. See the [Bolt 5.2 Collection field
reference](https://docs.boltcms.io/5.2/fields/collection).

Seder must preserve the distinction between a top-level collection type and a
repeatable collection field. It also needs bounded nested structures and
validation shared by admin and GraphQL writes.

## Options considered

### Treat `set` as repeatable

- Benefits: fewer field variants.
- Costs and risks: changes the existing `set` value contract and makes a
  single fixed group ambiguous with a list of groups.

### Add a distinct `collection` field

- Benefits: preserves the existing `set` contract and gives the editor an
  explicit repeatable ordered value.
- Costs and risks: adds validation, editor controls and nested serialization
  behaviour to maintain.

## Decision

Add `type: collection` as a distinct field. Its value is a JSON array of
objects, with each object validated against the declared `fields`. Array order
is editorial order and is retained through GraphQL and persistence. The admin
editor provides controls to add, remove, and move entries.

The `limit` setting is optional. When omitted, at most 100 entries are
accepted; a configured limit must be from 1 through 100. Nested collection
fields are rejected. Structured field nesting has a maximum depth of four.
`set` remains a single object and is not converted or reinterpreted.

Collection entries reuse the supported Seder field types, including
relationships; relationship targets are checked through the application
service. This decision does not imply full Bolt syntax or source compatibility.

## Consequences

- Existing `set` records and configurations keep their meaning.
- Collection arrays are validated with indexed paths such as
  `sections[1].heading`.
- Configuration, validation and the editorial form must enforce the same
  item limit and nested-field rules.
- Collection fields are additive. They do not require a storage migration
  because records already persist JSON values.
- The first implementation reuses the supported built-in field set; richer
  fields can be added under their own complete contracts.
