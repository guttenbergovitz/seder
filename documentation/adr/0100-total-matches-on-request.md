# ADR 0100: Total matches in content lists, on request

- **Status:** Accepted
- **Date:** 2026-12-27

## Context

Content lists report `meta.has_next` (ADR 0090) and GraphQL pages report
`hasNext` (ADR 0094). A consumer cannot show "page 2 of 12" or "37 events in
May". ADR 0090 deferred a total because counting costs a second query that must
follow the same filters, predicates, locale and ownership rules as the list.

## Options considered

### Option A: a total on every list

- Benefits: nothing to ask for.
- Costs and risks: every list request pays for a count, whether it is read or
  not.

### Option B: a total when the request asks for it

- Benefits: current requests cost what they cost today.
- Costs and risks: one more parameter, and two code paths to keep in step.

### Option C: a separate count endpoint

- Benefits: the list is untouched.
- Costs and risks: a second request that must repeat every filter, with its own
  contract in both APIs.

## Decision

Option B.

- REST: `GET /api/v1/content/{type}?total=true` adds `meta.total`. Without the
  parameter the response is unchanged.
- GraphQL: `DocumentPage` gains `total`, computed only when the query selects
  it.
- The total is the number of records the same request would return with no
  `limit` and `offset`: published records for a public list, and the records the
  caller may read for a draft list.
- Where the database pages a list, it also counts it, through one storage method
  for both engines. Where a list is filtered in memory, the matches are counted
  there.

The audit list and search are not included.

## Consequences

- A count reads every matching record. Range and field filters cannot use an
  index in PostgreSQL today, so there it reads the whole type.
- The page and the total are read separately. A publication between the two can
  make them disagree for that one response.
- The count must follow every future filter. Parity tests compare it with the
  number of records the unpaged list returns.
