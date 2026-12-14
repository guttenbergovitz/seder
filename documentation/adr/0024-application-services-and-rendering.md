# 24. Shared application services and template rendering

- Status: Accepted in part. Public template rendering superseded by [ADR 0057](0057-headless-content-delivery.md).
- Date: 2026-12-12
- Supersedes in part: ADR 0005's requirement that the admin uses GraphQL for
  all data fetching

## Context

The current GraphQL layer calls storage and applies validation directly.
Seder's product direction adds an editorial interface and server-side
templates. Duplicating those rules in new handlers would make validation,
publication visibility and querying differ by entry point. Internal HTTP
calls would add a network boundary to work that runs in one process.

The preferred template candidate, MiniJinja, evaluates templates
synchronously. Calling asynchronous storage from a template function by
blocking a Tokio worker would couple rendering to runtime internals and risk
blocking the request executor.

Bolt research is recorded in [the comparative report](../research/bolt-5.2.md).
The current capability gap is in [the assessment](../product/assessment.md).

## Decision

Introduce a transport-independent application layer for content commands and
queries. GraphQL, the admin and template rendering call these services
directly. Storage remains behind the existing repository boundary. Do not use
internal HTTP between in-process interfaces and services.

Query and authorise required data before rendering, then pass an explicit
request-scoped context to MiniJinja. Template evaluation is synchronous;
template functions must not access storage or block on database work.
Request-scoped prefetching and caching can be introduced where measured query
patterns justify them.

MiniJinja is the selected initial engine. HTML autoescaping applies to .html
templates. Rich text remains escaped; marking content safe requires a future
explicit sanitisation policy.

## Alternatives considered

- **Keep GraphQL as the application boundary.** Minimal immediate change, but
  admin and templates would need to call GraphQL or duplicate rules.
- **Call GraphQL over local HTTP.** Reuses the transport contract, but adds
  serialization, network failure paths and unnecessary latency inside one
  process.
- **Use an asynchronous template engine or block on async queries.** Could
  permit lazy template queries, but adds complexity or blocks runtime workers.
- **Prefetch an explicit render context.** Keeps template evaluation
  synchronous and data access visible; may need batching as templates grow.

## Consequences

- The application crate is the shared home for schema validation, relationship
  checks, draft writes, publication and published reads. Full permissions and
  a general typed query model remain future work.
- The GraphQL schema remains an external transport contract, not the domain
  service boundary.
- New admin and template entry points can be added without an internal HTTP
  dependency.
- Query prefetching is explicit; template authors may have fewer arbitrary
  database-backed helpers than in Bolt.
- The initial crate boundary is application; MiniJinja is a direct dependency
  there. The broader theme contract and arbitrary content helpers remain
  future decisions.

## Implementation evidence

The API and admin call the same ContentService. The API integration suite and
admin HTTP workflow exercise shared published visibility. Tests verify HTML
escaping. Both route handlers await storage and file reads before calling the
synchronous renderer; the renderer itself has no storage handle.
