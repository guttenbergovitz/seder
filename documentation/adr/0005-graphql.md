# 5. GraphQL alongside REST

- Status: accepted
- Date: 2026-07-22

## Context

REST alone covers most consumers, but GraphQL gives frontend teams precise
selection over nested, relational content — the exact shape produced by Block
and Repeater fields. Payload demonstrated that both interfaces can be derived
from one schema definition.

## Decision

REST and GraphQL are both first-class interfaces, derived from the same
content type definitions. Naming and semantics are identical across both.

## Consequences

- The GraphQL schema is built dynamically at startup from the schema registry
  (`async-graphql` dynamic schema). No code generation step.
- Filtering, relation depth, drafts and auth behave identically in both
  interfaces; one implementation serves both.
- Double the API surface to test. Accepted, mitigated by shared derivation.
- Subscriptions are out of scope for the initial milestones.
