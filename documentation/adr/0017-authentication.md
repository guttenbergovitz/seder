# 17. Authentication and authorisation

- Status: accepted
- Date: 2026-07-22

## Context

The admin panel needs session-based authentication (browser cookies). External
API consumers need stateless authentication (bearer tokens). Both need role-based
authorisation to restrict access to content types and operations.

## Decision

Two authentication mechanisms:

- **Admin panel:** HTTP-only session cookies with CSRF protection
- **API consumers:** Bearer tokens (JWT format)

Coarse role-based authorisation: roles grant permissions per content type and
action verb (create, read, update, delete, publish).

## Rationale

- Session cookies prevent XSS token theft (`HttpOnly`, `SameSite=Strict`).
- JWTs are stateless, suitable for API clients and server-to-server integration.
- Role-based permissions cover the common case (editors can publish articles,
  viewers cannot). Per-record ACLs deferred until demanded.

## Implementation

### Session cookies (admin panel)

- Login: `POST /admin/login` with username + password
- Creates session, stores in server memory or Redis
- Cookie lifespan: configurable, default 7 days
- CSRF token in hidden form field, validated on mutations

### JWT tokens (API consumers)

- Obtain: mutation `authenticate(username, password)` returns JWT
- Include in requests: `Authorization: Bearer <token>`
- Payload structure:
  ```json
  {
    "sub": "user-uuid",
    "role": "editor",
    "exp": 1234567890
  }
  ```
- Signature: HMAC-SHA256 with secret from `JWT_SECRET` environment variable
- Expiry: configurable, default 24 hours

### API keys (optional long-lived tokens)

- Alternative to short-lived JWTs for server-to-server integrations
- Created via admin panel, stored hashed
- Revocable without invalidating all tokens
- Same format as JWT in `Authorization` header

### Permission model

Configuration in main config file (not `contenttypes.yaml`):

```yaml
auth:
  session_lifetime: 7d
  jwt_secret: ${JWT_SECRET}
  jwt_expiry: 24h

permissions:
  - role: viewer
    types: "*"
    actions: [read]

  - role: editor
    types: [article, page, media]
    actions: [create, read, update, publish]

  - role: admin
    types: "*"
    actions: "*"
```

Actions:
- `create` — create new records
- `read` — query published and draft records
- `update` — modify existing records
- `delete` — soft-delete records
- `publish` — publish drafts

## Consequences

- Authentication is mandatory; no anonymous access to admin or API.
- Users managed in database (`users` table with hashed passwords).
- Password hashing: Argon2id (OWASP recommendation).
- Error responses: 401 Unauthorized (missing/invalid token), 403 Forbidden
  (valid token, insufficient role). RFC 9457 problem detail format.
- User management UI in admin panel: list, create, edit roles, revoke API keys.
- No per-record permissions (cannot restrict "editor can modify article A but
  not article B"). Type-level granularity only.
- No OAuth/SAML/LDAP integration in v1. Add later if enterprise deployments
  demand it.
