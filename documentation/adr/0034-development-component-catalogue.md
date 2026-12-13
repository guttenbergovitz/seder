# ADR 0034: Development component catalogue

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

Contributors need to inspect actual editor controls in both themes and try
their behaviour without opening or editing content records.

## Options considered

### Maintain a separate preview application

- Benefits: the development tool can run independently from Seder.
- Costs: the build pipeline and examples can diverge from the server-rendered
  components and assets they are meant to represent.

### Serve the catalogue from Seder

- Benefits: each example can use the same Rust renderers, styles and browser
  behaviour as the editor, with one application to run.
- Costs: the application must register the catalogue only where requested.

## Decision

Serve a standalone catalogue at `/design-system` when
`ENABLE_COMPONENT_CATALOGUE=1`. The development Compose service sets this
flag. The server omits the route by default. The page uses its own layout,
fixture data and the shared admin assets. It does not use a CMS session,
load content records or offer HTTP write actions.

## Consequences

- Contributors can see new component styles in the catalogue as soon as the
  application is rebuilt.
- Client-side examples can be edited, added, removed and reordered locally.
  Reloading the page restores the original examples.
