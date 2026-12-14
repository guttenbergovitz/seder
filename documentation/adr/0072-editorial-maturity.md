# ADR 0072: Editorial maturity — revision restore, optimistic concurrency, collection permissions and audit events

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

Seder already stores full revision snapshots in `record_revisions` (ADR 0009),
runs durable scheduled publications (ADR 0047), and enforces global user roles
(`admin`, `editor`, `viewer`) across persisted accounts and API tokens
(ADR 0066). To reach editorial maturity (`seder-aze.9`), teams also need:

1. **Revision history and non-destructive restore** from the admin editor and
   REST API.
2. **Optimistic concurrency control** so concurrent saves do not silently
   overwrite another editor's changes.
3. **Per-content-type permission overrides** so a workspace can, for example,
   allow editors to draft a collection while restricting publication or deletion
   to administrators.
4. **An append-only audit log** recording who created, updated, published,
   unpublished, restored, or deleted content and managed accounts.

## Decision

### 1. Revision history and restore

- `Repository::list_revisions(record_id)` returns stored revisions in reverse
  chronological order (`revision DESC`).
- Restoring revision `N` validates the historical snapshot against the current
  schema, references, and slug uniqueness, then writes a **new** revision
  (`revision + 1`) holding that snapshot. History is never rewritten (ADR 0009).
- Exposed via REST (`GET /api/v1/content/{type}/{id}/revisions`,
  `POST /api/v1/content/{type}/{id}/revisions/{revision}/restore`) and in the
  admin record editor (`POST /admin/records/{id}/revisions/{revision}/restore`).

### 2. Optimistic concurrency

- Updates accept an optional `expected_revision: Option<i64>`.
- Inside the storage transaction, when `expected_revision` is present and does
  not match the current `records.revision`, the write fails with
  `RevisionConflict` (HTTP `409 Conflict`).
- The admin editor submits `expected_revision` as a hidden form field and
  surfaces a clear conflict alert on `409`.
- REST reads return `ETag: "<revision>"` and `PUT /api/v1/content/{type}/{id}`
  accepts either `If-Match: "<revision>"` or `expected_revision` in the JSON
  payload.

### 3. Per-content-type permissions

- Any collection, singleton, taxonomy, or component type may declare an
  optional `permissions` block in YAML mapping actions (`create`, `read`,
  `update`, `delete`, `publish`) to allowed roles (`admin`, `editor`, `viewer`):

```yaml
collections:
  press_releases:
    name: Press releases
    singular_name: Press release
    permissions:
      publish: [admin]
      delete: [admin]
```

- When an action is omitted from `permissions`, the global role policy
  (ADR 0017) applies. `admin` always retains access unless explicitly
  restricted; `validate_registry` rejects unknown role names.

### 4. Persisted audit events

- A new `audit_events` table in SQLite and PostgreSQL records:
  `(id, timestamp, actor_id, actor_username, action, resource_type, resource_id, details_json)`.
- Editorial and administrative mutations append an audit event best-effort
  after the primary mutation succeeds.
- Administrators can inspect recent audit events at `/admin/settings/audit`
  and via `GET /api/v1/audit` (Admin role required).

## Consequences

- Concurrent edits fail fast with `409 Conflict` instead of silently clobbering
  drafts.
- Historical snapshots can be audited and restored without mutating prior
  revisions.
- Workspaces can tighten or relax per-collection role rules declaratively in
  schema YAML without custom code.
- Audit events are stored locally in the same SQLite or PostgreSQL database
  with zero external dependencies.
