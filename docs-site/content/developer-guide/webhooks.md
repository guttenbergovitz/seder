+++
title = "Webhooks"
description = "Outbound webhooks for content events and form submissions: configuration, payloads, signatures, ordering, retries and delivery guarantees."
weight = 6
+++

Seder can notify other systems when content changes and when a form is submitted.
Both content webhooks and form webhooks use the same durable transactional outbox
and HMAC-SHA256 signing headers.

| Kind | Declared in | Triggered by | Signed |
| --- | --- | --- | --- |
| Content webhook | top-level `webhooks:` | `record.published`, `record.unpublished`, `record.deleted`, `translation.published`, `translation.unpublished` | Yes, when `secret` is set |
| Form webhook | `webhook_url` on a form | `form.submitted` | Yes, when `webhook_secret` is set |

## Content webhooks

```yaml
webhooks:
  - name: site-rebuild
    url: https://hooks.example.com/seder
    events: [record.published, record.unpublished, record.deleted]
    types: ["*"]
    secret: ${SEDER_WEBHOOK_SECRET}
```

| Key | Required | Rule |
| --- | --- | --- |
| `name` | yes | Unique across all webhooks. Not empty. |
| `url` | yes | An `http` or `https` URL. |
| `events` | yes | At least one of the five events above. |
| `types` | yes | `"*"` for every type (including `media` uploads and singletons), or a non-empty list of declared type keys. |
| `secret` | no | A literal value, or `${ENV_VAR}`. Startup refuses an unresolved `${ENV_VAR}` as a configuration error so a misconfigured secret never turns into an unsigned delivery. |

Startup rejects an invalid definition or unresolved `${ENV_VAR}` secret and reports
the problem before binding traffic.

### Events

| Event | Fires when |
| --- | --- |
| `record.published` | A record is published, including media uploads and scheduled publications. Republishing an already-live revision is idempotent and does not enqueue a duplicate event. |
| `record.unpublished` | A published record is unpublished, including by a scheduled expiry. Withdrawing a draft that is not live fires nothing. |
| `record.deleted` | A record is moved to the Trash. In Seder, deleting and trashing are the same action. |
| `translation.published` | A translation's draft goes live. Republishing an unchanged live translation revision does not enqueue a duplicate event. |
| `translation.unpublished` | A live translation is withdrawn. Withdrawing a translation that is not live fires nothing. |

Delivered and failed deliveries are removed 30 days after their last update. Pending
deliveries are never removed. The worker checks once an hour.

A purge from the Trash does not fire an event. The record was already unpublished when
it was trashed.

A translation event carries the record's identity, type and revision, a `locale` field,
and the translation's own fields as `data`. Fields the record shares with its base are
not repeated in the translation's `data`. The event for a withdrawal carries the text that
was live, not the draft.

### Payload

```json
{
  "event_id": "9f8c2a1b4e6d7f0a3c5b8e2d1a4f6c90",
  "event": "record.published",
  "type": "articles",
  "id": "c819efc284a77b319683362ef19fa3bb",
  "revision": 3,
  "timestamp": "2026-12-23T14:30:00Z",
  "data": { "title": "Harbour notes", "slug": "harbour-notes" }
}
```

The request is a `POST` with `Content-Type: application/json`. These headers are added:

| Header | Value |
| --- | --- |
| `X-Seder-Event` | The event name. |
| `X-Seder-Signature` | Lowercase hexadecimal HMAC-SHA256 of the exact request body, keyed with the secret. Present when a secret is configured. It does not cover the time, so it cannot stop a replay. Kept for existing receivers; move to `X-Seder-Signature-V2`. |
| `X-Seder-Timestamp` | Unix seconds at which the V2 signature was made. Present with `X-Seder-Signature-V2`. |
| `X-Seder-Signature-V2` | Lowercase hexadecimal HMAC-SHA256 of the timestamp, a dot, and the exact request body (`<timestamp>.<body>`), keyed with the secret. Present when a secret is configured. |
| `X-Seder-Delivery` | An identifier for the delivery. It is the same on every retry, so a receiver can ignore a repeat (in addition to `event_id` inside the JSON body). |

A configured secret whose environment variable is unset is treated as a configuration
error at startup and at enqueue time. Seder never silently drops or sends an unsigned
request when a secret is configured.

### Verifying the signature

Compute the HMAC over the raw body, not over a re-serialised object, and compare in
constant time:

```python
import hmac, hashlib

def verify(secret: bytes, body: bytes, header: str) -> bool:
    expected = hmac.new(secret, body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, header)
```

Set a `secret` on every production deployment and reject unsigned requests on the
receiving side.

### Rejecting replays (V2)

Check `X-Seder-Signature-V2` and `X-Seder-Timestamp` together. The HMAC covers the time, so an old
copy cannot be re-sent with a new time. Reject the request when the timestamp is outside your
window, and when the HMAC does not match:

```python
import hmac, hashlib, time

WINDOW_SECONDS = 15 * 60  # see the note below

def verify_v2(secret: bytes, body: bytes, timestamp: str, header: str) -> bool:
    if abs(time.time() - int(timestamp)) > WINDOW_SECONDS:
        return False
    signed = timestamp.encode() + b"." + body
    expected = hmac.new(secret, signed, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, header)
```

The timestamp is the time the delivery was queued, not the time of the attempt. Retries are
sent at 1, 5, 25, 125 and 625 seconds after the first attempt, so the last one is about 10
minutes old. A window shorter than about 11 minutes rejects valid retries. 15 minutes is a safe
choice. A copy older than the window is refused, so replay is limited to that window.

### Delivery, ordering and durability

Every matching webhook is written to the `webhook_deliveries` table in the **same
database transaction** as the triggering content mutation or form submission. A refused
or rolled-back change queues nothing, and a restart after a commit never loses a queued
notification.

- **Per-record FIFO ordering:** deliveries for the same `(webhook, record_id)` are
  dispatched strictly in enqueue order. A later event for the same record waits until
  earlier pending events for that record are `delivered` or `failed`, while events for
  other records or other endpoints proceed independently.
- **Pre-send attempt persistence and lease CAS:** a worker claims a due delivery by
  atomically incrementing `attempts` and taking a 60-second lease before making the HTTP
  request. Completing the attempt checks the acquired lease (`complete_webhook_delivery`),
  so a slow worker whose lease expired cannot overwrite a newer worker's state and
  mid-send crashes still count toward the six-attempt budget.
- Each attempt has a 10-second timeout.
- A response in the `2xx` range is success. Any other status, or a network error,
  counts as a failed attempt. A redirect (`3xx`) is not followed; it is a failed attempt.
- Targets on loopback, private, link-local, shared (CGNAT) and unspecified addresses
  are refused, for IPv4 and IPv6, checked on each connection. A refused attempt counts as
  a failed attempt. Set `WEBHOOK_ALLOW_PRIVATE_HOSTS=1` only for receivers on the same
  machine or network.
- A delivery makes up to six attempts: the first, then retries after 1, 5, 25, 125 and
  625 seconds. After the last failed attempt the delivery is marked `failed` and kept
  for 30 days.
- The body and signature are fixed when the event is queued. A secret changed after
  queueing does not change the signature of a queued delivery.

## Form webhooks

A form can post each submission to one URL, optionally signed with `webhook_secret`:

```yaml
forms:
  contact:
    name: Contact
    webhook_url: https://hooks.example.com/contact
    webhook_secret: ${CONTACT_WEBHOOK_SECRET}
    fields:
      name: {type: text, required: true}
      message: {type: textarea, required: true}
```

The request is a `POST` with a JSON body:

```json
{
  "event_id": "4e81d0a29f6c47b1a0c58e3b7d1f2a90",
  "event": "form.submitted",
  "form": "contact",
  "submission": {
    "id": "7d1c0e4a2b9f4a7e8c3d5b6a1f0e9d8c",
    "submitted_at": "2026-12-23T14:30:00Z",
    "data": { "name": "Ada", "message": "Hello" }
  }
}
```

When `webhook_secret` is set (literal or `${ENV_VAR}`), Seder attaches the same
`X-Seder-Signature`, `X-Seder-Timestamp`, and `X-Seder-Signature-V2` headers as content
webhooks.

Form notification e-mails are queued in the same transaction when SMTP is configured and
at least one recipient is declared (`notify.to` or `SMTP_DEFAULT_TO`). Retries reuse a
deterministic RFC 5322 `Message-ID` derived from the submission ID (`<seder-form-<id>@<domain>>`).

Deleting a form submission also deletes its queued deliveries (scoped to that form),
pending ones included, so a removed submission is never sent later. See
[Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md).

## Operating notes

- Set `secret` on every content webhook and `webhook_secret` on every form webhook in
  production, and verify `X-Seder-Signature-V2` on the receiving side.
- Choose `types` deliberately. `"*"` sends every record change, including singletons and
  uploaded `media` records.
