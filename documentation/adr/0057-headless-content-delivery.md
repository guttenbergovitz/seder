# ADR 0057: Headless content delivery through GraphQL and REST

- **Status:** Accepted
- **Date:** 2026-12-14
- **Supersedes:** ADR 0026 and the public template-rendering scope of ADR 0024.
  This decision also settles the content API scope discussed in ADRs 0005 and 0027.

## Context

Seder manages content and its editorial lifecycle. Consuming applications
choose their own public presentation. The built-in admin has its own design
system and light and dark themes, whose palette draws from
[Guttenbergovitz](https://github.com/guttenbergovitz/guttenbergovitz-theme).

## Options considered

### Deliver content through APIs

Consumers keep control of routing, presentation and deployment. The CMS
maintains two transport contracts with shared rules. A preview of the
consumer's presentation needs a separate integration.

### Also render public sites in Seder

A self-contained site can run in a single process. Seder also has to define
and support public routing, templates, site themes and asset conventions.

## Decision

Deliver content through GraphQL and REST. Both transports use the shared
application services for querying, validation, authorisation and publication
visibility. The server-rendered admin may use those services in-process.

Consumers render public pages and own site routes and themes. Seder's built-in
theme applies to the admin. Public template rendering, site-theme loading and
theme-backed template selection are outside the current product scope.

## Consequences

- Define the REST contract and the transition from the existing public HTML
  route separately. Media asset delivery is part of the content service.
- A future editorial preview may display a page rendered by the consuming
  application in the admin before publication. Draft access and the
  integration contract are separate decisions.
