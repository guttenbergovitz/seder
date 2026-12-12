# Seder CMS product charter

> A little order in a world of content.
>
> In memory of Bob den Otter, creator of Bolt CMS. A focused and kind man.

## Mission

Evolve Seder into a lightweight, self-hosted, developer-friendly,
content-first CMS. A developer should be able to define content in
configuration, build a site with templates and assets, and hand the result to
an editor without writing site-specific Rust code.

Bolt CMS 5 is the primary product reference, especially its declarative
content model, editorial workflow and template-driven rendering. Seder is an
independent implementation. It preserves its Rust code and existing
capabilities where practical, and adopts the spirit of simplicity,
accessibility and maintainability associated with Bob den Otter's work.

## Product principles

- Self-hosted and operable without external SaaS services.
- Content-first, configuration-driven and headless-capable.
- A useful public website can be rendered from templates and assets.
- Predictable for developers and approachable for editors.
- Lightweight enough for small and medium websites.
- SQLite and one executable form the default installation; PostgreSQL remains
  supported. Redis, Node.js, external queues, search services and
  orchestration remain optional.
- Configuration and themes are the primary extension mechanisms. A plugin
  runtime is not an initial requirement.
- Rust domain rules and application services are shared by every interface.

## Target website workflow

The target onboarding flow is:

```sh
seder init example
cd example
seder serve
```

A project contains configuration, a theme with templates and assets, public
assets, and a writable data directory. Its exact layout must follow existing
repository conventions and will be settled during implementation planning.

An ordinary site workflow edits a content type, validates it, sees it in the
admin, creates and publishes a record, renders it with a template, and reads
it through GraphQL. None of those content-model changes require recompiling
Rust.

## Product boundaries

The first product milestone is one complete editorial path: define a
collection, create and edit a draft, preview it, publish it, render its public
URL, and retain it across restart. The later roadmap adds schema evolution,
themes and queries, relationships and taxonomies, localisation, media and
rich content, editorial maturity, and distribution.

Seder is not initially an enterprise digital experience platform, visual
page builder, multi-tenant SaaS, distributed system, AI-first content tool,
workflow orchestrator, or compatibility layer for PHP extensions.
