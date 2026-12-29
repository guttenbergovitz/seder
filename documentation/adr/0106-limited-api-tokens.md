# ADR 0106: API tokens with an expiry date and narrower rights

- **Status:** Accepted
- **Date:** 2026-12-29
- **Amends:** [ADR 0066](0066-persistent-admin-identities.md),
  [ADR 0078](0078-custom-roles-and-field-permissions.md)

## Context

A personal API token acts with every right of its owner and works until
somebody revokes it. An administrator who creates a token for a script that only
reads drafts hands that script the right to delete content and to read the audit
log. A token forgotten in an old CI job stays valid for years.

The only way to narrow a token today is a separate account with a smaller role.
Creating or revoking a token leaves no trace in the audit log, and an
administrator cannot see which tokens other people have.

The [research](../research/api-tokens.md) compares other systems.

## Options considered

### Option A: a token may be limited to a role

- Benefits: roles already describe rights per content type, record and field,
  and every interface enforces them. There is nothing new to learn.
- Costs and risks: an unusual set of rights needs a custom role, which only an
  administrator can create.

### Option B: a separate list of permissions on each token

- Benefits: anybody can compose any set of rights.
- Costs and risks: a second permission system beside roles, with its own
  screen, storage and tests. The two would drift apart.

### Option C: tokens that belong to no person

- Benefits: an integration survives the departure of its author.
- Costs and risks: changes in the audit log have no accountable owner. A
  dedicated account already gives the same result.

## Decision

Option A, with an optional expiry date.

**Rights.** A token either has all rights of its owner, or is limited to one
role. A limited token may do only what both the owner and that role may do. For
each action the narrower scope applies, and for each field the stricter rule. A
limit can therefore never add a right, and a token shrinks together with its
owner. "Own records" still means the records of the owner.

Rights outside content follow the same rule: reading the audit log needs an
administrator's token without a limit.

**Expiry.** The choices are 30 days, 90 days, one year, a chosen date, or no
expiry. An expired token is refused like a revoked one, from the first request
after that moment.

**Creating a token.** The form preselects 90 days and **Viewer**, which reads
drafts and changes nothing. Wider rights and a token without an expiry are
deliberate choices. Rights and expiry cannot be changed afterwards. To replace a
token, create a new one, switch the integration over and revoke the old one.

**Seeing what exists.** *My account* lists the rights and the expiry of each
token. For the last 14 days before a token expires, its owner sees a notice on
the start page. Administrators see the tokens of every account under *Users &
access* and can revoke them, but can never see the secret.

**Audit.** Creating and revoking a token is recorded with its label, rights and
expiry, without the secret.

**Error messages.** REST and MCP answer `401` and say that the token has expired.
A refusal because of the limit is `403` and names the role of the token, so that
nobody searches for the cause in the owner's account. GraphQL treats an expired
token like an invalid one today: public content stays readable, and mutations
are refused.

**No way around the limit.**

- A preview link created with a limited token shows only what that token may
  read. The link carries the limit in its signed part.
- A stored response for an `Idempotency-Key` is not shared between tokens with
  different limits.
- A custom role cannot be deleted while an active token uses it. Otherwise a new
  role with the same name would silently change the token.

**Storage.** `api_tokens` gets two optional columns, `role` and `expires_at`, in
SQLite and PostgreSQL. A release older than this one would ignore both, and a
read-only token would become a full one after a downgrade. The digest of a token
with a limit or an expiry is therefore stored with a prefix that older releases
do not find. They refuse such a token instead of widening it.

## Consequences

- Existing tokens keep working unchanged: all rights, no expiry. The upgrade
  notes ask to replace them, and the lists show which ones they are.
- An integration stops when its token expires. That is the purpose, and also the
  most likely complaint. The notice on the start page reaches only people who
  open the admin.
- `GRAPHQL_ADMIN_TOKEN` and `METRICS_BEARER_TOKEN` are settings of the server
  and do not change.

## Not included

- Reminders by e-mail before a token expires.
- Who used which token for a change. The audit log names the owner.
- The time of last use. It would need a write for requests that only read.
- A maximum lifetime enforced for the whole instance.
- Limits by IP address.
- Creating tokens over the API or the command line.
