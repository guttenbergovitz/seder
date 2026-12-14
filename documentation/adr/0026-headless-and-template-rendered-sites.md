# 26. Headless capability with template-rendered sites

- Status: Superseded by [ADR 0057](0057-headless-content-delivery.md)
- Date: 2026-12-12
- Supersedes: ADR 0002, public-frontend exclusion

## Context

ADR 0002 defines Seder as headless-only and excludes a public rendered
frontend. The product mandate requires a developer to create and publish a
complete website from configuration, templates and assets, while retaining
headless access. These capabilities are compatible if rendering is an
optional interface over the same content services.

## Decision

Support both headless access and server-rendered public sites. A site may use
Seder's theme and template system or consume the GraphQL API without using the
renderer. Both paths use the shared application and domain rules described by
ADR 0024.

The initial renderer is intentionally limited to content and theme rendering;
it is not a visual page builder or a general-purpose application runtime.

## Alternatives considered

- **Retain headless-only scope.** Keeps a smaller runtime, but fails the
  mandated complete-site workflow and transfers routing/rendering work to
  every project.
- **Make rendering the only public interface.** Simplifies templates but
  removes the established headless API and contradicts ADR 0002's useful
  headless capability.
- **Support both through shared services.** Adds a renderer while retaining
  one set of content rules; requires clear template capabilities and
  published-content visibility.

## Consequences

- ADR 0002's no-public-frontend statement is superseded if this proposal is
  accepted; its headless-first API capability remains.
- Public routes and templates require explicit access rules, escaping and
  deterministic fallback behaviour.
- MiniJinja is the initial template engine per ADR 0024. This does not make
  theme inheritance, listing templates or arbitrary template queries
  implemented.
- Revisions, permissions, localisation and media must define how rendered
  content is exposed as those capabilities arrive.

## Implementation evidence

The API integration suite verifies that a draft is absent from GraphQL reads,
then verifies that publishing makes it visible through both GraphQL and the
public rendered route.
