# 12. Media library

- Status: accepted; derivative generation and caching superseded by ADR 0048
- Date: 2026-07-22
- Amended by: ADR 0014 (form uploads bypass the media library), ADR 0015
  (derivative generation is single-flight and pool-bounded)

## Context

Media handling must cover upload, metadata, image transformation and
serving, stay simple at v1, and not foreclose richer editing later. The
research (`research/media.md`) compared Drupal (image styles, display
modes), Sanity (per-reference hotspot/crop, URL API), Wagtail (focal point
on the record, renditions), Payload (sizes generated on upload), Directus
(on-the-fly transforms with named presets) and Bolt (URL-parameter
thumbnails).

## Decision

- **Media are records** on the unified engine (ADR 0007): a built-in media
  type with file reference, `alt`, `title`, and `focal_point` stored as
  relative coordinates `(x, y)` in the 0–1 range.
- **Named presets in configuration** (`media.presets`): each preset is
  `width`, `height`, `fit` (`cover` uses focal point for smart crop,
  `contain`, `max`) and `format` (`original`, `webp`, `avif`).
- **Derivatives generated on first request**, cached on the storage
  driver; URLs are immutable (`/media/{id}/{preset}.{ext}`) with
  long-lived cache headers. Raw URL parameters (`?w=&h=&fit=`) are an
  opt-in per deployment, off by default.
- **Storage drivers**: local disk (development) and S3-compatible
  (production); original and derivatives behind the same driver, CDN in
  front in AWS deployments.
- **Upload** via authenticated API: original stored untouched, metadata
  extracted (dimensions, MIME, EXIF orientation normalised), SVG and
  other non-transformable types served as-is.
- v1 scope is images; other files upload and serve without
  transformation.

## Consequences

- Image processing in Rust (`image` crate): resize, crop, webp. Avif
  encoding is expensive; marked as preset option to enable knowingly.
- Rejected: generate-on-upload (Payload) — config change requires bulk
  regeneration; per-reference hotspot/crop (Sanity) — listed as a
  designed-for extension of the `image` field, not v1; Drupal display
  modes — presentation layer that belongs to the consumer in headless.
- The admin needs: upload, library grid, focal point picker (click on
  image), metadata editing. Added to admin scope.
- Preset changes are deploy-time events (configuration), which keeps the
  derivative namespace stable and cache-invalidation-free.
