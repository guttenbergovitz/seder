+++
title = "Security"
description = "How Seder protects accounts, sessions, tokens, previews, uploads, forms and webhooks, what you must configure yourself, and the known weaknesses still open."
weight = 7
+++

This page describes what Seder does to protect itself, what you need to configure, and
where a weakness is known. It describes the code as it is. For reporting a vulnerability,
see the repository's security policy.

## Accounts and passwords

- Passwords are hashed with **Argon2id**.
- The minimum length is **8 characters**.
- Changing your own password ends your other sessions. The browser that made the change
  keeps its session.
- An administrator can reset another user's password in **Users & access**. The reset
  ends that user's active sessions.
- The last active administrator is protected: Seder refuses any change that would remove
  the last one.

The first administrator is created from `ADMIN_USERNAME` and `ADMIN_PASSWORD`, and only
when the user table is empty. After that, these variables have no effect.

## Sessions and cookies

The admin session cookie is `seder_session`, with these attributes:

| Attribute | Value | Effect |
| --- | --- | --- |
| `HttpOnly` | always | Scripts cannot read the cookie. |
| `SameSite` | `Strict` | The browser does not send the cookie on cross-site requests. |
| `Max-Age` | 604800 (seven days) | The session expires after a week of inactivity. |
| `Secure` | on, unless `COOKIE_SECURE=0` | The cookie is sent only over HTTPS. |

Sessions are stored on the server and can be revoked. The admin forms carry a CSRF token,
which the server checks.

{% notice() %}
Leave `COOKIE_SECURE` unset in production. `COOKIE_SECURE=0` is for local development over
plain HTTP. A production instance without HTTPS will still work, but the session cookie
can then leak over the network.
{% end %}

## Sign-in rate limit

Failed sign-in attempts and blocked attempts are audited. Attempts are limited to **10 per
15 minutes**, counted separately per client address and per username. A blocked attempt
returns `429 Too Many Requests` with the number of seconds to wait.

{% notice() %}
**Known weakness.** The client address used for this limit is taken from the
`X-Forwarded-For` or `X-Real-IP` header when one is present. A client that can set that
header can change its address on every attempt. Run Seder behind a proxy that overwrites
these headers, and do not expose it directly to the internet with a header-setting
client in front. Tracked as a P1 issue; the same weakness affects the form rate limit
(see below).
{% end %}

## Single sign-on

OpenID Connect sign-in uses PKCE, `state` and `nonce`, and validates the ID token
signature, issuer, audience and expiry. A login links to an existing account only by the
provider's subject, or by a verified e-mail address. Automatic account creation is off by
default and can never grant the `admin` role. See [Single sign-on](@/developer-guide/single-sign-on.md).

## Personal API tokens

- A token has the form `seder_` followed by 64 hexadecimal characters.
- Seder shows it once. It stores only a SHA-256 digest.
- A revoked token stops working on the next request.
- A token acts as its owner, so its role limits what it can do. A token does not bypass
  field or record rules.

Keep tokens out of source control and out of logs. Give each integration its own token.

## Previews

A preview token is a signed, expiring credential for one draft. Its signature uses
`PREVIEW_SECRET`, and its lifetime is `PREVIEW_TTL_SECONDS`, 900 seconds by default.
A tampered or expired token returns `401`.

If `PREVIEW_SECRET` is not set, Seder generates a random key when it starts. Previews
issued before a restart stop working, and multiple instances cannot verify each other's
tokens. Set `PREVIEW_SECRET` explicitly for any deployment with more than one instance,
or where previews must survive a restart.

Preview responses are served with `Cache-Control: private, no-store`.

## Content, markup and input

- **Rich text** is stored as a validated document tree, not HTML. Links accept only
  `http`, `https`, absolute paths and fragments. Other schemes, including `javascript:`,
  are rejected. Raw HTML is never accepted. See [Rich text, tables and embeds](@/developer-guide/rich-text-and-embeds.md).
- **Embeds** store provider metadata. They do not carry HTML or scripts.
- **JSON fields** are bounded by size and depth, and by `write` mode. See [Field types](@/developer-guide/field-types.md#json).
- **Validation** runs the same rules on every write path: the editor, REST, GraphQL and
  MCP. A write cannot skip a rule because it came through a different interface.

## Uploads

- Accepted types are JPEG, PNG, GIF, WebP, AVIF, SVG and PDF.
- The type is checked against the file's content, not its extension.
- One file may be at most `MEDIA_MAX_BYTES`, 20 MiB by default and at most 100 MiB.
- Originals are stored under `MEDIA_PATH` and served only when published. Serve the
  media directory through Seder, not directly from your web server, so that drafts and
  unpublished originals stay private.

## Forms

- A **honeypot** field catches automated submissions. A filled honeypot returns `202`
  and stores nothing, so a bot gets no signal that it was caught.
- A form accepts **10 submissions per 60 seconds** per client address.
- Submissions are stored in the database. Notification e-mail is sent in the
  background, and a mail failure does not lose the submission.

{% notice() %}
**Known weakness.** The form rate limit takes its client address from the first entry of
`X-Forwarded-For`. Without that header, all clients share one bucket. See the known
weakness under [Sign-in rate limit](#sign-in-rate-limit), and [Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md#rate-limiting).
{% end %}

## Webhooks

Content webhooks are signed with HMAC-SHA256 when a secret resolves. Verify the signature
over the raw body, in constant time. Form webhooks are not signed; protect their endpoint
by network rules or a secret path. See [Webhooks](@/developer-guide/webhooks.md).

## Audit log

Seder records failed and blocked sign-ins, user and role changes, content writes, publication,
Trash actions, form status changes and deletions, and writes made through MCP. The log is read-only
through the API and the admin. Review it after an incident, and back it up with the
database.

## Trash and deletion

Deleted records go to the Trash first. Purging a record removes its revisions,
translations and media files from disk. A purge is permanent; a backup is the only way
back. Set `TRASH_RETENTION_DAYS` to purge automatically. See [Trash and recovery](@/user-guide/trash.md).

## Emergency recovery

`seder reset-admin` sets an administrator's password from `RECOVERY_PASSWORD`, and ends
that user's sessions. Keep `RECOVERY_PASSWORD` out of shell history and out of the
service unit file. Set it only for the command, and remove it afterwards. See the [CLI reference](@/reference/cli.md#seder-reset-admin).

## What you must configure

| Item | Recommendation |
| --- | --- |
| HTTPS | Terminate TLS in front of Seder. Keep `COOKIE_SECURE` unset. |
| Proxy headers | Overwrite `X-Forwarded-For` and `X-Real-IP` at the edge. Until the known weakness is fixed, this is required for the rate limits to mean anything. |
| `PREVIEW_SECRET` | Set it explicitly, to a long random value. |
| `GRAPHQL_ADMIN_TOKEN` | Do not set it. Use personal tokens. |
| Network access to `/admin` | Restrict it to editors' networks where you can. |
| Backups | Encrypt them. They contain the password hashes and token digests. |
| Webhook secrets | Set `secret` on every content webhook, and read it from the environment. |

## Open issues

| Issue | Effect | Status |
| --- | --- | --- |
| Client address taken from `X-Forwarded-For` and `X-Real-IP` without a trusted-proxy list | Rate limits for sign-in and forms can be bypassed, and one missing header puts all clients in one bucket. | Open, P1. |
| Required text fields accept empty and whitespace-only strings | Validation is weaker than the schema states. | Open, P1. See [Field types](@/developer-guide/field-types.md#required). |
