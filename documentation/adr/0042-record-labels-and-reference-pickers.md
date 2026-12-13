# ADR 0042: Record labels and reference pickers

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

Relation fields and component block references store record IDs. The admin
offered a native datalist of the first 100 drafts of the target type, but the
input still showed and accepted raw IDs. Records outside that list could not
be found, and some browsers show datalist labels poorly. Editors need to
find a record by what it is called. The project had no declared way to name
a record, so labels came from a `title` or `name` field when one existed.

## Options considered

### Searchable combobox backed by an admin endpoint

- Benefits: matches the pickers in Strapi, Payload and Sanity. It finds any
  draft of the target type, shows labels instead of IDs and works the same
  in every browser. The ID input remains the no-script fallback.
- Costs and risks: a new admin route and client script. Search scans drafts
  in memory until storage offers a query.

### Modal chooser with a record list

- Benefits: suits browsing and filtering large sets, as in Wagtail and
  Directus.
- Costs and risks: more interface for the common case of picking a known
  record; it can be added later on the same endpoint.

### Keep the datalist and show labels next to the input

- Benefits: no new route.
- Costs and risks: keeps the 100-record limit and the ID as the visible
  value.

## Decision

Record types accept an optional `label`, either a field name or a pattern
with `{field}` placeholders. Placeholders must name top-level text, slug,
date, datetime, email, URL, number, integer or single-select fields;
select values show their option labels. Without `label`, the `title` or
`name` value is used, then the record ID.

The authenticated admin route `GET /admin/{type}/options?q=&limit=` returns
up to 50 `{id, label}` objects for drafts whose label contains the query,
ignoring case, or whose ID equals it. Relation fields, multiple relations
and component block references use an ARIA combobox over this route. The
editor page embeds the labels of currently referenced records so values
show their labels on load. The ID input and datalist remain the no-script
fallback, and server-side reference validation is unchanged.

## Consequences

- Search scans at most 10,000 drafts per request in memory. A storage-level
  label search should replace it for large types.
- Labels describe drafts; publication state is not shown yet.
- Creating a referenced record from the picker is a separate increment.
- Patterns have no escape for literal braces.
