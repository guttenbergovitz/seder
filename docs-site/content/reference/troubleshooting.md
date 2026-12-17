+++
title = "Troubleshooting"
description = "Symptoms you are likely to meet, what each one means, and how to fix it. Organised by where the problem appears: start-up, sign-in, the API, scheduling, previews, forms, webhooks and uploads."
weight = 6
+++

Find the message or symptom you see, then follow the entry. Where a message is quoted, the
text is exact.

## Start-up

### The server refuses to start, with `Invalid content schema`

The schema file has an error. The message lists every problem, with the file and key where it
is. Fix each one. `seder schema-plan` checks the file without starting the server.

### `Duplicate collections.articles in a.yaml and b.yaml`

The same key is declared in two imported files. Keep it in one file.

### `Starting needs ACCEPT_SCHEMA_CHANGE=1; the values stay in storage.`

You removed a field or type that still holds values. If the removal is deliberate, start once
with `ACCEPT_SCHEMA_CHANGE=1`. If not, restore the definition.

### `Stored content does not fit the new schema. ... ACCEPT_SCHEMA_CHANGE does not override this.`

Existing records break a new rule, for example a field became required and some records are
empty. Either change the schema back, or fix the records first. The flag does not bypass this.

### `unknown section 'locales'`, or a new project does not start

The scaffolded `contenttypes.yaml` declares a `locales:` section, which the loader rejects. Remove
the section and the localisation settings that depend on it. This is a known issue; see
[Localisation](@/user-guide/localisation.md).

### `OIDC_ISSUER_URL, OIDC_CLIENT_ID, OIDC_CLIENT_SECRET and OIDC_REDIRECT_URL must all be set together`

Single sign-on is partly configured. Set all four variables, or none. See [Single sign-on](@/developer-guide/single-sign-on.md).

### `OIDC_DEFAULT_ROLE must name a non-administrator role`

Automatic account creation needs a role for new accounts that is not `admin`. See
[Configuration](@/getting-started/configuration.md#accounts-and-sign-in).

### `MEDIA_MAX_BYTES must be a byte count between 1 and 104857600`

The media size limit is outside 1 byte to 100 MiB. Correct the value.

## Signing in

### `Too many sign-in attempts`, or HTTP 429 on the login form

Ten failed or blocked attempts from one address, or for one username, within 15 minutes.
Wait for the period to end. The limit is applied per address and per username.

### You have forgotten the administrator password

Reset it from the server, with the recovery password in the environment:

```sh
RECOVERY_PASSWORD='…' seder reset-admin admin
```

This ends that user's sessions. Remove the variable from your shell history afterwards. See [Deployment](@/developer-guide/deployment.md#emergency-admin-recovery).

### `ADMIN_PASSWORD` does nothing

It is used only when the user table is empty. Once an account exists, change the password in
**Users & access**, or use `reset-admin`.

## The API

### HTTP 401 with `A valid user API bearer token is required.`

The request has no token, an invalid token, or a revoked one. Check the `Authorization: Bearer`
header and that the token is still listed under **My account**.

### HTTP 403

The token is valid, but its role does not allow the action on this type or record. Check the
role's permissions for the type. See [Accounts, roles and permissions](@/user-guide/accounts-and-roles.md).

### HTTP 404 for a record you can see in the admin

Public reads return only published records. A draft is not public until you publish it. For a
draft, use `draft=true` with a token that can read it, or `get_record` through MCP.

### HTTP 409 `Revision conflict`

Someone saved the record after you read it. Read the record again, merge your change, and send
the new revision as `expected_revision`.

### HTTP 422 `Validation failed`

Read the `errors` array. Each entry gives the `path` of the field and the `message`. See [Errors](@/reference/errors.md).

### HTTP 400 `Invalid query`

A filter, sort or predicate is malformed, or names a field that the type does not have.

### GraphQL returns `Bearer token with content write access required`

A mutation was sent without a token, or with a token whose role does not allow the write.

### Results come back cached and stale

Public responses are cached for `PUBLIC_CACHE_MAX_AGE` seconds, 60 by default. Wait for the
lifetime to pass, or check that your CDN or proxy is not caching for longer.

## Scheduling and publication

### A scheduled publication did not happen

Open the record's publication schedule. If it shows an error, that is the reason: usually a rule
the content no longer meets. Fix the content and schedule it again. Seder checks the schedule
every five seconds.

### A record was published by mistake

Choose **Unpublish** in the editor, or use the REST endpoint. The draft is kept. Set the content
right, then publish again. Revisions preserve the earlier text.

## Previews

### A preview link stops working after a restart

Preview signing uses a random key when `PREVIEW_SECRET` is not set, so each restart invalidates
existing previews. Set `PREVIEW_SECRET` to a long random value. Also check `PREVIEW_TTL_SECONDS`,
which controls how long a link lasts.

## Forms

### Form submissions return HTTP 429

One client sent more than 10 submissions to the same form within 60 seconds. Legitimate users rarely
hit this. If many users share one address, for example behind a proxy that does not pass the client
address, they share the limit. See the known issue in [Security](@/developer-guide/security.md#sign-in-rate-limit).

### Submissions are missing from the inbox

Check the status filter, since the inbox defaults to **All**. The inbox shows at most 200
submissions. Use the CSV export for the full set, which is limited to 10,000.

### Notification e-mail does not arrive

Submissions are stored whether or not mail is sent. Check `SMTP_HOST`, the port and TLS mode in
[Configuration](@/getting-started/configuration.md#mail-forms). Look at the server log for
the SMTP error.

## Webhooks

### A content webhook did not reach the receiver

Seder makes up to three attempts, with 10 seconds per attempt, then gives up. Check that the receiver
answers with a `2xx` status within 10 seconds. The event is not stored and is not retried later.

### The signature does not verify

Verify over the raw request body, not a re-serialised object. Check that `secret` resolves: if
`${SEDER_WEBHOOK_SECRET}` is unset at delivery time, Seder sends the webhook without a signature.
See [Webhooks](@/developer-guide/webhooks.md).

## Uploads

### `Upload rejected`, or the file type is not accepted

Only JPEG, PNG, GIF, WebP, AVIF, SVG and PDF are accepted. The type is checked against the file's
content, so renaming a file does not help. Check the size limit in `MEDIA_MAX_BYTES`.

## Where to look next

- Server output, for the reason behind a refused start or a failed webhook.
- **Settings → Audit log**, for who changed what and when.
- `seder schema-plan`, for the schema check without starting the server.
