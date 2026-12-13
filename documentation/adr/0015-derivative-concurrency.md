# 15. Derivative generation under concurrency

- Status: superseded by ADR 0048
- Date: 2026-07-22
- Amends: ADR 0012 (on-request generation)

## Context

ADR 0012 generates image derivatives on first request. Review identified
two failure modes: CPU exhaustion when many uncached presets are requested
at once (image encoding, especially avif, is expensive), and a thundering
herd when concurrent requests trigger generation of the same derivative —
multiplied across processes in an AWS deployment.

## Decision

Generation is **single-flight at two levels**:

- **Per process**: an in-flight registry (`tokio::sync::OnceCell` per
  derivative key). Concurrent requests for the same derivative await the
  same task.
- **Cross-process**: before generating, a process takes a short-lived lock
  in the database (`GET_LOCK` on MySQL, advisory lock on PostgreSQL,
  single-writer guarantee on SQLite). A process that misses the lock polls
  briefly for the derivative to appear on the storage driver, then serves
  it.
- Generation runs on a bounded, dedicated worker pool (separate from the
  request runtime), so N concurrent unique derivatives cost at most the
  pool size in CPU.
- Failure to acquire within the deadline: `503` with `Retry-After`, never
  a duplicated computation.

## Consequences

- A cold cache costs at most one generation per derivative fleet-wide.
- Avif presets remain an opt-in knowing their encode cost (ADR 0012).
- The lock is a database capability used by all three engines; added to
  the capability matrix.
