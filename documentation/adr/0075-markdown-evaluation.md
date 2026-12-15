# ADR 0075: Markdown authoring alongside structured rich text

- **Status:** Accepted
- **Date:** 2026-12-15

## Context

`seder-aze.24.12` asked whether Seder should introduce a dedicated `type: markdown`
field or import workflow alongside the structured rich-text document tree
established by [ADR 0022](0022-richtext.md).

Some developer-facing teams prefer authoring plain-text Markdown for technical
documentation or changelogs. However, Seder's `richtext` field already provides
a validated, sanitised JSON node tree with:

- media-reference tracking and usage-aware deletion protection (ADR 0051),
- structured table cells and merge validation (ADR 0053),
- allowlisted video, social post and map embeds (ADR 0056),
- deterministic HTML rendering without raw HTML passthrough.

## Decision

Keep the **ADR 0022 structured rich-text document tree (`type: richtext`) as the
single canonical rich-text storage model** in Seder. Do **not** add a parallel
`type: markdown` field type to the core schema.

### Explicit boundary for Markdown workflows

1. **Plain-text Markdown strings (headless frontends):** Projects that genuinely
   want raw Markdown strings (for example, developer docs rendered by an Astro,
   Next.js or Hugo frontend) should use `type: textarea` (with `localized: true`
   when needed). Seder stores and validates the bounded string without
   duplicating a second HTML sanitisation or media-reference pipeline.
2. **Future Markdown import (if needed later):** Any future Markdown paste or
   import feature in the editor must parse into the canonical ADR 0022 document
   tree on write rather than persisting raw Markdown inside `richtext`.

## Consequences

- One canonical rich-text contract, one media-reference graph, one table/embed
  validator, and zero duplicate HTML sanitisation surface.
- Headless consumers that prefer Markdown remain fully supported via `textarea`
  without complicating the CMS core.
