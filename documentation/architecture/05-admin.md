# Admin

**Status:** Slice 1 admin routes are implemented in the API crate. The
capability assessment records verified behaviour and remaining limits.

## Current Slice 1 implementation

Axum serves login, a registry-driven collection list, record forms, draft
preview and publish actions. Handlers call the shared application service
directly. The session cookie is HttpOnly and SameSite Strict; state is held
in process memory, mutations require a session CSRF token, and the Secure
cookie flag defaults on. Administrator setup uses ADMIN_USERNAME and
ADMIN_PASSWORD; no default account or registration page exists.

The admin uses a shared server-rendered layout with embedded CSS, JavaScript,
fonts and SVG assets. Its light and dark colour schemes use the
Guttenbergovitz palette; the theme toggle stores an explicit preference in
browser local storage and otherwise follows the operating system. DM Serif
Text, DM Sans and DM Mono are self-hosted under their OFL licences. Icons are
inline Lucide SVGs, and no runtime CDN or frontend framework is required. The
[design system](../design-system/README.md) records the visual principles,
semantic tokens, responsive composition and component rules; clearly labelled
target rules are not yet implementation claims.

The standalone development catalogue at `/design-system` uses the same
renderers, styles and browser behaviour for its examples. It has no admin
session or record dependency. Seder registers its route only when
`ENABLE_COMPONENT_CATALOGUE=1`. See [ADR
0034](../adr/0034-development-component-catalogue.md) for availability and
[ADR 0035](../adr/0035-shared-admin-ui-primitives.md) for the shared UI boundary.

MiniJinja renders the public route from a prefetched record using HTML
autoescaping. Template files are read from disk on each render, which permits
manual reloads without a Cargo build. Rich text remains escaped.

The forms support text, textarea, rich text, select, integer, boolean, set, relation,
repeatable collection, typed block, slug, date, datetime, number, email and URL fields. Collection
entries have add, remove and move controls. A slug with a source receives a
live suggestion until manually edited, and the server generates it when the
input is left blank. Its Generate button replaces an edited slug with one
derived from the current source value. Date, UTC datetime and number fields use native input
controls. The editor uses text inputs when a native control would clear a
submitted value or discard datetime precision. Email and URL inputs use
keyboard hints and keep the submitted text on a server validation error.
Multiple selects show labelled checkboxes and controls to change the order
saved with the document.
Typed blocks use the shared ordered editor. Choose a variant when adding a
block. Each entry renders that variant's fields and keeps its discriminator
and data together during a move.
Component types have their own editorial lists. A reference variant in a
host block uses the record picker for its configured type. Draft preview
resolves current component drafts, and public templates resolve only
published snapshots.
Relation fields in records, collections and blocks use labelled inputs with
record suggestions from the configured type. The authenticated editor can
show drafts and accepts explicit IDs. Multiple relations use the shared
ordered editor. The server reports invalid entries by index and returns the
submitted IDs in their original order.
Richer field kinds, singletons,
taxonomy editing, field help text,
media selection, revision history, concurrent edit detection, user roles and
audit history remain future work.

Relation fields and component block references use a combobox that
searches drafts of the target type by label through
`GET /admin/{type}/options`
([ADR 0042](../adr/0042-record-labels-and-reference-pickers.md)). The
selected record shows its label with Open and Clear controls; multiple
relations hide records already chosen. Without JavaScript the field is an ID
input with a datalist of the first 100 drafts.

The Publishing panel follows [ADR 0043](../adr/0043-system-publication-metadata.md).
It shows Draft, Published or Changed with first and latest publication
times, and offers Publish now or Publish changes, Save draft, Discard
changes and Unpublish as the status allows. Publish submits the editor form
with `__intent=publish`, so unsaved changes are saved and validated before
publication; if publication then fails, the draft stays saved and the
editor explains why. Discard changes and Unpublish confirm in a dialog and
post to `/admin/records/{id}/discard` and `/admin/records/{id}/unpublish`.
Once the form changes, the panel shows Unsaved changes and the browser
warns before leaving. Ctrl or Cmd+S saves and Ctrl or Cmd+Enter publishes.
Redirects carry a `notice` query that the page shows briefly and removes.
The record list shows each record's status.

The editor's API response dialog shows the saved draft in the shape GraphQL
`getDocument` returns after publishing, with the query, a foldable
syntax-coloured tree, expand and collapse controls and a Copy JSON action.
The tree is server-rendered `<details>` markup, so folding works without
JavaScript. Unsaved form changes are not included.

Rich text fields use a Tiptap editor limited to the node and mark set in
[ADR 0041](../adr/0041-text-only-rich-text.md). The toolbar offers a text
style list, bold, italic, links, lists, quotations, moving the current block
up or down (also Alt+Up and Alt+Down) and undo. The editor writes the JSON
document to a hidden textarea, which remains the editable fallback without
JavaScript. The bundle `crates/api/src/admin/assets/richtext.js` is
committed. Rebuild it with `task admin-assets` after changing
`crates/api/frontend/`; `npm run check` there reports a stale bundle. Bump
the `?v=` query on the asset URL when a shipped asset changes, because admin
assets are cached for an hour.

## Future admin work

- **Templates**: `askama` (compile-time checked, no runtime template
  engine cost).
- **Server round-trips**: `htmx` for partial updates — list filtering,
  pagination, submission inbox, saving without full page loads.
- **Local interactive state**: `Alpine.js` for components whose state is
  client-local until submit:
  - block editor (add / remove / reorder blocks, per-block forms),
  - focal point picker (click/drag on the image, writes `focal_point`),
  - locale switcher showing translated vs inherited fields (ADR 0013).
- **Vanilla JS** for anything smaller. No build step: `htmx` and `Alpine`
  are vendored static assets.

The boundary rule: Alpine owns *form state before submit*; htmx owns
*server communication*; the server owns *everything else*. When a feature
needs state shared across round-trips, it moves to the server, not into
more client code.

## Data flow

Admin handlers call the application service in-process. GraphQL remains the
external content API; it is not called over local HTTP by the admin.

## Known hard parts

- **Block editor**: block list state lives in Alpine; on submit the whole
  block list is serialised into the record payload and validated
  server-side like any API write. Server re-renders field-level errors
  per block index.
- **Menu tree editor** (ADR 0011): drag-and-drop via Alpine + SortableJS,
  persisted as `parent`/`sortorder` writes through the API.
- **Revision diff** (ADR 0009): computed server-side, rendered statically;
  no client complexity.
