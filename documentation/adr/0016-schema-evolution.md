# 16. Schema evolution and data migration

- Status: accepted
- Date: 2026-07-22

## Context

Records are JSON documents validated against `contenttypes.yaml`. Changing
the YAML — renaming a field, changing a type, toggling `localized` — leaves
stored documents incompatible with the schema. Startup validation (ADR
0004) checks the file, not the data. Without a strategy, a schema edit
silently corrupts reads.

## Decision

- The registry computes a **schema hash** over the normalised definition
  and stores it in the database.
- On startup, a hash mismatch puts the system in **maintenance mode**: API
  serves `503` with a problem detail naming the drifted types; the process
  does not silently serve against a stale schema.
- **Migrations are explicit files** under `migrations/`, ordered, recorded
  in a migrations table, executed by a `migrate` command (and
  automatically on deploy in AWS). A migration is a Rust module (or JSON
  transform) with access to records and overlays: rename fields, convert
  values, move data between main document and overlays.
- **Safe widenings coerce lazily**: `integer` → `float`/`text`,
  `text` → `textarea`, added optional fields — applied on read, persisted
  on next write, no migration file needed. The whitelist of lazy
  coercions lives in the `schema` crate.
- Everything else — renames, narrowing, structural changes, `localized`
  toggles — requires a migration file. The `migrate` command validates
  that after migration the hash matches, before leaving maintenance mode.

## Consequences

- Schema drift is loud, never silent.
- Localisation flag changes (ADR 0013) are migrations: enabling moves
  values from the main document to overlays; disabling merges them back.
- Backup-before-migrate is the operator's responsibility; documented in
  `guides/deployment-aws.md`.
