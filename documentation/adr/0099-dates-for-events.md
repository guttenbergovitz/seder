# ADR 0099: Dates for events: range filters, precision, order and time zones

- **Status:** Accepted
- **Date:** 2026-12-27

## Context

Seder has `date` and `datetime` fields. A site with events cannot ask the API for
upcoming events or for those in a given month, because predicates know only
equality and containment. An editor can save an end before a start, can enter
only a full date, and has to convert local time to UTC by hand.

## Options considered

### Option A: a `daterange` field type

- Benefits: one widget and one value for a period.
- Costs and risks: a new value shape in storage, filtering, sorting, both APIs,
  code generation and content files. An open-ended or single-day event needs
  special rules.

### Option B: two ordinary fields and an ordering rule

- Benefits: stored values, sorting and filtering stay as they are. A period with
  no end is simply an empty field.
- Costs and risks: the editor sees two pickers, and a period is a convention of
  the content type rather than one value.

## Decision

Option B, with four additions.

1. **Range predicates.** `gt`, `gte`, `lt` and `lte` (GraphQL `GREATER_THAN`,
   `GREATER_OR_EQUAL`, `LESS_THAN`, `LESS_OR_EQUAL`) work on `date`, `datetime`,
   `integer` and `number` fields. Numbers compare as numbers, dates and times as
   points in time. A bound is written like a value of the field. A record with
   no value matches no range. Predicates combine with AND, so "overlaps May" is
   `starts_at < 1 June` and `ends_at >= 1 May`.
2. **Order of two fields.** A `date` or `datetime` field may name an earlier
   field with `not_before: starts_at`. Both must be of the same kind and
   precision and not localised. The rule holds when both have a value.
3. **Precision.** A `date` field may set `precision: day` (default), `month` or
   `year`, stored as `YYYY-MM-DD`, `YYYY-MM` or `YYYY`. A value must match the
   precision of its field.
4. **Time zone.** A `datetime` field may set `timezone: Europe/Warsaw`. The
   editor shows and accepts local time in that zone; storage and the APIs keep
   UTC. A local time that does not exist because of a clock change is refused;
   an ambiguous one takes the earlier instant. This needs a time zone database
   as a new dependency.

There is no `now` keyword: a consumer sends the instant it means, so that a
response depends only on its request.

## Consequences

- Range predicates must give the same result in SQLite, PostgreSQL and the
  in-memory path used for localised lists.
- Changing the precision of a field that has values needs a migration; adding
  `not_before` is refused while a stored record breaks it.
- One time zone per field. A zone chosen per record, recurring events and
  availability or booking are out of scope. Bookings need transactions that do
  not belong in a content store.
- Range filters read every record of a type in PostgreSQL until content fields
  can be indexed.
