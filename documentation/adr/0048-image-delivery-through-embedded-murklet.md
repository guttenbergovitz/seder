# ADR 0048: Image delivery through embedded Murklet

- **Status:** Accepted; the `presets_only` policy is superseded by ADR 0052
- **Date:** 2026-12-13
- **Supersedes:** [ADR 0015](0015-derivative-concurrency.md), and
  [ADR 0012](0012-media.md) for derivative generation and caching

## Context

[ADR 0012](0012-media.md) makes media records with a stored original, `alt`,
title and focal point, and generates derivatives for named presets on first
request at `/media/{id}/{preset}.{ext}`. [ADR 0015](0015-derivative-concurrency.md)
adds single-flight generation, a bounded worker pool and `503` under load.
None of this is implemented.

Murklet, an image proxy maintained alongside Seder, already provides
presets, focal-point cropping, local and S3-compatible origins, request
coalescing, bounded concurrency and memory, caching with purge and HTTP
validators. See the [research](../research/murklet.md).

## Options considered

### Build derivatives in Seder as ADR 0012 and 0015 describe

- Benefits: no external project dependency.
- Costs and risks: duplicates a hardened image pipeline, cache and
  backpressure that already exist.

### Run Murklet as a separate service

- Benefits: full process isolation; no Seder build cost.
- Costs and risks: a second process and shared storage for every
  deployment; stable media URLs need a redirect or proxy.

### Embed Murklet as a library

- Benefits: one process; Seder handles the stable URL and calls Murklet
  with the stored source key, preset and focal point; no public signing.
- Costs and risks: needs a curated embedding API and feature flags in
  Murklet; image decoding shares Seder's process, bounded only by
  Murklet's limits.

## Decision

Seder owns assets: upload and validation, media records with `alt`, title
and focal point, original storage, reference integrity and deletion policy.
Originals are served directly when no derivative is requested.

Seder embeds Murklet for derivatives. The public route stays
`/media/{id}/{preset}.{ext}`. Seder resolves the record and asks Murklet for
`url=<storage key>`, `preset=<name>` and, for `cover` presets,
`gravity=fp:<x>:<y>` from the record. Murklet presets are defined in
Seder's configuration and passed to Murklet; Seder rejects unknown preset
names at startup. Murklet's origin policy is `presets_only`. Replacing or
deleting an original purges its cached variants.

Seder depends on a tagged Murklet release once Murklet provides the
embedding API proposed in its ADR 0005. Until then, media delivery serves
originals only.

## Consequences

- ADR 0015's per-process single-flight and pool are provided by Murklet.
  Its cross-process database lock is not adopted; several Seder processes
  on shared storage may each generate a variant once.
- Changing a focal point changes the request and therefore the cache key,
  so no purge is needed for it.
- Seder's build gains the image stack selected through Murklet features;
  AVIF stays opt-in because of encode and compile cost.
- A separate Murklet service can be added later as an alternative
  delivery configuration without changing media records or URLs.
