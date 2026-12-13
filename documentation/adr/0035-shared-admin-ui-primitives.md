# ADR 0035: Shared admin UI primitives

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

The admin and the [development catalogue](0034-development-component-catalogue.md)
need to render the same controls and states. Examples maintained separately
from the shared renderers can diverge from the application.

## Options considered

### Maintain independent examples

- Benefits: the catalogue can change without changes to the admin.
- Costs: duplicate markup and behaviour can conceal differences in styles,
  keyboard interaction and state handling.

### Share renderers, styles and browser behaviour

- Benefits: the catalogue exercises the same controls and styling as the
  admin, and pages can compose the same layout primitives.
- Costs: changing shared markup, tokens or behaviour requires checking the
  examples and the affected admin views.

## Decision

Render the admin and catalogue on the server. Keep shared Rust renderers in
the admin module, shared presentation in CSS and shared browser interactions
in JavaScript. Use semantic CSS custom properties for theme overrides and
layout utility classes for options such as gaps. Use component classes for
presentation and data attributes for shared behaviour.

Organise catalogue entries from foundations and atoms through molecules,
organisms, templates and pages. List layout primitives separately for direct
access. Use shared renderers where available and identify native HTML and
example compositions. Keep the catalogue navigation, controls and source
display separate from shared component behaviour. Render examples from
fixture data and show the HTML of the current specimen.

## Consequences

- Changes to shared UI primitives can be reviewed in the catalogue before
  and after they are used in an admin view.
- Copying an example gives its HTML. Its appearance and behaviour depend on
  the corresponding Seder assets.
- Site themes for public content use their own templates and assets. The
  catalogue files and admin primitives are internal to the built-in UI.
