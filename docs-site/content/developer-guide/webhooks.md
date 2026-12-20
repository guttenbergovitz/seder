+++
title = "Webhooks"
description = "Outbound webhooks for content events and form submissions: configuration, payloads, signatures, retries and delivery guarantees."
weight = 6
+++

Seder can notify other systems when content changes and when a form is submitted.
There are two kinds of webhook. They differ in what they send and whether they are
signed.

| Kind | Declared in | Triggered by | Signed |
| --- | --- | --- | --- |
| Content webhook | top-level `webhooks:` | `record.published`, `record.unpublished`, `record.deleted`, `translation.published`, `translation.unpublished` | Yes, when a secret resolves |
| Form webhook | `webhook_url` on a form | `form.submitted` | No |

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
| `types` | yes | `"*"` for every type, or a non-empty list of declared type keys. |
| `secret` | no | A literal value, or `${ENV_VAR}`. The variable is read at delivery time, so the secret need not appear in the YAML. |

Startup rejects an invalid definition and reports every problem at once.

### Events

| Event | Fires when |
| --- | --- |
| `record.published` | A record is published, including by a scheduled publication. |
| `record.unpublished` | A published record is unpublished, including by a scheduled expiry. |
| `record.deleted` | A record is moved to the Trash. In Seder, deleting and trashing are the same action. |
| `translation.published` | A translation's draft goes live. One event per publish, for that locale. |
| `translation.unpublished` | A live translation is withdrawn. One event per withdrawal. Withdrawing a translation that is not live fires nothing. |

Delivered and failed deliveries are removed 30 days after their last update. Pending
deliveries are never removed. The worker checks once an hour.

A purge from the Trash does not fire an event. The record was already unpublished when
it was trashed.

A translation event carries the record's identity and type, a `locale` field, and the
translation's own fields as `data`. Fields the record shares with its base are not repeated
in the translation's `data`. The event for a withdrawal carries the text that was live, not
the draft.

### Payload

```json
{
  "event": "record.published",
  "type": "articles",
  "id": "c819efc284a77b319683362ef19fa3bb",
  "timestamp": "2026-12-16T14:30:00Z",
  "data": { "title": "Harbour notes", "slug": "harbour-notes" }
}
```

The request is a `POST` with `Content-Type: application/json`. Two headers are added:

| Header | Value |
| --- | --- |
| `X-Seder-Event` | The event name. |
| `X-Seder-Signature` | Lowercase hexadecimal HMAC-SHA256 of the exact request body, keyed with the secret. Present only when a secret resolves. It does not cover the time, so it cannot stop a replay. Kept for existing receivers; move to `X-Seder-Signature-V2`. The old header will be removed in a later release. |
| `X-Seder-Timestamp` | Unix seconds at which the V2 signature was made. Present with `X-Seder-Signature-V2`. |
| `X-Seder-Signature-V2` | Lowercase hexadecimal HMAC-SHA256 of the timestamp, a dot, and the exact request body (`<timestamp>.<body>`), keyed with the secret. Present only when a secret resolves. |
| `X-Seder-Delivery` | An identifier for the delivery. It is the same on every retry, so a receiver can ignore a repeat. |

A webhook whose secret refers to an environment variable that is not set is not sent.
Seder logs the skipped delivery. It never sends an unsigned request in its place.

### Verifying the signature

Compute the HMAC over the raw body, not over a re-serialised object, and compare in
constant time:

```python
import hmac, hashlib

def verify(secret: bytes, body: bytes, header: str) -> bool:
    expected = hmac.new(secret, body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, header)
```

If the secret does not resolve at delivery time, the webhook is sent without a
signature. Set the secret on every production deployment, and reject unsigned requests
on the receiving side.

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

### Delivery

Every matching webhook is written to the `webhook_deliveries` table before the first
attempt, so a restart or a crash after a publish does not lose the notification.
A change and the deliveries it causes are stored in one transaction. A refused change queues
nothing. A background worker sends queued deliveries and records each outcome.

- Each attempt has a 10-second timeout.
- A response in the `2xx` range is success. Any other status, or a network error,
  counts as a failed attempt. A redirect (`3xx`) is not followed; it is a failed attempt.
- Targets on loopback, private, link-local, shared (CGNAT) and unspecified addresses
  are refused, for IPv4 and IPv6, checked on each connection. A refused attempt counts as
  a failed attempt. Set `WEBHOOK_ALLOW_PRIVATE_HOSTS=1` only for receivers on the same
  machine or network.
- A delivery makes up to six attempts: the first, then retries after 1, 5, 25, 125 and
  625 seconds. Failed attempts are logged with the webhook name and the error.
- After the last failed attempt the delivery is marked `failed` and is kept, not
  deleted.
- The body and signature are fixed when the event is queued. A secret changed after
  queueing does not change the signature of a queued delivery.

If the database cannot store the delivery, Seder logs the failure. The change that
triggered it has already been committed, so the event is not sent. Reconcile from the
REST API or the audit log in that case.

## Form webhooks

A form can post each submission to one URL:

```yaml
forms:
  contact:
    name: Contact
    webhook_url: https://hooks.example.com/contact
    fields:
      name: {type: text, required: true}
      message: {type: textarea, required: true}
```

The request is a `POST` with a JSON body:

```json
{
  "event": "form.submitted",
  "form": "contact",
  "submission": {
    "id": "7d1c0e4a2b9f4a7e8c3d5b6a1f0e9d8c",
    "submitted_at": "2026-12-16T14:30:00Z",
    "data": { "name": "Ada", "message": "Hello" }
  }
}
```

Form notification e-mails are queued in the same way as form webhooks, and the worker sends
them with the same retry policy. Without SMTP configured, nothing is queued.

Deleting a form submission also deletes its queued deliveries, pending ones included, so a
removed submission is never sent later.

Form webhooks have no signature header. They use the same timeout and retry rules as
content webhooks. Protect the receiving endpoint with a network rule, a secret path, or
both. See [Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md).

## Operating notes

- Treat the two kinds as different trust boundaries. A content webhook can be
  authenticated by its signature. A form webhook cannot.
- Choose `types` deliberately. `"*"` sends every record change, including singletons.
