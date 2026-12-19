# ADR 0091: Webhook delivery history for administrators

- **Status:** Accepted
- **Date:** 2026-12-20

## Context

Webhook and form-notification deliveries are stored before the first attempt, retried with
backoff, and marked `failed` after the last attempt (ADR 0018). An administrator had no
way to see them: a failed delivery was visible only in logs, and an operator could not tell
whether a notification had been queued, sent, or given up on. Audit finding "delivery state
has no visible history" (seder-65c).

Stored deliveries hold the signed request body, the signature, and the target URL. Any of
these can contain personal data or a secret: a body carries record fields, and a URL can carry
a token in its query string. A transport error can echo the address back.

## Options considered

### Option A: REST endpoint for deliveries

- Benefits: programmatic access for monitoring.
- Costs and risks: a new public API surface, a contract to version, and a token scope to
  design. The data it exposes needs the same redaction rules as the page.

### Option B: administrator page with status only

- Benefits: answers "was it sent, how many attempts, why did it fail" without a new contract.
  Reuses the admin session and its role check.
- Costs and risks: no programmatic access; a monitoring tool would scrape HTML.

## Decision

Option B. A `GET /admin/settings/webhooks` page, visible to roles that can manage users, lists
the 100 most recent deliveries: time, webhook name, event, status, attempts, and the last error.

- The body, the signature, and the target URL are never rendered. Any word in an error that
  contains `://` is replaced with `[url]`.
- Retry and replay are not offered here. The worker already retries; a manual replay would
  send the same signed body again and needs its own decision about duplicates.
- A programmatic endpoint is deferred until a monitoring need is named. It would be a new
  contract and needs an ADR of its own.

## Consequences

- Operators can see failed and pending deliveries without reading logs.
- The page shows status and errors, not payloads. Debugging a payload still needs the
  database or the receiver's logs.
