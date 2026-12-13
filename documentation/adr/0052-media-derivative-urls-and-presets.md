# ADR 0052: Media derivative URLs and presets

- **Status:** Accepted
- **Date:** 2026-12-13
- **Supersedes in part:** [ADR 0048](0048-image-delivery-through-embedded-murklet.md)
  (the `presets_only` policy)

## Context

[ADR 0048](0048-image-delivery-through-embedded-murklet.md) delivers image
derivatives through an embedded Murklet and states that Murklet's origin
policy is `presets_only`. Murklet 0.10.0 provides the embedding API
(its ADR 0005), but `presets_only` also rejects an explicit `gravity`, so
it would refuse the focal point that Seder adds to every crop. The URL
shape, the source of presets, the output format and the API description of
variants were left open.

## Decision

Seder depends on Murklet `v0.10.0` with default features off, so the build
has no HTTP or S3 client, no AVIF encoder and no CLI. Murklet reads
originals from `MEDIA_PATH` and caches variants under `MEDIA_PATH/cache`.
It is reachable only through Seder's routes and runs without
`presets_only`; Seder builds every request itself from a configured
preset, a format and the record's focal point.

Derivatives are served at `/media/{id}/{preset}.{ext}` while the media
record is published, and at `/admin/media/{id}/{preset}.{ext}` for editors.
`ext` selects the output format: `webp`, `jpg`, `jpeg` or `png`. Only
raster originals have variants. Unknown presets, formats, non-raster media
and unpublished records return `404`. Murklet's response passes through
unchanged, including `ETag`, `304` and `503` with `Retry-After`; public
variants are cached for an hour, like originals, and editor responses are
`private, no-store`.

Presets come from the TOML file named by `MEDIA_PRESETS`, which holds
`[presets.<name>]` tables in Murklet's format and replaces the defaults
`thumb` (320 × 320 cover), `card` (800 × 600 cover) and `large`
(1,600 wide, no upscaling). Murklet validates them at startup. Asset
descriptions in GraphQL and themes gain `variants`, WebP URLs keyed by
preset name. The default theme and rich text use `large` when it exists.
Deleting a media record purges its variants.

## Consequences

- A focal point change produces a new Murklet cache key, so no purge is
  needed for it.
- AVIF output needs a Seder build that enables Murklet's `avif` feature.
- Several Seder processes on one `MEDIA_PATH` may each render a variant
  once; ADR 0015's cross-process lock is still not adopted.
- Variant URLs are not versioned, so public caching stays at one hour.
