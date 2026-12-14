# 2. Headless-first architecture

- Status: Accepted with delivery scope updated by [ADR 0057](0057-headless-content-delivery.md).
- Date: 2026-07-22

## Context

A CMS can render the public website itself (Bolt, Drupal, Statamic) or expose
content only through an API (Payload, Contentful). Rendering and management in
one system couples the content model to presentation concerns and forces every
consumer into the built-in templating stack.

## Decision

The system is headless-first. The API is the product. The system renders no
public frontend. The admin panel is built as a client of the same public API
that external consumers use.

## Consequences

- There is exactly one data access path. Features cannot accidentally exist in
  the admin but not in the API.
- Versioning, authentication, drafts and webhooks are core concerns, not
  add-ons.
- Consumers choose their own frontend stack.
- The admin panel stays deliberately thin: server-rendered, no SPA framework.
- Preview of unpublished content must be solved through the API (draft tokens),
  because there is no built-in site to preview against.

The public-rendering exclusion above is superseded by ADR 0026. The headless
API remains a supported interface.

[ADR 0057](0057-headless-content-delivery.md) is the current decision on
headless delivery through GraphQL and REST and consumer-owned rendering.
