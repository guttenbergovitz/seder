# API authentication and authorisation — reference

Status: Slice 1 bootstrap authentication is implemented. Full persisted users,
roles and JWT issuance from ADR 0017 remain planned.

Current decision: ADR 0029 (Slice 1 authentication and lifecycle bootstrap).

## Implemented Slice 1 behaviour

- Set ADMIN_USERNAME and ADMIN_PASSWORD together to enable the single
  administrator login. No default credentials or registration route exist.
  Setting neither disables admin login; setting only one prevents startup.
- The password is hashed with Argon2id at startup and held as a PHC hash in
  process memory. Changing it requires restarting Seder.
- Login uses an opaque random session stored in process memory for at most
  seven days. The cookie is HttpOnly, SameSite Strict and Secure by default.
  Set COOKIE_SECURE=0 only for local plain-HTTP development. Restarting Seder
  invalidates sessions.
- Admin POST routes require a session-bound CSRF token.
- Set GRAPHQL_ADMIN_TOKEN to enable GraphQL mutations. Requests must include
  Authorization: Bearer followed by that configured token. When unset or
  empty, GraphQL mutations are disabled. The token is a shared operator
  secret; this slice does not issue JWTs or manage API keys.
- Public GraphQL reads expose only published snapshots. Admin preview uses
  the latest draft. GraphQL create and update publish immediately by default
  to preserve the existing API behaviour; passing publish: false leaves a
  draft.
- There is no login rate limit, persistent user table, role management,
  persistent session store, audit trail or API token revocation UI yet.

## Full ADR 0017 model (planned, not implemented)

## 1. Authentication mechanisms

Two mechanisms:

- **Session cookies:** For admin panel access (browser-based)
- **Bearer tokens:** For API consumers (GraphQL client libraries, server-to-server)

Both mechanisms validate identity and attach a role to the request. The role
determines permissions via the authorisation model (§5).

## 2. Session cookies (admin panel)

### Login

```
POST /admin/login
Content-Type: application/x-www-form-urlencoded

username=alice&password=secret
```

Response on success:

```
HTTP/1.1 303 See Other
Location: /admin
Set-Cookie: session=<token>; HttpOnly; SameSite=Strict; Secure; Max-Age=604800
```

Cookie attributes:
- `HttpOnly` — prevents JavaScript access (XSS mitigation)
- `SameSite=Strict` — blocks cross-site request inclusion (CSRF mitigation)
- `Secure` — enforced in production (HTTPS only)
- `Max-Age` — configurable, default 7 days (604800 seconds)

Session token: opaque identifier (UUIDv7 or cryptographically random string),
stored server-side (in-memory map or Redis) with associated user ID and role.

### CSRF protection

All mutations (POST/PUT/DELETE requests) require CSRF token:

```html
<form method="post" action="/admin/articles">
  <input type="hidden" name="csrf_token" value="<token>">
  ...
</form>
```

CSRF token: derived from session ID, validated on server. Mismatch returns
403 Forbidden.

### Logout

```
POST /admin/logout
```

Destroys session server-side, clears cookie:

```
HTTP/1.1 303 See Other
Location: /admin/login
Set-Cookie: session=; Max-Age=0
```

### Session expiry and renewal

- Idle timeout: configurable, default none (explicit logout required)
- Absolute timeout: configurable, default 7 days (matches cookie `Max-Age`)
- Renewal: activity does not extend session. User must log in again after expiry.

## 3. Bearer tokens (API consumers)

### Obtaining a token (JWT)

GraphQL mutation:

```graphql
mutation {
  authenticate(username: "alice", password: "secret") {
    token
    expiresAt
  }
}
```

Response:

```json
{
  "data": {
    "authenticate": {
      "token": "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9...",
      "expiresAt": "2026-07-23T12:34:56Z"
    }
  }
}
```

### JWT structure

Header:

```json
{
  "alg": "HS256",
  "typ": "JWT"
}
```

Payload:

```json
{
  "sub": "01932e4f-c9ab-7a8c-9c43-227f164d41e3",  // user ID (UUID)
  "role": "editor",                               // role key
  "exp": 1753265696                               // expiry (Unix timestamp)
}
```

Signature: HMAC-SHA256 of `base64(header).base64(payload)`, keyed by
`JWT_SECRET` environment variable.

Claims:
- `sub` (subject) — user UUID
- `role` — role key (matches permission configuration)
- `exp` (expiry) — Unix timestamp; requests after expiry rejected with 401

No `iat` (issued at) or `nbf` (not before). No custom claims. Minimal payload
reduces token size.

### Using the token

Include in `Authorization` header:

```
POST /graphql
Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9...
Content-Type: application/json

{"query": "{ articles { edges { node { title } } } }"}
```

Server validates:
1. Signature (HMAC with `JWT_SECRET`)
2. Expiry (`exp` claim > current time)
3. Role exists in permission configuration

Invalid token → 401 Unauthorized. Valid token, insufficient permissions → 403 Forbidden.

### Token lifetime

Configurable via `auth.jwt_expiry` in config file:

```yaml
auth:
  jwt_expiry: 24h
```

Supported units: `s` (seconds), `m` (minutes), `h` (hours), `d` (days).

No refresh tokens. Client re-authenticates after expiry.

## 4. API keys (long-lived tokens)

Alternative to short-lived JWTs for server-to-server integration.

### Creating an API key

Admin panel UI: navigate to Users → API Keys → Create.

Fields:
- Name (identifier, e.g. "Deployment webhook")
- Role (determines permissions)

Response: API key displayed once (not retrievable later). Format:
`seder_<base62-random-string>` (e.g. `seder_a1b2c3d4e5f6g7h8`).

Storage: hashed with Argon2id, stored in `api_keys` table with associated
user and role.

### Using an API key

Same as JWT, in `Authorization` header:

```
Authorization: Bearer seder_a1b2c3d4e5f6g7h8
```

Server validates:
1. Prefix `seder_` present
2. Hash matches stored key
3. Key not revoked
4. Role exists in permission configuration

### Revoking an API key

Admin panel UI: Users → API Keys → Revoke.

Revoked keys rejected immediately (no grace period).

## 5. Authorisation model

Role-based permissions configured in main config file:

```yaml
auth:
  jwt_secret: ${JWT_SECRET}
  jwt_expiry: 24h
  session_lifetime: 7d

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

### Permission fields

- `role` — role identifier (referenced in JWT `role` claim, user table, API key)
- `types` — content type filter:
  - `"*"` (wildcard) matches all types
  - List of type keys: `[article, page]` matches only those types
- `actions` — allowed operations:
  - `"*"` (wildcard) grants all actions
  - List of actions: `[read, update]` grants only those

### Actions

| Action    | Grants access to                                   |
|-----------|----------------------------------------------------|
| `read`    | Query published and draft records (GraphQL queries)|
| `create`  | Create new records (mutations: `createArticle`)    |
| `update`  | Modify existing records (mutations: `updateArticle`)|
| `delete`  | Soft-delete records (mutations: `deleteArticle`)   |
| `publish` | Publish drafts (mutations: `publishArticle`)       |

Actions are type-specific. `editor` with `update` on `article` can modify
articles but not pages (unless also granted).

### Permission precedence

If multiple rules match, all grants apply (union). No deny rules.

Example: user has role `editor`. Two rules define `editor`:

```yaml
- role: editor
  types: [article]
  actions: [read, update]

- role: editor
  types: [page]
  actions: [read]
```

Effective permissions: read+update on `article`, read on `page`.

### Enforcement

Every GraphQL query/mutation checks:
1. Request authenticated (valid session or bearer token)?
2. User role has required action on target type?

Failure at step 1 → 401 Unauthorized. Failure at step 2 → 403 Forbidden.

Example mutation enforcement:

```graphql
mutation {
  updateArticle(id: "...", input: {...}) { ... }
}
```

Checks: Does user's role have `update` action on type `article`?

### Draft vs published access

`read` action grants access to both published and draft records. No separate
permission for drafts. Filter by `status` field in query if only published
content needed:

```graphql
query {
  articles(where: {status: {eq: published}}) {
    edges { node { title } }
  }
}
```

## 6. Error responses

### 401 Unauthorized

Missing or invalid authentication:

```json
{
  "errors": [{
    "message": "Authentication required",
    "extensions": {
      "code": "UNAUTHENTICATED"
    }
  }]
}
```

Causes:
- No `Authorization` header or session cookie
- JWT signature invalid or expired
- API key not found or revoked

### 403 Forbidden

Valid authentication, insufficient permissions:

```json
{
  "errors": [{
    "message": "Insufficient permissions to update articles",
    "extensions": {
      "code": "FORBIDDEN",
      "requiredAction": "update",
      "requiredType": "article"
    }
  }]
}
```

Causes:
- User role lacks required action on target type
- Attempting to publish without `publish` action

## 7. User management

Users stored in `users` table:

| Column         | Type      | Notes                              |
|----------------|-----------|------------------------------------|
| `id`           | UUID v7   | primary key                        |
| `username`     | text      | unique, used for login             |
| `password_hash`| text      | Argon2id hash                      |
| `role`         | text      | references permission config       |
| `created_at`   | timestamp |                                    |
| `updated_at`   | timestamp |                                    |

### Password hashing

Algorithm: Argon2id (OWASP recommendation).

Parameters (v1 defaults):
- Memory: 64 MB
- Iterations: 3
- Parallelism: 4

Stored format: PHC string (`$argon2id$v=19$m=65536,t=3,p=4$...`).

### Initial user

First startup with empty `users` table creates default admin:

```
Username: admin
Password: <randomly generated, logged to stdout once>
Role: admin
```

Operator must log in and change password immediately.

## 8. Non-goals (v1)

- OAuth/SAML/LDAP integration (add later if enterprise demand exists)
- Per-record permissions (cannot restrict "editor can modify article A but not
  article B")
- Password reset flow (email-based recovery deferred)
- Multi-factor authentication (2FA/TOTP)
- Password complexity requirements (rely on operator policy)
- Rate limiting on login endpoint (add if abuse observed)
