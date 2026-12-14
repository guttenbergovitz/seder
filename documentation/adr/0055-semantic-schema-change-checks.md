# ADR 0055: Semantic schema change checks

- **Status:** Accepted
- **Date:** 2026-12-14
- **Supersedes in part:** [ADR 0016](0016-schema-evolution.md) (the startup
  gate; migrations remain as decided there)

## Context

[ADR 0016](0016-schema-evolution.md) planned a hash over the normalised
schema, a maintenance mode on mismatch and explicit migration files. The
implementation hashed the raw text of `contenttypes.yaml`, so a comment or
reindented line stopped the server, and `ACCEPT_SCHEMA_CHANGE=1` accepted any
change after checking only select value shapes. Operators could not see
what a change would do before restarting, and an acknowledged change could
leave stored content that no longer validates.

## Options considered

### Keep the raw hash and acknowledgement

- Benefits: no work.
- Costs and risks: formatting edits block starts; acknowledgement is blind.

### Compare normalised registries and validate stored content

- Benefits: only real changes are reported; the decision follows what
  happens to stored records rather than a list of allowed edits.
- Costs and risks: a start after a change reads every record once.

### Migration files for every change

- Benefits: every change is explicit and repeatable.
- Costs and risks: adding an optional field would need a file; renames and
  conversions are still needed, but not for every change.

## Decision

The stored schema is the registry serialised as JSON after parsing, so
comments, formatting and key order within a definition do not matter.
The database keeps its SHA-256 hash and the JSON itself. A stored hash of
the raw YAML from earlier versions that still matches the file is replaced
without a check.

When the hash differs, Seder compares the stored and new registries by
record type and field and classifies each difference:

- **safe**: an added type or optional field, or an `admin` change;
- **checked**: a changed field or type definition, or an added required
  field without a default or fallback;
- **removed**: a removed field or record type.

It then validates every current document and published snapshot against
the new registry:

- If every value fits, the change is recorded and the report printed;
  no acknowledgement is needed.
- If the only problems are values of removed fields or records of removed
  types, start needs `ACCEPT_SCHEMA_CHANGE=1`. Those values stay in
  storage; they are no longer editable, an editor save drops removed
  fields, and API writes that include them are rejected.
- Any other invalid value refuses the start, with or without
  acknowledgement. The schema or the content must change first.

`api schema-plan` (`task schema:plan`) prints the same report and outcome
without writing; its exit code is 0 when a start would proceed, 2 when it
needs acknowledgement and 1 when it would be refused.

Startup still refuses to run instead of serving `503` in a maintenance
mode. Migration files for renames, conversions and `localized` toggles
remain planned under ADR 0016.

## Consequences

- Formatting edits and compatible changes no longer need `task dev:force`.
- A change never leaves invalid content behind silently.
- Without a stored definition (an upgrade with a changed file) only
  stored content can be checked; the report says so.
- The check reads every record once per changed start; large sites will
  need a streaming or background scan.
- Field renames appear as a removal and an addition until migrations exist.
