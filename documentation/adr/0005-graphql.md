# 5. GraphQL-only API

- Status: Superseded by [ADR 0057](0057-headless-content-delivery.md).
- Date: 2026-07-22
- Amended: 2026-07-22 (GraphQL-only for v1)

## Context

REST alone covers most consumers, but GraphQL gives frontend teams precise
selection over nested, relational content — the exact shape produced by Block
and Repeater fields. Payload demonstrated that both interfaces can be derived
from one schema definition, but this doubles the testing surface and
implementation complexity.

## Decision

GraphQL is the sole API interface for v1, derived from content type
definitions. REST can be added in a later release if demand justifies the
maintenance cost.

## Rationale

- GraphQL handles all REST use cases: single records (query by ID), lists
  (with filters), mutations (create/update/delete).
- Nested content (repeaters, blocks, references) maps naturally to GraphQL
  selection sets.
- One API surface = half the testing, half the edge cases, half the
  documentation.
- OpenAPI can be derived later if REST demand emerges.

## Consequences

- The GraphQL schema is built dynamically at startup from the schema registry
  (`async-graphql` dynamic schema). No code generation step.
- The original admin panel design used GraphQL for all data fetching. ADR 0024
  supersedes that requirement for in-process admin operations.
- Consumers unfamiliar with GraphQL face learning curve. Documentation must
  include query examples for common patterns.
- Subscriptions are out of scope for the initial milestones.

## Amendment rationale (2026-07-22)

Originally planned REST + GraphQL. Double API surface = double testing burden,
double edge cases, double docs. GraphQL covers all REST use cases. Ship one
well-tested interface, add REST later if users demand it. YAGNI.

GraphQL remains the external content API. ADR 0024 supersedes only the
requirement that the in-process admin panel use GraphQL as its service
boundary.
