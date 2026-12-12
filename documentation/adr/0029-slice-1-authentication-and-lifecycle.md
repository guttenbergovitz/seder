# ADR 0029: Slice 1 authentication and lifecycle bootstrap

- **Status:** Accepted
- **Date:** 2026-12-12

## Context

The first editorial workflow needs a usable administrator login and explicit
draft, preview and publication behaviour before Seder has a user-management
interface. ADR 0017 defines the eventual users, roles and API token model. The
first slice must keep write paths protected while avoiding an open
registration flow or hard-coded credentials.

Existing records also need a safe transition into publication-aware storage.
The first slice must preserve their current public visibility and must not
silently replace a published snapshot when an editor saves a draft.

## Options considered

### Persisted users and complete role-based tokens

- Benefits: follows the full ADR 0017 model and supports multiple editors.
- Costs and risks: requires user-management and token-issuance workflows
  before the first single-administrator editorial scenario can run.

### One environment-configured bootstrap administrator

- Benefits: supports a self-hosted first run without registration or seeded
  default passwords; keeps credential setup explicit.
- Costs and risks: one administrator only; changing credentials requires a
  restart; sessions and the configured API token are not managed in the UI.

### Unauthenticated editing

- Benefits: no setup.
- Costs and risks: exposes content mutation and preview to untrusted clients;
  rejected.

## Decision

For Slice 1, configure the administrator with ADMIN_USERNAME and
ADMIN_PASSWORD. Both must be set together. The password is hashed with
Argon2id at startup and is not stored in plaintext. If neither is configured,
admin login is disabled. There is no default account and no registration
route.

Successful login creates a cryptographically random opaque session held in
process memory for at most seven days. The cookie is HttpOnly and SameSite
Strict; Secure is enabled by default and can be disabled explicitly for local
plain-HTTP development. Every admin mutation checks a session-bound CSRF
token. Restarting Seder expires active sessions.

GraphQL reads expose only published snapshots. GraphQL content mutations
require Authorization: Bearer <GRAPHQL_ADMIN_TOKEN>; when that secret is
unset or empty, GraphQL mutations are disabled. The token is an
operator-managed shared API credential for this slice, not a user-issued JWT.
GraphQL create and update keep their existing immediate-publication behaviour
by default; callers can pass publish: false to save a draft. The admin
workflow always saves drafts and requires a separate publish action.

Each successful content save creates a JSON revision. A record's
published_revision pointer selects the public snapshot. Editing a draft does
not move the pointer. Publishing moves it to the latest revision;
unpublishing clears it. Existing records are snapshotted and treated as
published once during the storage migration.

The bootstrap policy supplements ADR 0017 for this first workflow. It does
not remove the target for persisted users, role-based permissions, JWT
issuance, or token revocation.

## Consequences

- Public rendered routes and anonymous GraphQL reads share the same
  publication pointer.
- Admin preview reads the latest draft and is protected by the administrator
  session.
- Rich text is escaped by the template engine; trusted HTML has no bypass.
- Session revocation across process restarts is automatic because sessions
  are in memory.
- This slice does not include user management, multiple roles, persistent
  sessions, login rate limiting, audit events, scheduled publication,
  revision restoration, or revision retention.
- Existing records remain public after migration. New admin-created records
  remain private until published.

## Implementation evidence

The API router integration test covers unauthenticated admin denial, login,
CSRF rejection, draft preview, public invisibility before publication,
publication, GraphQL visibility parity, HTML escaping, and public visibility
after reopening the SQLite database. PostgreSQL uses the same repository
contract but requires a configured database for execution evidence.
