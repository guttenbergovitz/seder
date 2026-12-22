# Seder CMS product charter

> A little order in a world of content.
>
> In memory of Bob den Otter, creator of Bolt CMS. A focused and kind man.

## Mission

Evolve Seder into a lightweight, self-hosted, developer-friendly,
headless CMS. A developer defines content in configuration, consumes it
through GraphQL or REST, and hands the editorial workflow to an editor
without writing site-specific Rust code.

Bolt CMS 5 is the primary product reference, especially its declarative
content model and editorial workflow. Seder is an
independent implementation. It preserves its Rust code and existing
capabilities where practical, and adopts the spirit of simplicity,
accessibility and maintainability associated with Bob den Otter's work.

## Product principles

- **Guarantees over feature checklists:** Seder competes on verifiable
  correctness — safe schema evolution, transactional integrity, explicit
  publishing, and honest recovery boundaries — rather than accumulating endless
  field widgets or plugins.
- **Content Engineering for developers, calm for editors:** content models and
  data changes follow an inspectable `Plan → Validate → Apply → Verify → Rollback`
  discipline for engineers and operators, while the editorial workspace remains
  approachable and protective of human work.
- Self-hosted and operable without external SaaS services.
- Content-first, configuration-driven and headless-first.
- Consumers own public presentation. The built-in theme serves the admin.
- Lightweight enough for small and medium websites.
- SQLite and one executable form the default installation; PostgreSQL remains
  supported with matching semantics. Redis, Node.js, external queues, search
  services and orchestration remain optional.
- Configuration defines the content model. Consumers integrate through stable,
  typed content APIs and clean backend primitives rather than CMS-maintained
  frontend plugins.
- Rust domain rules and application services are shared by every interface, and
  every published guarantee is backed by automated verification.

## Target website workflow

The target onboarding flow is:

```sh
seder init example
cd example
seder serve
```

A CMS project contains configuration and a writable data directory. The
consumer owns its storefront, website or other presentation. An ordinary
workflow defines a content type, creates and publishes a record in the admin,
then reads it through GraphQL or REST.

## Product boundaries

The core workflow covers definition, drafting, publication and content
delivery. A future admin preview may display a page rendered by the consuming
application before publication. See [ADR
0057](../adr/0057-headless-content-delivery.md).

Seder is not initially an enterprise digital experience platform, visual
page builder, multi-tenant SaaS, distributed system, AI-first content tool,
workflow orchestrator, or compatibility layer for PHP extensions.
