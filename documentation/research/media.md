# Findings: media library

Scope: media handling in the reviewed systems plus Sanity, for a media
feature covering upload, metadata, image transformation and serving.

## Drupal

- **Image styles**: named, config-defined transformation pipelines
  (scale, crop, resize, desaturate, …), applied in order, generated on
  first request, stored as derived files. Styles are referenced by name in
  display configuration.
- **Display modes / view modes**: per-bundle presentation configuration
  deciding *which* image style a field renders with in which context
  (teaser vs full). Powerful, but it is presentation machinery — in a
  headless system the consumer picks the style, so the mode layer
  collapses to "named presets in URLs".
- Media entities are full fieldable records (alt, caption, fields).

## Sanity

- Images carry a **hotspot** (focal region: x, y, width, height) and a
  **crop** rect — stored per *reference*, so one image can be cropped
  differently in every usage. The most flexible model reviewed.
- Delivery is a URL API: width/height/fit/crop/hotspot parameters applied
  on the fly by the CDN. The CMS stores originals only; all derivatives
  are computed at the edge.

## Wagtail

Verified: `wagtail/images/models.py:290-293`, Rendition model.

- Focal point stored **on the image record** (`focal_point_x/y/width/
  height`), set via a clickable admin widget.
- **Renditions**: derived images generated on demand from a `filter_spec`
  (`fill-800x600`, `max-1000x1000`), each persisted as a Rendition row.
  Focal point drives smart cropping in `fill` operations.

## Payload

Verified: `packages/payload/src/uploads/types.ts`.

- Upload config per collection: `imageSizes` (named presets with
  width/height/crop), `resizeOptions`, `formatOptions`, `focalPoint:
  true` and `crop: true` enabling per-upload focal point (focalX/focalY)
  and crop rectangle, edited in the admin.
- Sizes are generated **on upload** (sharp), not on request — predictable
  serving, but a config change means regenerating.

## Directus

Verified: `api/src/services/assets.ts:298-360`.

- **On-the-fly transformations** via `/assets/{id}?width=&height=&fit=…`,
  plus **named presets** defined in settings; free parameters can be
  restricted to presets only. Sharp-based, cached.
- Files are records (metadata, folder, storage driver). No focal point.

## Bolt

Verified: `src/Controller/ImageController.php:41`, `src/Entity/Media.php`.

- Media records (title, alt) + **URL-parameter thumbnails**
  (`/thumbs/{params}/{filename}` with `fit`), generated and cached on
  request. No focal point, no named presets.

## Convergent findings

1. **Media are records** everywhere — metadata (alt, title, focal point)
   belongs on the record, and consumers reference media by ID. Fits the
   unified engine directly (ADR 0007).
2. **Two transformation models**: named presets (Drupal, Payload,
   Directus presets) and free URL parameters (Bolt, Directus, Sanity).
   Directus shows they combine: presets as the blessed set, parameters as
   an escape hatch that can be switched off.
3. **Focal point on the media record** is the mainstream (Wagtail,
   Payload); Sanity's per-reference hotspot/crop is strictly more
   flexible but doubles the editing surface.
4. **Generate on request + cache** (Drupal, Wagtail, Bolt, Directus) beats
   generate-on-upload (Payload) for a multi-format world — new formats
   (webp, avif) arrive without bulk regeneration.

## Implications for this project

- Media library as a built-in record type: file reference + `alt`,
  `title`, `focal_point` (x, y as relative 0–1 coordinates — simpler than
  Wagtail's four-int rect, sufficient for smart crop).
- **Named presets in configuration** (`media.presets`: width/height/fit/
  format) + **URL parameters as an opt-in** per deployment. Derivatives
  generated on first request, cached on the storage driver, URLs
  immutable with long cache headers.
- Serving through the storage abstraction (ADR 0003-era media driver):
  local disk in development, S3-compatible in production, CDN in front.
- Extensibility path: per-reference crop/hotspot overrides (Sanity model)
  can layer onto the `image` field later without changing stored media.
