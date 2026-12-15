# 78. Custom roles, record-level conditions, and field-level permissions

- Status: accepted
- Date: 2026-12-15
- Amends: ADR 0017 (authentication), ADR 0066 (persistent admin identities), ADR 0072 (editorial maturity)

## Context

Seder currently supports three fixed roles (`admin`, `editor`, `viewer`) defined
as a closed enum in `crates/storage/src/auth.rs`, with optional per-content-type
action lists in `contenttypes.yaml` (`permissions: { create, read, update, delete, publish }`).

Real editorial teams routinely need finer-grained operational access control
without deploying code or editing YAML:

- Custom roles such as `copywriter`, `seo_manager`, or `reviewer`.
- Record-level ownership conditions (`own` vs `all` vs `none`) so contributors
  can draft, edit, or delete only their own records while editors manage all.
- Field-level access control (`editable`, `readonly`, `hidden`) so sensitive or
  structural fields (internal notes, pricing, slugs, editorial flags) can be
  hidden or locked per role across every surface.

Because user accounts, sessions, personal API tokens (ADR 0066), and agent
access policy (ADR 0077) are already persisted in SQLite and PostgreSQL and
managed in the admin UI, custom roles and their permission rules belong in the
same operational persistence layer.

## Decision

1. **Persisted custom roles and role permissions (SQLite & PostgreSQL):**
   - Add a `roles` table (`slug PRIMARY KEY`, `name`, `description`, `is_system`,
     `is_admin`, `created_at`, `updated_at`) seeded idempotently with the three
     built-in system roles: `admin` (`is_system = true`, `is_admin = true`),
     `editor` (`is_system = true`), and `viewer` (`is_system = true`).
   - Add a `role_permissions` table (`role_slug`, `record_type`, `create_scope`,
     `read_scope`, `update_scope`, `delete_scope`, `publish_scope`,
     `field_rules` JSON, `PRIMARY KEY (role_slug, record_type)`).
   - Add an optional `created_by TEXT` column on `records` (populated from the
     authenticated actor's `user_id` on record creation) to evaluate `own`
     record-level conditions.
   - Extend `Role` in `crates/storage/src/auth.rs` from a closed 3-variant enum
     into a validated role slug (supporting `admin`, `editor`, `viewer`, and any
     persisted custom role slug) while preserving backward-compatible helper
     constructors (`Role::admin()`, `Role::editor()`, `Role::viewer()`) and
     superuser guarantees (`is_admin()`).

2. **Permission evaluation model (`AccessScope` and `FieldAccess`):**
   - `AccessScope`: `None` | `Own` | `All`.
   - `FieldAccess`: `Editable` (default) | `ReadOnly` | `Hidden`.
   - `admin` (or any role with `is_admin = true`) always evaluates to `All` for
     every action and `Editable` for every field, and cannot be locked out or
     deleted.
   - For non-admin roles:
     - When a `role_permissions` row exists for `(role_slug, record_type)`, its
       explicit action scopes and `field_rules` apply.
     - Otherwise, built-in `editor` and `viewer` fall back to existing
       `contenttypes.yaml` per-type `permissions` overrides and ADR 0017 global
       defaults (`All` / `None`, all fields `Editable`).
     - Custom roles without an explicit row for a `record_type` default to
       deny-by-default (`None` for all actions) — safe and predictable.

3. **Consistent enforcement across all surfaces:**
   - **Record-level conditions (`own`):**
     - `read = own`: listing records filters to `created_by == actor.user_id`;
       reading a record owned by another actor returns `403 Forbidden`.
     - `update / delete / publish = own`: mutating a record where
       `created_by != actor.user_id` returns `403 Forbidden`.
     - `create = own` is equivalent to allowed creation (the created record is
       stamped with `created_by = actor.user_id`).
   - **Field-level access control:**
     - `hidden`: stripped from REST, GraphQL, and MCP read payloads and omitted
       from the Admin editor form.
     - `readonly`: included in read payloads and rendered read-only in the Admin
       editor. On Admin form save, the existing stored value is preserved. On
       REST, GraphQL, and MCP writes, attempting to set or change a `readonly`
       or `hidden` field is rejected with `403 Forbidden`.

4. **Admin UI (`Settings → Roles & permissions`):**
   - Add `/admin/settings/roles` built with shared Seder UI primitives
     (`ui::stat_grid`, `.ui-table`, `ui::drawer`, `ui::notice`, `ui::badge`):
     - Overview table of system and custom roles with user counts and an
       `Add role` slide-over drawer.
     - Per-role permission matrix (`/admin/settings/roles/{slug}`) allowing
       administrators to configure each content type's action scopes
       (`All`, `Own records`, `No access`) and per-field access (`Editable`,
       `Read-only`, `Hidden`).
   - Update **Settings → Users & access** (`/admin/settings/users`) so users can
     be assigned any system or custom role.

## Consequences

- Teams can model arbitrary editorial roles with per-collection ownership rules
  and per-field visibility/editability directly from the admin panel.
- Existing `admin`, `editor`, and `viewer` installations migrate automatically
  with zero breaking changes.
- Enforcing field and ownership policies in `crates/application` guarantees that
  Admin, REST, GraphQL, and MCP cannot drift out of sync.
- Keeping `is_admin` superuser protection prevents accidental self-lockout.
