# ADR 0032: Publishing scalar fields

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

Seder's first editorial increments added structured content through `set` and
repeatable `collection`, followed by `textarea` and `select`. The resulting
field set is still narrow for ordinary blogs and content websites. Bolt 5
provides scalar publishing fields including slug, date and number in addition
to its structural fields. See the [Bolt research](../research/bolt.md).

Seder needs a broader authoring foundation before adding polymorphic blocks,
media or rich text. New field kinds must have complete and consistent contracts
across YAML parsing, registry validation, JSON writes, nested validation, admin
forms and the draft/publish lifecycle. Adding aliases for `text` would increase
the apparent type count without providing those behaviours.

## Options considered

### Add a large Bolt-compatible field batch

- Benefits: quickly covers more Bolt field names and configuration examples.
- Costs and risks: mixes simple scalar values with media, rendering and editor
  subsystems; encourages partial validation and inconsistent admin behaviour.

### Build the polymorphic `block` field next

- Benefits: enables varied landing-page sections and builds on collection
  ordering controls.
- Costs and risks: block entries would still reuse the current narrow scalar
  field set; the resulting page builder would lack useful publishing basics.

### Add a focused publishing scalar set

- Benefits: supports common blog and content-page records while keeping the
  increment bounded and testable across every interface.
- Costs and risks: requires strict temporal parsing and an additional, clearly
  justified date/time dependency; it does not immediately provide rich text,
  media or varied blocks.

## Decision

Add `slug`, `date`, `datetime` and `number` as distinct typed fields. Their
names and configuration are Seder's own; Bolt compatibility is not implied.

### Slug

A slug is stored as a JSON string containing lowercase ASCII letters, digits
and single hyphens. It starts and ends with a letter or digit. Content values,
including manual overrides, are transformed by a Unicode-aware slugify
operation rather than rejected merely because their original spelling contains
uppercase letters, whitespace or punctuation.

Slugify transliterates Unicode letters to ASCII, lowercases the result,
replaces runs of whitespace, punctuation and other separators with one hyphen,
and trims leading and trailing hyphens. Transliteration covers Latin characters
that simple Unicode decomposition does not handle, including `ł`, `ø` and `ß`.
For example, `Zażółć gęślą jaźń` becomes `zazolc-gesla-jazn`, `Déjà vu` becomes
`deja-vu`, and `foo_bar / 2026` becomes `foo-bar-2026`. A result with no
remaining letters or digits is invalid when a value is required.

The YAML field accepts `required`, optional `max_length`, optional string
`default`, and optional `uses` naming one top-level `text` or `textarea` source
field. `uses` and `default` are mutually exclusive. Registry validation checks
the source reference, validates a configured default and enforces `max_length`.
Generated and manually overridden values are limited by `max_length` after
slugify; an over-limit value produces a validation error.

When `uses` is configured, an absent or explicitly empty slug is generated
from the current source value during creation. An existing slug is retained
when the source changes. An editor can replace it with a manual value or clear
it to request regeneration. Generation occurs at the shared application
boundary so GraphQL and non-JavaScript admin writes behave consistently.

The admin offers a live generated suggestion while the slug control remains
untouched. Editing the slug switches it to manual mode; clearing it resumes
automatic mode. The browser suggestion is progressive enhancement and the
server remains authoritative.

Storage-backed uniqueness checks, automatic public routing and redirects are
excluded. A slug's syntax and generation contract do not claim that it is
unique or suitable as a permanent public route by itself.

### Date

A date is a JSON string in strict `YYYY-MM-DD` form and must denote a real
calendar date. The YAML field accepts `required` and an optional string
`default`; a default must be a valid date.

The admin uses `<input type="date">`. Date-only values have no timezone or
offset. Minimum and maximum dates are not part of this increment.

### Datetime

A datetime is a JSON string in RFC 3339 form with an explicit offset. GraphQL
writes may use `Z` or a numeric offset. The shared application boundary
normalises accepted values and defaults to canonical UTC with a `Z` suffix so
persisted values have a deterministic representation.

The admin uses `<input type="datetime-local" step="1">` and labels the value as
UTC. It displays stored values in UTC, accepts the browser's timezone-free
control value as UTC, and emits a complete UTC value on save. Invalid input is
reported and the submitted text is retained for correction.

The YAML field accepts `required` and an optional RFC 3339 string `default`.
Minimum and maximum datetimes, configured display timezones, locale-specific
formatting and publication scheduling are excluded.

### Number

A number is a JSON number and accepts integer and fractional values. JSON
strings, booleans, null for required fields, non-finite values and values that
cannot be represented by the supported JSON number conversion are invalid.
The existing `integer` field remains the exact signed 64-bit integer contract.

The YAML field accepts `required`, optional finite `min`, `max` and `default`.
A minimum cannot exceed a maximum and a default must lie within the configured
bounds. Values are validated against those bounds. The admin uses
`<input type="number" step="any">` and includes configured bounds in the input
attributes.

This is a general CMS number, not an arbitrary-precision decimal or financial
amount contract. Exact decimal money values remain future work.

### Shared behaviour

All four fields work at the top level and inside `set` and `collection` within
the existing nesting limits. Admin and GraphQL writes use the same registry
rules. The application service applies declared defaults and generates slugs
from configured sources consistently before validation. Invalid admin
submissions preserve their entered text for correction.

The fields are persisted in the existing JSON document representation. No
storage migration is required. GraphQL continues to expose their values through
the existing JSON value boundary rather than introducing new public GraphQL
scalar types in this increment.

The implementation uses a maintained date/time parsing crate rather than
hand-written calendar arithmetic. The dependency and enabled features must be
kept minimal and recorded in the lockfile.

## Consequences

- Content authors can declare common publishing metadata without repurposing
  unconstrained text fields.
- Every exhaustive field match in schema, application and API code must handle
  the new variants; tests must cover valid and invalid values at each boundary.
- Datetime parsing, admin form conversion and UTC normalisation need explicit
  round-trip tests, including offsets and invalid calendar values.
- Slug generation needs shared Unicode examples, manual-override and source
  stability tests, including behaviour when JavaScript is unavailable.
- Registry validation must reject malformed defaults and invalid number bounds
  before records are written.
- Existing record types and stored values remain unchanged.
- A future polymorphic `block` decision can reuse these richer scalar fields.
  Media and rich text remain governed by ADRs 0012 and 0022 respectively.
- Singleton editing, unique slug constraints, automatic slug routing,
  redirects, temporal scheduling and exact decimal values remain separate
  work.
