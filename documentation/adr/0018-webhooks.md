# 18. Webhooks

- Status: accepted
- Date: 2026-07-22

## Context

External systems need real-time notifications when content changes: frontend
deployments trigger on publish, analytics track content creation, search
indexes update on record changes.

## Decision

Webhooks are defined in configuration (not managed via UI). The system sends
HTTP POST requests to configured endpoints when content events occur. Delivery
is asynchronous and best-effort with limited retries.

## Event types

- `record.published` — draft published (or scheduled publish executed)
- `record.unpublished` — published record unpublished
- `record.deleted` — record soft-deleted

Out of scope for v1:
- `record.created` / `record.updated` (too noisy; drafts change frequently)
- User events, media events, form submissions

## Configuration

Webhooks defined in main config file:

```yaml
webhooks:
  - name: deploy_trigger
    url: https://example.com/api/deploy
    events: [record.published, record.unpublished]
    types: [article, page]  # optional filter
    secret: ${WEBHOOK_DEPLOY_SECRET}

  - name: analytics
    url: https://analytics.example/ingest
    events: [record.published]
    types: "*"
    secret: ${WEBHOOK_ANALYTICS_SECRET}
```

Fields:
- `name` — identifier for logs
- `url` — target endpoint (HTTPS required in production)
- `events` — which events trigger this webhook
- `types` — content type filter (`"*"` for all types, or list of type keys)
- `secret` — shared secret for HMAC signature verification

## Payload format

```json
{
  "event": "record.published",
  "type": "article",
  "id": "01932e4f-c9ab-7a8c-9c43-227f164d41e3",
  "timestamp": "2026-07-22T14:32:18Z",
  "data": {
    "title": "Article Title",
    "slug": "article-slug",
    "status": "published",
    "published_at": "2026-07-22T14:32:18Z"
  }
}
```

Fields:
- `event` — event type (matches config)
- `type` — content type key
- `id` — record UUID
- `timestamp` — event occurrence (RFC 3339)
- `data` — record snapshot (published revision for published events, current
  state for unpublished/deleted)

## Delivery guarantees

- **Asynchronous:** Webhooks fire after transaction commits, do not block the
  mutation that triggered them.
- **Timeout:** 10 seconds per request.
- **Retry policy:** 3 attempts with exponential backoff (1s, 5s, 25s). HTTP
  status 2xx = success, anything else = retry.
- **Signature:** `X-Seder-Signature` header contains HMAC-SHA256 hex digest of
  request body, keyed by webhook `secret`. Receivers validate signature to
  prevent spoofing.
- **No persistence:** Failed deliveries after 3 retries are logged and dropped.
  No delivery queue, no manual retry UI.

Example signature verification (pseudocode):

```python
received_sig = request.headers["X-Seder-Signature"]
expected_sig = hmac.new(secret, request.body, sha256).hexdigest()
if not hmac.compare_digest(received_sig, expected_sig):
    raise Forbidden
```

## Consequences

- Webhook configuration lives in version control (same as content types).
  Changes require deployment.
- No webhook management UI in admin panel (v1 scope). Operators edit config file.
- No delivery log UI. Check server logs for delivery failures.
- Receivers must be idempotent (same event may be delivered multiple times on
  retry).
- HTTPS enforced in production (prevents secret leakage over plaintext HTTP).
- No custom headers beyond `X-Seder-Signature` and standard `Content-Type`,
  `User-Agent`.
- No webhook testing/debugging endpoint in admin (operators test with external
  tools like webhook.site or local ngrok).
