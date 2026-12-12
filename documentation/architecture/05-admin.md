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

MiniJinja renders the public route from a prefetched record using HTML
autoescaping. Template files are read from disk on each render, which permits
manual reloads without a Cargo build. Rich text remains escaped.

The initial forms support the existing text, integer, boolean, set and
relation field definitions. Forms preserve submitted values after validation
errors. Singletons, taxonomy editing, field help text, media selection,
revision history, concurrent edit detection, user roles and audit history are
not part of this slice.

## Future admin work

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
