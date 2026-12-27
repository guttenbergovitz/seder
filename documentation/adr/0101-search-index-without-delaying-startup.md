# ADR 0101: Rebuild the search index without delaying start-up

- **Status:** Accepted
- **Date:** 2026-12-27

## Context

The server rebuilds the whole search index before it listens. The rebuild is
what repairs the index after a failed write, a change to searchable fields or a
new index layout, but the server is unreachable while it runs.

On SQLite the rebuild is quadratic: `record_id`, `scope` and `locale` are
`UNINDEXED` in `records_fts`, so the `DELETE` before each insert scans the
whole index. Every save and publication pays for the same scan.

Restart time until `/health` answers, release build, one locale, measured on
2026-12-27:

| Records | SQLite | PostgreSQL (local Docker) |
| --- | --- | --- |
| 2,500 | 4 s | not measured |
| 5,000 | 16 s | 40 s |
| 10,000 | 67 s | 108 s |
| 50,000 | stopped after 8 minutes | not measured |

## Options considered

### Option A: rebuild in the background on every start

- Benefits: no new state; a failed index write still heals at the next start.
- Costs and risks: every start still spends the CPU and database time.

### Option B: rebuild only when a stored fingerprint changes

The fingerprint would cover the searchable schema and the index layout.

- Benefits: an ordinary start does no indexing.
- Costs and risks: new state to keep right. A missed input leaves a stale index,
  and a failed index write no longer heals unless it is also recorded.

## Decision

Option A, with the SQLite scan removed.

- The server listens first and rebuilds the index in the background.
- The rebuild prunes only index rows that existed before it started, so it
  cannot remove the row of a record written while it runs.
- On SQLite, a row's `rowid` is derived from its record, scope and locale, and a
  row is replaced or deleted by `rowid`. The existing index is dropped and
  rebuilt once on upgrade.

`seder reindex-search` still runs in the foreground and exits when done.

## Consequences

- Start-up no longer waits for the rebuild. Measured after the change on SQLite:
  ready after 0.5 s with 10,000 records and 2.6 s with 50,000, the index rebuilt
  3 s and 23 s later. Start-up still grows a little with the data, from other
  checks and from the look for rows under a foreign `rowid` (about 0.25 s at
  50,000).
- While the rebuild runs, search answers from what the index holds. After an
  ordinary restart that is the whole index; after an upgrade that recreates it,
  results are incomplete until the rebuild ends.
- A failed rebuild is logged, as today.
- PostgreSQL still rewrites every row on each start, now while serving. Option B
  stays open if that load matters.
- A delete that does not name record, scope and locale together, as trashing
  and unpublishing do, still scans the SQLite index.
