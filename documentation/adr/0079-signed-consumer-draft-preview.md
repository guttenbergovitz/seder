# 79. Signed consumer draft-preview URLs for decoupled frontends

- Status: accepted
- Date: 2026-12-16
- Relates to: ADR 0057 (headless content delivery), ADR 0069 (REST content API), ADR 0071 (public HTML transition)

## Context

Because Seder is headless-first (ADR 0057), consuming applications (Next.js,
Astro, SvelteKit, Nuxt, etc.) own public rendering and layout. Editors can
already inspect the raw resolved JSON of a draft in the admin preview dialog,
but they also need a safe, one-click way to open a draft rendered inside the
real consuming frontend without exposing an unauthenticated draft endpoint or
sharing long-lived admin API tokens with the browser.

## Decision

1. **Stateless HMAC-SHA256 signed preview tokens:**
   - A preview token encodes `{ "sub": record_id, "typ": record_type, "loc": Option<locale>, "exp": unix_seconds }`
     signed with RFC 2104 HMAC-SHA256 using `PREVIEW_SECRET` (or a per-process
     random 32-byte key when `PREVIEW_SECRET` is unset).
   - Default TTL is `900` seconds (`15` minutes), configurable via
     `PREVIEW_TTL_SECONDS` (`60..=86400`).
   - Verification checks constant-time signature equality and `exp >= now`.

2. **Per-type and global consumer URL templates:**
   - Content types in `contenttypes.yaml` may declare an optional
     `preview_url` template string (for example
     `https://site.example.com/api/preview?token={token}&type={type}&id={id}&slug={slug}&locale={locale}`).
   - A global fallback environment variable `PREVIEW_URL_TEMPLATE` applies to
     any content type that does not define its own `preview_url`.
   - Placeholder values (`{token}`, `{type}`, `{id}`, `{slug}`, `{locale}`) are
     percent-encoded before substitution.

3. **REST and Admin endpoints:**
   - `POST /api/v1/content/{type}/{id}/preview-token` (authenticated via
     personal API bearer token; checks `TypePolicy` `Action::Read` + `own`
     ownership): mints a signed token and returns `{ token, expires_at, preview_api_url, consumer_url }`.
   - `GET /api/v1/preview/{token}` (public, token-scoped): verifies signature
     and expiry, resolves the draft (for the token's `locale` if set), and
     returns the `RestRecord` JSON with `Cache-Control: private, no-store`.
   - `GET /admin/records/{id}/consumer-preview?locale=...` (authenticated admin
     session; checks `TypePolicy` `Action::Read` + `own` ownership): mints a
     fresh token, expands the configured consumer URL template, and redirects
     (`303 See Other`) to the consumer frontend.
   - When a content type has a `preview_url` (or `PREVIEW_URL_TEMPLATE` is
     set), the admin editor exposes a **Live preview ↗** action alongside the
     existing API preview dialog.

## Consequences

- Decoupled frontends can render live drafts securely using a single
  `GET /api/v1/preview/{token}` fetch with zero admin secrets in browser URLs.
- Tokens are short-lived, scoped to one record and locale, and require zero
  extra database tables or external dependencies.
- Multi-instance deployments share preview validity by setting the same
  `PREVIEW_SECRET` environment variable across nodes.
