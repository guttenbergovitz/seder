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

Registry-driven navigation has collapsible groups and retains their state
in browser storage. The current item's group opens automatically. On narrow
screens the entire navigation can also be collapsed.

Settings links to each configured singleton for direct editing and has an
authenticated content schema page. The opt-in development
editor validates the configured YAML against stored content and uses the
existing session CSRF token for form actions. A compatible change replaces
the admin registry, application service and GraphQL schema together, between
content requests and scheduled publication runs. See
[ADR 0063](../adr/0063-development-schema-editor.md). Imported schema files
can be selected individually and are validated as one model under
[ADR 0064](../adr/0064-modular-schema-files.md).

MiniJinja renders the public route from a prefetched record using HTML
autoescaping. Template files are read from disk on each render, which permits
manual reloads without a Cargo build. Rich text remains escaped.

The forms support text, textarea, rich text, menu, select, integer, boolean, set, relation,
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
The Vocabularies group lists types declared under `taxonomies`. Terms use
the same custom-field forms, drafts, publishing controls and reference
pickers as collection records. A vocabulary configured with `hierarchical:
true` shows an optional parent picker. Flat vocabularies use their configured
fields. Effective parent changes use the transactional graph check in
[ADR 0060](../adr/0060-optional-vocabulary-hierarchy.md). Singletons, revision history, concurrent edit
detection, user roles and audit history remain future work.
A type's `taxonomies` list supplies assignment fields under Classification.
Editors add, reorder and remove terms through the existing relation picker.
An explicitly declared matching field supplies its own cardinality and
editor presentation ([ADR 0061](../adr/0061-taxonomy-assignments-as-relations.md)).
Relations with a configured filter only suggest eligible targets. The native
ID input uses a filtered datalist, and the combobox sends the same filter to
the admin search. Server writes independently enforce the declared rules
([ADR 0062](../adr/0062-filtered-record-choices.md)).

Relation fields and component block references use a combobox that
searches drafts of the target type by label through
`GET /admin/{type}/options`
([ADR 0042](../adr/0042-record-labels-and-reference-pickers.md)). The
selected record shows its label with Open, Edit and Clear controls, and
non-media pickers offer a New action that opens a slide-over drawer
(`/admin/{type}/drawer/new` and `/admin/records/{id}/drawer/edit`) so
editors can create or quick-edit related records, vocabulary terms and
reusable components without leaving the host form
([ADR 0068](../adr/0068-inline-related-record-editing.md)). Media pickers
and the rich-text image panel share an inline upload and library drawer
backed by JSON upload responses on `POST /admin/media/upload`
([ADR 0067](../adr/0067-inline-media-upload-and-picker.md)). Multiple
relations hide records already chosen. Without JavaScript the field is an ID
input with a datalist of the first 100 drafts.

Top-level field placement follows
[ADR 0044](../adr/0044-field-placement-and-derived-defaults.md). A single form
submits fields in all tabs and the Details section beneath Publishing.
The editor reveals the tab containing the first invalid field. Without
JavaScript it displays each group under its heading. Lifecycle confirmations
submit separate forms outside the record editor. For fields with a read-time
fallback, the form keeps the stored override as its editable value. Empty
text controls show the effective value as a placeholder. Other controls use
a hint, and a cleared override restores inheritance on the next save.

The SEO preset uses the same editor form and opens the SEO tab on a
validation error. Its search preview updates through an authenticated
read-only calculation over the form values, including unsaved edits. The
default theme, draft API preview and public API resolve SEO through the
same schema rules. The canonical fallback uses the public route rather
than the request host.

The Library section lists the built-in Media type with thumbnails. Choosing
a file in Upload file posts it to `/admin/media/upload`; rejected files
return to the list with the reason. An upload from an image picker (`kind=image`)
that is not an image is refused before anything is stored, so it leaves no record
and no original. The media editor shows the file, its
facts and public URL above the form, and a click on an image sets
`focal_x` and `focal_y`. Upload-only fields are not editable
([ADR 0049](../adr/0049-media-uploads-and-original-delivery.md)). `file` and `image` fields
use the record picker with media thumbnails; image fields list images only
and lists keep their order ([ADR 0050](../adr/0050-file-and-image-fields.md)). The rich text
Image tool searches library images and inserts or updates an image with
its own alternative text and caption
([ADR 0051](../adr/0051-images-in-rich-text.md)). Library thumbnails
use the `thumb` preset when it is configured.

The Publishing panel follows [ADR 0043](../adr/0043-system-publication-metadata.md).
It shows the saved publication state alongside a separate unsaved-changes
indicator. Publication times appear beneath the write actions. Publish uses
`__intent=publish` and applies the revision saved by that submission. If
validation fails, the editor retains the submitted values. If another write
replaces that revision before publication, the editor reports a conflict.
Save draft is the default form submission. Manage publication contains the
confirmed actions whose routes are `/admin/records/{id}/discard` and
`/admin/records/{id}/unpublish`. The browser warns before leaving with
unsaved edits. Ctrl or Cmd+S saves and Ctrl or Cmd+Enter publishes.
Redirects carry a `notice` query which the editor turns into inline feedback.

Schedule publication opens a dialog for UTC publish and expiry times and
posts to `/admin/records/{id}/schedule` with the draft revision and schedule
version shown, so a stale form is rejected. The schedule pins that saved
revision; later drafts leave it unchanged. Publish now asks before
cancelling an active schedule. The panel and record list show Scheduled or
Schedule failed, with the failure message in the panel.

Preview opens one dialog for the last saved draft. It shows a foldable,
syntax-coloured GraphQL response with the matching query and a Copy JSON
action. Open draft page opens the themed preview in a new tab, leaving the
form and its unsaved values in place. Both views use saved content.

Rich text fields use a Tiptap editor limited to the node and mark set in
[ADR 0041](../adr/0041-text-only-rich-text.md). The toolbar offers a text
style list, bold, italic, links, lists, quotations, library images, tables, moving the current block
up or down (also Alt+Up and Alt+Down) and undo. Inside a table a bar adds
and deletes rows and columns, toggles the header row and column, edits the
caption, merges selected cells, splits a merged cell and deletes the table.
Cells are selected by dragging or with Shift and the arrow keys; Tab moves
between cells. Column resizing is not offered
([ADR 0053](../adr/0053-tables-in-rich-text-and-the-table-field.md)).
`table` fields use the same editor on a single table: the toolbar keeps
only the formatting the field's `cells` allow, header cells follow the
field's `header` option, adding rows and columns stops at the field's
limits, and the caption input appears only with `caption: true`.

Field labels come from `admin.label` or the schema key. The shared field
renderer links `admin.help` and field-specific server validation to the
control or group. Collection rows retain their values and order on
validation failure. In the wide collection grid, help stays available to
assistive technology and errors remain visible. Hidden fields are not
rendered, read-only fields show their value as text, and saving keeps the
stored value of both ([ADR 0054](../adr/0054-field-labels-help-and-editor-visibility.md)).

The rich text toolbar's embed button opens a panel for a video, X or
Bluesky post, or Google Maps or OpenStreetMap link. `/admin/embed-lookup`
adds oEmbed metadata for videos and posts and parses map links without a
request; the editor shows a card, not the provider's player.

A rich text field with `records` also has a record button. Its panel searches
the accepted types through `/admin/{type}/options` and places a card that
stores the type and ID. The page embeds the label, thumbnail and publication
state of the cards already in the document, limited to what the user may read
([ADR 0103](../adr/0103-record-cards-in-rich-text.md)).

Video fields replace their JSON textarea with a link input. Pasting a
YouTube, Vimeo or Dailymotion link calls `/admin/video-lookup`, which reads
the provider's oEmbed endpoint (5 seconds, 64 KB, no redirects) and returns
the title, author and thumbnail for a preview card and a caption input. If
the provider does not answer, the link is kept without metadata. Without
JavaScript the textarea accepts a link or the stored JSON
([ADR 0056](../adr/0056-video-field-and-rich-text-embeds.md)).

Collections with `admin: {display: table}` render the same items and form
names as grid rows under a visual header. Each cell keeps its label for
assistive technology, and below 560 pixels of editor width the rows return
to the card layout. Without JavaScript existing rows stay editable, as in
the card editor. The editor writes the JSON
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
- **Menu tree editor** (ADR 0104): the whole tree is one field value in a
  textarea, saved with the record's form. `admin.js` shows it as a tree with a
  form for the selected item and reuses the record picker. Without scripts, or
  for a value that is not a menu, the textarea with JSON stays. After a refused
  save the editor selects the first item named in the errors.
- **Revision diff** (ADR 0009): computed server-side, rendered statically;
  no client complexity.
