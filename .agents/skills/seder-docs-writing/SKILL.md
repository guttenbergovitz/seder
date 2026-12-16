---
name: seder-docs-writing
description: Write and maintain Seder user and developer documentation in calm, humanist, no-nonsense British English using Seder's Zola site and design system.
---

# Seder documentation writing guide

Use this skill whenever creating or editing pages in `docs-site/` (the Zola
documentation site) or public user/developer guides in the repository.

## Voice and tone

- **British English (`en-GB`) throughout:** *localisation*, *customise*,
  *colour*, *catalogue*, *behaviour*, *normalise*, *authorisation*, *centre*,
  *optimise*. Keep code identifiers, YAML keys, and HTTP headers exact as
  implemented (`color-scheme`, `localized`, `Authorization`).
- **Humanist and calm, never hype:** write like a seasoned colleague explaining
  a well-crafted tool over a quiet desk. Avoid exclamation marks, marketing
  adjectives (*blazing-fast*, *seamless*, *next-gen*, *powerful*, *effortless*),
  and filler intros (*In today's modern web ecosystem…*).
- **Direct and concrete:** open every page with 1–2 plain sentences stating
  what the feature does and when to use it. Prefer short paragraphs (2–4 lines),
  labelled examples, and scannable tables.
- **Honest about boundaries:** describe only implemented, verified behaviour.
  If a feature has a deliberate boundary or limit (for example, `admin` cannot
  be locked out, or MCP never auto-publishes), state it plainly.

## Audience separation

Keep editorial and engineering concerns cleanly separated:

- **Getting started (`/getting-started/`):** zero-to-running in under five
  minutes — install, `seder init`, `task dev`, first login, and `.env` basics.
- **User guide (`/user-guide/`):** written for editors, content leads, and
  workspace administrators. Focus on workflows, screens, keyboard shortcuts,
  and decisions — never require reading Rust source code.
- **Developer guide (`/developer-guide/`):** written for engineers building
  schemas, consuming APIs, integrating AI agents, and operating Seder in
  production. Show real YAML, `curl`, GraphQL, JSON-RPC, and CLI commands.

## Page structure

Every documentation page in `docs-site/content/` should follow this rhythm:

1. **Front matter:** `title`, `description`, `weight` (controls sidebar order).
2. **Opening summary:** 1–2 sentences answering *what this is* and *why it
   exists*.
3. **Minimal working example:** a realistic YAML snippet, HTTP request, or
   step-by-step editorial flow before diving into edge cases.
4. **Reference table or options:** concise Markdown table (styled automatically
   as `.ui-table`) for configuration keys, query parameters, or shortcuts.
5. **Notes and boundaries:** use `.ui-notice` (via `{{ notice(text="...") }}`)
   for important operational notes, not decorative callouts.

## Design system and visual consistency

`docs-site/` shares Seder's design language (see `.agents/skills/seder-design-style/SKILL.md`):

- **Tokens and typography:** reuse Seder's warm paper (`#F5F3F0`) and warm
  charcoal (`#232326`) palette, self-hosted `DM Serif Text` / `DM Sans` /
  `DM Mono`, Major Third (`1.25`) scale, and `24px` (`--rhythm`) baseline.
- **Shared primitives:** reuse `.ui-box`, `.ui-table`, `.ui-notice`, `.ui-kbd`,
  `.badge`, `.ui-details`, and `.button` classes from Seder's component library
  (`docs-site/static/css/components.css`) rather than inventing ad-hoc CSS.
- **No inline `style=` attributes** in templates or Markdown.

## Verification

Before handing off any documentation change in `docs-site/`:

```sh
task docs:build   # runs `zola check` and `zola build`
```

Confirm zero broken internal links, clean rendering in both light and dark
themes, and accurate parity with `contenttypes.yaml`, `STATUS.md`, and the
implemented binary.
