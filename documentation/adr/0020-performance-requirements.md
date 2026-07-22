# 20. Performance requirements

- Status: accepted
- Date: 2026-07-22

## Context

Architecture decisions (storage engine, JSON documents, multi-database
abstraction, GraphQL schema) have performance implications. Without explicit
targets, cannot validate whether design achieves acceptable production
performance.

## Decision

Performance targets for v1 release, measured under production-like conditions
(PostgreSQL backend, 4 CPU cores, 8GB RAM, 100k records in database).

### Response time (95th percentile)

- Single record query (by ID): **<50ms**
- Collection list (50 items, no relations): **<100ms**
- GraphQL nested query (3 levels deep, references resolved): **<200ms**
- Search query (keyword search, 50 results): **<150ms**
- Media derivative generation (first request, 1920×1080 → 800×600): **<2s**
- Admin panel page load (initial HTML render): **<300ms**

### Throughput (single instance)

- Read queries (GraphQL): **1000 req/sec**
- Write mutations (with revision creation): **100 req/sec**
- Concurrent media derivative generation: **20 simultaneous transforms**

### Resource usage (single instance, idle → under load)

- Memory: **<512MB idle, <2GB under sustained load**
- Database connections: **<25 per instance** (pool size)
- Storage growth: **<10MB per 1000 records** (excluding media files)

### Scalability

- **Horizontal scaling:** Stateless binary supports N instances behind load
  balancer. No shared in-process state beyond database connection pool.
- **Read replicas:** GraphQL queries support read-replica routing (mutations
  always hit primary).
- **Cache effectiveness:** ETags on GraphQL responses reduce database queries
  to <5% on repeated identical queries (client sends `If-None-Match`, receives
  304 Not Modified).

### Availability

- **Uptime target:** 99.5% (allows ~3.6 hours downtime per month for maintenance)
- **Startup time:** <5 seconds (schema validation, GraphQL schema construction,
  database connection pool initialisation)
- **Graceful shutdown:** Finish in-flight requests before exit, hard timeout
  at 10 seconds

### Data limits (enforced in schema validation)

- Maximum record size: **1MB JSON** (prevents pathological documents)
- Maximum revisions per record: **100** (retention policy, oldest deleted first)
- Maximum supported locales: **20**
- Maximum nesting depth (repeater/block fields): **10 levels**
- Maximum media upload size: **50MB** (original file)
- Maximum processed media size: **20MB** (derivative output)

## Rationale

- **50ms single-record target:** Standard SPA expectation for API latency.
  Leaves headroom for network RTT (~20–50ms) to stay under 100ms total.
- **100 req/sec writes:** CMS write rate typically 1–2 orders of magnitude
  lower than reads. Headroom for autosave (every 30s per active editor).
- **2s derivative generation:** First request pays generation cost, subsequent
  requests served from cache (immutable URLs). User-facing page embeds
  pre-generated derivatives.
- **1MB record limit:** Prevents abuse. Typical article ~10–50KB. Block-heavy
  pages approach 200–500KB.
- **100 revision limit:** Unbounded growth kills database. 100 revisions =
  weeks of hourly autosaves + manual saves.

## Consequences

- **Load testing required before v1:** Use `k6` or similar to validate targets
  under realistic load (record size distribution, query patterns).
- **Metrics endpoint:** Expose `/metrics` (Prometheus format) with:
  - Query latency histogram (by operation name)
  - Throughput (queries/sec, mutations/sec)
  - Database pool stats (active connections, wait time)
  - Cache hit rate (ETag 304 responses)
- **Monitoring in production:** Actual P50/P95/P99 recorded and compared to
  targets. Regression alerts if P95 exceeds target by >20%.
- **Database indexes required:** Ensure indexes exist on:
  - `records(type_key, status)`
  - `records(published_at)` for ordering
  - `search_vector` GIN index (PostgreSQL) or FTS5 (SQLite)
- **Query budget:** GraphQL queries enforce max depth (10 levels) and max
  complexity (weighted field count) to prevent abusive queries.
- **Media derivative pool:** Concurrency limit (20 simultaneous) prevents
  memory exhaustion from parallel image processing. Requests queue if pool full.
- **Non-goals for v1:**
  - Sub-10ms query latency (requires query result caching layer)
  - >10k req/sec read throughput (single instance; add instances instead)
  - Real-time subscriptions (no WebSocket transport)
  - Incremental static regeneration timing guarantees
