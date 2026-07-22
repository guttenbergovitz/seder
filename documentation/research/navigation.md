# Findings: navigation and menus

Scope: how reviewed systems model site navigation, for a headless menu
feature. Verified against sources where available.

## Bolt

Verified: `config/bolt/menu.yaml`, `src/Configuration/Parser/MenuParser.php`.

- Menus are **code-defined YAML**: named menus (`main`, `multi-level`),
  items with `label`, `link`, `class`, `title`, and `submenu` — unlimited
  nesting.
- Labels are **inline-localised**: `label: { en: About, nl: Over }`.
- Links are **paths, not references**: `page/2`, `entry/39`, listing paths
  (`pages/`), or external URLs. Renaming a slug silently breaks the menu —
  the weakest point of the design.
- Editor-unfriendly: changing a menu means editing a file and deploying.
  Acceptable for developer-run sites, not for editorial teams.

## Drupal

Verified: `core/modules/menu_link_content/src/Entity/MenuLinkContent.php`
(`translatable: TRUE`), `menu_ui`, `link` module.

- Menu links are **content entities**: fieldable, translatable, per-menu
  grouping, UI-managed via menu_ui. Menus themselves are config entities.
- Links use the `link` field type: internal (route/entity reference,
  resolved at render) or external URL — one field, both cases.
- Menu links are records in the same sense as our unified engine: they get
  translation and (via contrib) revisions for free.

## Grav

Verified: `system/blueprints/pages/default.yaml` (`ordering`, `visible`,
`routable`).

- **No menu concept at all**: navigation is derived from the page tree.
  Ordering, visibility and routability are page properties. Elegant in a
  page-centric system; inapplicable to headless, where the CMS owns no
  routing.

## Wagtail, Payload, Directus

- Wagtail: no menu builder in core (`wagtailmenus` is third-party); the
  page tree is the default answer, with snippets/settings for overrides.
- Payload: no core menus; the community pattern is a **global** with an
  array field of links (label + relationship or URL).
- Directus: no core menus; the pattern is a `menus` collection with a
  self-relation for nesting.

The pattern across the API-first three is identical: **menus are modelled
as ordinary content** — records with a self-relation and a link payload —
because editors must manage them without deployments.

## Convergent findings

1. **Menus are editorial content, not code.** The three headless systems
   converge on records; only the file-based/rendered systems (Bolt, Grav)
   keep menus in config or derive them from pages.
2. **Links must be references, not paths.** Bolt's slug-based links break on
   rename; Drupal's entity references survive it. A link is either a
   relation to a record (any kind: collection item, taxonomy term,
   singleton) or an external URL.
3. **Nesting is a self-relation with ordering** — structurally identical to
   hierarchical taxonomy (parent + sort order).
4. **Labels are localised** in every system that has localisation (Bolt
   inline, Drupal per-field, ours per ADR 0008).

## Implications for this project

- Menus as a built-in feature on the unified record engine: a menu groups
  items; items carry `label` (localised), `link` (relation or external
  URL), `parent` and `sortorder`. Localisation, validation and the API come
  from the engine; no parallel machinery.
- API: `GET /api/v1/menus/{key}` returns the resolved tree — labels in the
  requested locale, internal links resolved to record id + type + slug +
  title, external links as URLs.
- `menus.yaml` is not adopted: two sources of truth for the same structure
  is worse than either alone. Code-defined menu *keys* (which menus exist)
  remain configuration; their *items* are records.
