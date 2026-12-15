# ADR 0076: Mastodon post embeds from allowlisted instances

- **Status:** Accepted
- **Date:** 2026-12-15

## Context

[ADR 0056](0056-video-field-and-rich-text-embeds.md) added social post embeds
for X and Bluesky using fixed oEmbed endpoints. Mastodon is federated across
independent hosts, so accepting arbitrary domains would open SSRF and
untrusted-host risks.

## Decision

Support `provider: "mastodon"` post embeds strictly for **operator-configured
allowlisted instances**:

- Operators configure allowed hostnames via `MASTODON_INSTANCES` (comma-separated
  hostnames, for example `mastodon.social,fosstodon.org`). When unset or empty,
  Mastodon embeds are disabled.
- Link recognition accepts canonical HTTPS Mastodon post URLs on allowlisted
  hosts:
  - `https://<host>/@<username>/<numeric_id>`
  - `https://<host>/users/<username>/statuses/<numeric_id>`
- oEmbed lookups query `https://<host>/api/oembed?url=<canonical_url>` through
  the same bounded, plain-text-sanitised client used for X and Bluesky.
- Stored Mastodon embeds render with the same escaped quotation block and
  canonical link as X and Bluesky, with no third-party scripts or raw provider
  HTML.

## Consequences

- No SSRF to arbitrary hosts: only explicitly allowlisted Mastodon instances
  can be recognised or queried.
- Mastodon posts behave identically to X and Bluesky in validation, oEmbed
  fallback, and accessible HTML rendering.
