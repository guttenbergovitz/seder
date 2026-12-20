+++
title = "Is Seder for you?"
description = "A short check: what Seder is for, what it leaves to you, and when another tool fits better."
weight = 0
+++

Seder suits a team that wants its content model in a file it can review, and an API that
its own front end reads. It is not a site builder. This page helps you decide in a few
minutes. The [introduction](@/getting-started/introduction.md) has the longer argument.

## Seder fits when

- Your content types live in `contenttypes.yaml`, reviewed and versioned like code.
- You run the server yourself and want the content in one SQLite file, or PostgreSQL when you
  need it.
- Your front end is yours, in any framework, and reads content over REST, GraphQL or MCP.
- Editors need drafts, review, scheduled publishing and a trash, without installing plugins.
- You want one binary to run, back up with `seder backup` and restore with `seder restore`.

## Seder does not

- Render your public pages. Your application does that. The server-rendered HTML routes are
  deprecated, and `ENABLE_PUBLIC_HTML=0` turns them off.
- Run as a hosted service. You host it.
- Offer plugins or a theme marketplace.

## Pick another tool when

- Your main need is a hosted service with no server to run.
- Your site is mostly rendered by the CMS itself, with editors building layouts visually.
- You need plugins for features that the core does not have.

## The five-minute test

Follow the [quick start](@/getting-started/quick-start.md). If you have the admin open and a
content type of your own in front of you within a few minutes, the model fits how your team
works. If the steps stop making sense, the content model or the hosting is probably not what
you need, and it is better to know that now.
