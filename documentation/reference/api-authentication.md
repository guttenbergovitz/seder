# API authentication and authorisation: reference

Decisions: [ADR 0066](../adr/0066-persistent-admin-identities.md) (accounts,
sessions and tokens), [ADR 0078](../adr/0078-custom-roles-and-field-permissions.md)
(roles) and [ADR 0106](../adr/0106-limited-api-tokens.md) (limits and expiry of
tokens). ADR 0017 planned JSON Web Tokens; they were not built. The
[handbook](../../docs-site/content/user-guide/accounts-and-roles.md) explains daily
use.

## Credentials

| Credential | Used for | Stored as |
| --- | --- | --- |
| Session cookie | Admin interface | SHA-256 digest in `sessions` |
| Personal API token, `seder_` and 64 hexadecimal characters | REST, GraphQL, MCP | SHA-256 digest in `api_tokens` |
| Preview token | One draft over REST | Not stored; signed with `PREVIEW_SECRET` |
| `GRAPHQL_ADMIN_TOKEN` | GraphQL mutations only, legacy | Environment |

## Rights of a personal API token

1. The token must exist, must not be revoked or expired, and its owner must be
   active.
2. The policy of the owner's role for the content type is resolved.
3. If `api_tokens.role` is set, the policy of that role is resolved too, and the
   two are combined: the narrower scope for each action, the stricter rule for
   each field.

`ApiActor` in `crates/application/src/service/access.rs` carries the owner and the
limit. The owner's role is private there, so an interface cannot check it
without the limit. The admin interface uses sessions and never a token.

| Column | Meaning |
| --- | --- |
| `role` | Slug of the limiting role. `NULL` grants all rights of the owner. |
| `expires_at` | First Unix second at which the token is refused. `NULL` means never. |
| `token_hash` | The digest. With a limit or an expiry it starts with `limited:`, so that releases before ADR 0106 do not find it. |

## Answers

| Situation | REST | GraphQL | MCP |
| --- | --- | --- | --- |
| No token, or an unknown or revoked one | `401` | Public reads work; mutations fail with `UNAUTHENTICATED` | `401`, error `-32001` |
| Expired token | `401`, says so | As above | `401`, error `-32001`, says so |
| Not allowed | `403`, names the role | `FORBIDDEN`, names the role | Tool error |
