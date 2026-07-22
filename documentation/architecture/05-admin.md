# Admin

The admin panel is a thin client of the public API (ADR 0002):
server-rendered, no SPA framework. "No SPA" does not mean "no JavaScript" —
dynamic field types require client-side interactivity.

## Stack

- **Templates**: `askama` (compile-time checked, no runtime template
  engine cost).
- **Server round-trips**: `htmx` for partial updates — list filtering,
  pagination, submission inbox, saving without full page loads.
- **Local interactive state**: `Alpine.js` for components whose state is
  client-local until submit:
  - block editor (add / remove / reorder blocks, per-block forms),
  - repeater (add / remove / reorder items),
  - focal point picker (click/drag on the image, writes `focal_point`),
  - locale switcher showing translated vs inherited fields (ADR 0013).
- **Vanilla JS** for anything smaller. No build step: `htmx` and `Alpine`
  are vendored static assets.

The boundary rule: Alpine owns *form state before submit*; htmx owns
*server communication*; the server owns *everything else*. When a feature
needs state shared across round-trips, it moves to the server, not into
more client code.

## Data flow

Admin handlers (session-authenticated) call the API layer in-process —
the same handlers external consumers hit over HTTP. There is no second
data path; admin-only endpoints (submission inbox, file streaming per
ADR 0014) are explicitly marked and excluded from the public OpenAPI
document.

## Known hard parts

- **Block editor**: block list state lives in Alpine; on submit the whole
  block list is serialised into the record payload and validated
  server-side like any API write. Server re-renders field-level errors
  per block index.
- **Menu tree editor** (ADR 0011): drag-and-drop via Alpine + SortableJS,
  persisted as `parent`/`sortorder` writes through the API.
- **Revision diff** (ADR 0009): computed server-side, rendered statically;
  no client complexity.
