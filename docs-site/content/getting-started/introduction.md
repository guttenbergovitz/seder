+++
title = "Introduction"
description = "What Seder is, where the name comes from, which problems it addresses for each role, and what it deliberately leaves out."
weight = 0
+++

Seder is a self-hosted content management system written in Rust. You describe your
content in a YAML file. Editors write it in a browser. Your application reads it through
REST, GraphQL or MCP. It ships as one binary, with SQLite by default and PostgreSQL
when you need it.

It is a headless CMS. It stores and serves content and does not render your pages. That
is a deliberate split, and most of this introduction is about why.

## Why it exists

Most sites need the same handful of things: someone to sign in, a way to write and
schedule a page, a few forms, some files, and an API for the front end to read. Getting
those right takes longer than it should, and each project pays for them again, usually
with a larger dependency tree than the job needs and a platform that is harder to leave
each year.

Seder starts from the other end. It does the common things once, in one small program
you can read, run on a machine you control, and keep for as long as the site lives. It is
not meant to suit every project. Where a site needs something unusual, your application
should provide it, and Seder gets out of the way.

If you are evaluating it, the sections that matter first depend on your role. Owners and
managers can start with the problems table below. Editors can skip to the admin guide.
Developers and operators can go straight to the quick start and the reference pages.

## The name

*Seder* is Hebrew for *order*. It is also the name of the ritual meal that opens
Passover, a set order of readings, questions and actions that the household follows
together, year after year. The word has the sense of an ordered sequence that everyone
at the table can follow.

That is the intent behind the project. The product charter puts it in one line: *a little
order in a world of content*. Content tends to sprawl. Types drift, fields are copied
between sites, and each new project relearns the same editorial workflow. Seder tries to
impose a small amount of order on that: content defined once, in a file you can read and
review, with a predictable path from draft to publication.

Bolt CMS is the primary product reference. Its declarative content model, its editorial
workflow and its dislike of bloat shaped Seder's direction. Seder is an independent
implementation written in Rust.[^bolt]

## Why another CMS

Most content systems fall into one of two camps.

- **Monolithic platforms** bundle rendering, plugins, a database and a theme engine. They
  are powerful and heavy, and the content model is tangled with the presentation. Changing
  one lens means touching several others.
- **Hosted headless services** separate content from presentation, but put your content
  in someone else's cloud, price it by usage, and make the editorial model a product
  decision you do not control.

Seder aims for the space between. It is headless, so your presentation stays in your
hands. It is self-hosted, so the content and its database stay where you put them. It is
small, so there is little to learn and less to keep running.

## Problems by role

The same product serves several people. Each has a different pain, and Seder addresses a
different part of it.

| Role | Common pain | What Seder gives |
| --- | --- | --- |
| **Project owner** | Vendor lock-in, unclear cost, and a platform that grows harder to leave every year. | Your content is YAML and a SQLite file, both yours. Seder has no licence fee or usage charge. One binary means fewer servers, fewer services and less update work, so both the up-front build and the running cost can fall. |
| **Project manager** | Content readiness is invisible until launch week. Nobody can say which pages are final, who changed what, or when things go live. | Each record shows its state: draft, published, or changed since publication. Scheduled publication and expiry let launch dates be set in advance. The audit log records who did what, and roles limit who may publish. The content model lives in version control, so changes to it are reviewed like code. |
| **Content editor** | Forms that do not match the content, lost work, and fields that break the front end. | Fields are typed and validated in the editor, with the same rules the API enforces. Rich text is structured, so it cannot carry stray markup. Undo is a revision, and deleted records go to the Trash first. |
| **Developer** | Writing a new content type means writing code, and each API is shaped differently. | Content types are declared in YAML and become REST, GraphQL and OpenAPI surfaces without extra code. Webhooks, signed previews and typed TypeScript output are included. |
| **DevOps** | Several moving parts to run, back up and upgrade, and a schema change that silently corrupts data. | One binary, with an optional PostgreSQL. Backups are a single command. Every start checks the schema against stored data and refuses changes that would lose or corrupt content. |

## Battery included, without bloat

Most web applications need the same things: accounts and roles, forms, media, search,
an audit trail, scheduled publishing, webhooks, an API, and a way to delete things
safely. Each project reimplements these, often badly, and most of the code is the same
from one site to the next.

Bolt CMS was built on the same allergy to bloat, and Seder takes it on as a principle. Its
approach is no-nonsense: provide that standard library once, without ceremony, and ship only
what is needed. Each feature is a building block, you turn on the ones you need, and the
rest does not burden the system. There are no plugins to install and no extension points to
learn. The trade-off is deliberate: Seder covers the common case well and does not try to
cover every case. Anything it does not do, your application does, and the content API is the
line between the two.

## Headless first

A headless CMS separates the editor's content from the reader's page. Seder keeps that
line firm.

- The **content model** lives in YAML, reviewed like code.
- The **editor** is a server-rendered admin, built for people who write for a living.
- The **consumer** is your site, your app, or an agent. It reads content through
  `/api/v1`, `/graphql` or `/mcp`, and renders it however it likes.

Headless delivery lets one set of content serve a website, a mobile app and a newsletter
without duplicating anything. It also keeps the CMS out of your front-end build, so a
change in the design does not need a change in the CMS.

Seder ships a theme for the admin and a minimal public template only as a fallback. You
are expected to render the public site yourself.

## AI, used with care

Seder treats AI as a helper for people and agents, not as the author of record.

- **Drafting in the editor.** The editor can ask a configured AI provider for a draft of a
  record. The draft fills the fields in the editor, and nothing is saved until an editor
  saves it. The provider is set per instance.
- **Agents through MCP.** Seder exposes an MCP server with a token-based sign-in. By
  default it is read-only: an agent can inspect the schema, search and read records, and
  validate a draft without saving it. An administrator can allow draft creation. Agents
  never publish.
- **Machine-readable content.** `llms.txt` and `llms-full.txt` describe the published
  content for language models, and the Markdown view of any record gives an agent the
  content without the markup around it.

The rule behind all three is the same. A person decides what goes live.

## Ambition

Seder aims to stay small enough that a small team can understand all of it, and dependable
enough that a larger team can rely on it for years. The long-term goal is a content platform
with the simplicity of a text file, the safety of a database with migrations, and the
openness of a standard API. It is not trying to be an enterprise experience platform, a
visual page builder, or a multi-tenant SaaS. Those are real needs, and other tools meet them
well.

The current release provides content modelling, draft and publication workflow, three APIs,
forms, media, search, audit, Trash, single sign-on and a command-line tool. The
[roadmap](https://github.com/guttenbergovitz/seder/blob/main/documentation/ROADMAP.md)
records what comes next.

## Where to go next

- To run it in five minutes, read [Quick start](@/getting-started/quick-start.md).
- To understand the design, read [Architecture](@/getting-started/architecture.md).
- To describe your content, read [Content modelling](@/developer-guide/content-modelling.md).
- To integrate with it, read [REST API](@/developer-guide/rest-api.md).
- To run it in production, read [Deployment](@/developer-guide/deployment.md).

[^bolt]: The product charter is dedicated to Bob den Otter, the creator of Bolt CMS.
