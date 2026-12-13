# ADR 0044: Field placement and derived defaults

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

The editor renders every top-level field in one column in declaration
order. Publication, SEO and similar supporting fields compete with the main
content. Several fields also have an obvious value that editors should only
need to change occasionally, such as a reader-facing date or a meta title.
Seder's `slug` copies its source once when the record is written; other
fields have no way to derive a value. `seder-aze.24.10` plans field labels,
help and visibility metadata.

## Options considered

### Placement metadata on fields

- Benefits: types keep a flat data shape; the admin decides where a field
  appears. Payload (`admin.position: sidebar`) and Wagtail (panels and tabs)
  use this model.
- Costs and risks: one more schema block to validate.

### Separate layout section per type

- Benefits: layout is described in one place.
- Costs and risks: field names are repeated and can drift from `fields`.

### Derive defaults at write time

- Benefits: stored data is complete and simple to query.
- Costs and risks: values freeze; a changed title leaves the old meta title.

### Derive defaults at read time

- Benefits: a blank field follows its source until an editor overrides it.
- Costs and risks: reads compute values; filters and sorts must use the
  derived value.

## Decision

Fields accept an optional `admin` block with `placement: main | sidebar`
(default `main`) and `tab: <name>`. Main fields without a tab appear in a
default Content tab. Tabs appear in first-use order; sidebar fields appear
under the Publishing panel. Nested fields stay with their parent. The
`admin` block also carries the labels and help planned in `seder-aze.24.10`.

Scalar fields accept `fallback`, a field name or `{field}` pattern using
the grammar from [ADR 0042](0042-record-labels-and-reference-pickers.md),
or one of the system values `first_published_at` and `label`. A blank or
absent value is not stored; the API returns the derived value and reports
which fields were derived. The admin shows the derived value as the input
placeholder. `slug` keeps write-time `uses`, because a public address should
not change silently.

## Consequences

- API consumers receive complete values without reimplementing defaults.
- Filtering and sorting on derived fields resolve the fallback first.
- Placement never affects validation or storage.
