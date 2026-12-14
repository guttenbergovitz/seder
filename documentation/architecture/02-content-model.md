# Content model

**Status:** Target design, not a description of the current `schema` crate.
The current registry and supported fields are documented in
[the current YAML grammar](../reference/contenttypes-yaml.md). See the
[capability assessment](../product/assessment.md) before relying on planned
fields, localisation or lifecycle behaviour below.

How `contenttypes.yaml` maps to Rust types in the `schema` crate.
Implements ADR 0004, 0007, 0008/0013, 0016. The crate has no I/O: it parses
definitions, validates values, splits and merges localisation overlays, and
normalises and compares registries for schema change checks (ADR 0055).

## Definition types

Definitions deserialise with serde, `deny_unknown_fields` everywhere
(unknown keys are startup errors per the grammar).

```rust
struct Registry {
    locales: Option<Locales>,
    types: IndexMap<TypeKey, RecordType>,   // all three sections, one map
}

enum Kind { Collection, Singleton, Taxonomy }

struct RecordType {
    kind: Kind,
    name: String,
    singular_name: String,
    schema_org: Option<SchemaOrgType>,
    fields: Vec<Field>,                   // insertion order = admin order
    taxonomies: Vec<TypeKey>,             // collections only
    hierarchical: bool,                   // taxonomies only
    default_status: Status,
    versioning: VersioningOpts,
}

#[serde(tag = "type", rename_all = "snake_case")]
enum Field {
    Text(ScalarOpts),
    Slug { from: Option<String>, common: Common },
    // … one variant per grammar type …
    Relation { target: TypeKey, multiple: bool, common: Common },
    Set { fields: Vec<Field>, common: Common },
    Collection { fields: Vec<Field>, limit: Option<usize>, common: Common },
    Block { blocks: IndexMap<BlockKey, Vec<Field>>, min_items: usize, common: Common },
}

struct Common { label: Option<String>, required: bool, default: Option<Value>,
                localized: bool, map: Option<String>, help: Option<String> }
```

The tagged enum is where Rust pays off (ADR 0001): every validator,
serializer and admin renderer matches exhaustively; adding a field type
forces compiler-checked updates everywhere.

The current implementation supports `set` as one fixed object and
`collection` as an ordered array of entries. Collection entries reuse the
declared field types, are limited to 100 by default, and cannot contain another
collection. See the [current YAML grammar](../reference/contenttypes-yaml.md)
and [ADR 0030](../adr/0030-repeatable-collection-field.md) for the implemented
contract. It also supports `text`, `textarea`, `select`, `integer`, `boolean`,
`relation`, `slug`, `date`, `datetime`, `number`, `email` and `url`. Their current definitions
are in the YAML reference, with publishing scalar decisions recorded in [ADR
0032](../adr/0032-publishing-scalar-fields.md) and address validation in
[ADR 0036](../adr/0036-validated-text-and-multiple-choices.md).
Select fields store a stable string key or, with `multiple: true`, an
ordered array of unique keys. The same representation applies to defaults
and to nested fields.

A record-level `block` field holds an ordered sequence of variants. Each
entry carries a stable `type` key and a `data` object with that variant's
declared fields. Block payloads support scalar values, sets and relations.
The array is one field value for future localisation overlays. See
[ADR 0033](../adr/0033-typed-block-field.md).

Reusable component types store independently published records in the same
engine. A reference variant in a host block list stores an ID and resolves
one component separately. The host owns the position and the component
owns its content. See [ADR 0038](../adr/0038-reusable-content-components.md).

Relations store stable record IDs. The registry resolves `to` across the
three record kinds and the service verifies existence and type on writes.
See [ADR 0039](../adr/0039-declared-relation-targets.md).
Deletion is blocked when a declared relation still points from another
record's current document or published snapshot. See
[ADR 0040](../adr/0040-restrict-deletion-of-referenced-records.md).

## Field paths

A field path addresses a value inside a document: `title`, `seo.meta_title`,
`body`, `links`. Paths exist at **field granularity only** — overlay merges
(ADR 0013) replace whole localised fields, including whole block lists;
paths never index into arrays. Error reporting uses the same paths, with
array indices for diagnostics (`body[2].content`), but those never cross
into storage addressing.

## Validation walk

`validate(&Field, &Value, &mut Errors)` walks a `serde_json::Value` against
its definition:

- scalar checks per variant (length, range, format, options membership),
- `required` on null/missing,
- structural recursion for set/repeater/block, honouring the nesting
  constraints (§5 of the grammar — enforced by the enum's shape where
  possible, by a startup check where not),
- block items must carry a `type` discriminator naming a declared block,
- relation values must be UUIDs; existence checks are storage's job, not
  this crate's.

Errors collect with paths; nothing short-circuits — one round returns all
violations, which the API maps to RFC 9457 per-field errors.

## Localisation split and merge (ADR 0013)

- **Write**: `split(&RecordType, document) -> (main, overlays)` moves values
  of `localized` fields out of the document into per-locale overlay
  documents. The main document keeps default-locale values.
- **Read**: `merge(&RecordType, main, overlay, chain) -> document` resolves
  requested locale → fallback chain → default, reporting per-field
  translated/inherited status for the admin.
- Both are pure functions over JSON — trivially testable, no database.

## Coercion (ADR 0016)

A whitelist of safe widenings (`integer` → `float`/`text`,
`text` → `textarea`, missing optional fields) applied during validation of
stored documents. Anything outside the whitelist fails loudly and requires
a migration.

## Schema hash (ADR 0016)

`hash(&Registry) -> [u8; 32]`: canonical serialisation of the registry
(sorted keys, normalised defaults), hashed. Stored in `meta`; drift puts
the system in maintenance mode.

## GraphQL mapping note

The same enums drive schema derivation (ADR 0005): object types per record
type, a union per `block` field (`type` discriminator maps to
`__typename`), input types for writes. One walk of `Field` produces all
three — REST shapes, GraphQL types and OpenAPI schemas.

## Testing strategy

The crate is pure: property tests over generated definitions and documents
(proptest), golden tests for the grammar examples in
`reference/contenttypes-yaml.md` §12 — the spec example is a test fixture.
