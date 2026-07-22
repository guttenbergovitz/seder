# 4. Content types defined in YAML

- Status: accepted
- Date: 2026-07-22

## Context

Content types can be defined through a UI (Drupal), in code (Payload, Ash) or
in configuration files (Bolt, Statamic). UI-defined schemas resist version
control and code review. Code-defined types in Rust would require a recompile
per change and would conflict with the goal of a small, deployable binary.

## Decision

Content types, fields, relations and taxonomies are declared in
`contenttypes.yaml`, parsed at startup and validated before the system
accepts traffic. Repeater and Block are recursive field types within the same
grammar.

## Consequences

- The schema is diffable, reviewable and deployable with the application.
- The YAML grammar is a public contract and is specified in
  `reference/contenttypes-yaml.md`.
- Definitions deserialise into strongly typed Rust enums (serde, tagged by
  field type); invalid configuration fails fast at startup with precise
  errors.
- No UI for schema editing. This is a deliberate limitation, not a gap.
- Schema changes that alter stored data require an explicit migration path,
  to be specified in `architecture/03-storage.md`.
