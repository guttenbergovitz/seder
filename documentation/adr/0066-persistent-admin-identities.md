# ADR 0066: Persisted admin identities and role authorisation

- **Status:** Proposed
- **Date:** 2026-12-14

## Context

ADR 0017 defines individual users, role-based permissions by content type and
action, and bearer credentials for API clients. ADR 0029 deliberately deferred
that model for the first editorial workflow: one administrator is configured
with `ADMIN_USERNAME` and `ADMIN_PASSWORD`, and sessions live in process
memory. This is suitable for a single operator, but it does not identify which
editor made a change, support different editorial permissions, or survive
multiple API instances and restarts.

REST content delivery is tracked in Beads issue `seder-aze.31`. Its
authorisation contract should use the same user and permission model as the
admin rather than introduce another shared credential.

## Options considered

### Keep the bootstrap administrator and shared API secret

- Benefits: no identity schema or account lifecycle to maintain.
- Costs and risks: editors remain indistinguishable, access cannot be revoked
  per person, and roles cannot be enforced consistently across transports.

### Persist user identities and use the accepted role model

- Benefits: supports multiple editors, revocation and type/action checks; gives
  REST and GraphQL a common identity and authorisation foundation.
- Costs and risks: requires database migrations for both supported databases,
  account management and an explicit bootstrap and recovery path.

## Decision

Proposed: implement the persisted identity model already described by ADR
0017, without changing its role or permission semantics.

- Store users and revocable sessions in the shared project database. Store
  Argon2id password hashes, never plaintext passwords. Persist only a digest
  of each opaque session token; retain the session expiry and CSRF protection.
- On an empty user store, provision the first administrator from the existing
  `ADMIN_USERNAME` and `ADMIN_PASSWORD` settings. Do not provide a default
  account or public registration. Once a user exists, these settings must not
  act as a parallel login or silently overwrite account credentials.
- Let an administrator create, update and deactivate individual accounts,
  assign supported roles and reset another user's password. Prevent disabling
  or demoting the last active administrator. Provide an explicit operator
  recovery path if all administrator credentials are lost.
- Enforce ADR 0017's type/action permissions on authenticated admin and API
  operations. Bearer credentials identify a user and use the same permission
  evaluator; do not add a separate shared-secret bypass for new API routes.
- Do not add per-record ACLs, public registration, external identity
  providers, or an audit-log subsystem in this increment. Audit history stays
  in the separate editorial-maturity work.

Implementation is tracked by Beads issue `seder-aze.42`. REST content API
delivery (`seder-aze.31`) depends on that work. This proposal must be accepted
before implementation begins.

## Consequences

- SQLite and PostgreSQL need equivalent user and session migrations and
  lifecycle tests.
- Existing deployments can bootstrap their first persisted administrator
  from the same environment variables they use today; later credential
  changes happen through account management or the explicit recovery path.
- Admin and API routes can attribute authenticated requests to individual
  identities. Audit event storage and review remain separate work.
- REST can define public published reads and authenticated access against an
  established identity model instead of inventing an additional credential.
- Password reset, last-administrator protection and operator recovery become
  part of the security and deployment contract.
