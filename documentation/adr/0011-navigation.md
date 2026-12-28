# 11. Navigation menus

- Status: superseded by [ADR 0104](0104-navigation-menus.md)
- Date: 2026-07-22

## Context

Navigation is the one content structure every consumer site needs and the
research (`research/navigation.md`) shows a clean split: file-based,
page-rendering systems define menus in config or derive them from the page
tree (Bolt's `menu.yaml`, Grav's tree); API-first systems model menus as
ordinary records (Drupal's `menu_link_content`, Payload's globals pattern,
Directus's collection pattern) because editors must change menus without a
deployment. Bolt additionally shows the failure mode of path-based links:
they break silently when a slug changes.

## Decision

Menus are records on the unified engine (ADR 0007):

- **Which menus exist is configuration**; **what they contain is content.**
  Menu keys are declared (`menus:` in configuration), items are records
  managed in the admin.
- A menu item carries: `label` (text, localised per ADR 0008), `link`
  (either a relation to any record — collection item, taxonomy term,
  singleton — or an external URL, exactly one of the two), `parent`
  (self-relation), `sortorder`.
- Internal links store the record UUID, never a slug or path. The API
  resolves them at read time to `{ type, id, slug, title }`; a renamed slug
  does not break menus.
- Deleting a record referenced by a menu item is rejected while the
  reference exists (consistent with the relation rule).
- Depth is unbounded structurally; a per-menu `max_depth` (default 3) is
  enforced at write time to keep admin UX and consumer templates sane.

## Consequences

- Localisation, validation, versioning and auth come from the engine;
  menus add no parallel machinery.
- API: `GET /api/v1/menus/{key}` returns the resolved tree for the
  requested locale, with fallback chains applied to labels.
- The admin needs a tree editor with drag-and-drop ordering — added to
  admin scope.
- Rejected: Bolt-style `menus.yaml` for items (two sources of truth,
  editor-hostile, slug fragility); Grav-style derivation from a page tree
  (no page tree exists in headless).
