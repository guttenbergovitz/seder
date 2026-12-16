# 80. Non-destructive media crop box and built-in LQIP preset

- **Status:** Accepted
- **Date:** 2026-12-16
- **Relates to:** [ADR 0048](0048-image-delivery-through-embedded-murklet.md), [ADR 0049](0049-media-uploads-and-original-delivery.md), [ADR 0052](0052-media-derivative-urls-and-presets.md)

## Context

Under ADR 0052, Seder delivers focal-point cropped image variants through
embedded Murklet `v0.10.0` using named presets (`thumb`, `card`, `large`) or a
custom `MEDIA_PRESETS` TOML file. Two common editorial and frontend needs
remained uncovered out of the box:

1. **Blur-in placeholders (LQIP) and editorial preset effects:** modern
   decoupled frontends need a tiny, blurred placeholder variant to avoid layout
   shift and provide smooth blur-in loading, and some designs need deterministic
   preset-level transforms such as greyscale (`grayscale = true`). Murklet
   `v0.10.0` already supports `blur`, `grayscale`, `sharpen`, `rotate`, `flip`,
   `bg`, and `dpr` inside `[presets.<name>]`, but Seder's defaults did not ship
   an `lqip` preset and did not document these preset options.
2. **Non-destructive master crop box:** focal points keep a subject centred
   during `cover` crops, but cannot remove distracting edges (such as a tripod,
   bystander, or excess screenshot chrome) from all presets without modifying
   the original file.

## Decision

1. **Built-in `lqip` preset:** add `[presets.lqip]` (`width = 32`,
   `fit = "scale-down"`, `quality = 40`, `blur = "4.0"`) to `DEFAULT_PRESETS`
   so every raster upload exposes `/media/{id}/lqip.webp` (and `.jpg`/`.png`)
   out of the box. All effects (`blur`, `grayscale`, `sharpen`, `bg`, `rotate`,
   `flip`, `dpr`) remain strictly preset-configured in `MEDIA_PRESETS` TOML —
   never arbitrary URL query parameters.
2. **Optional non-destructive crop box on `media`:** add four optional
   normalised (`0.0..=1.0`) number fields to the built-in `media` schema:
   `crop_x`, `crop_y`, `crop_w`, and `crop_h`. Leaving them empty (or full
   frame `0, 0, 1, 1`) keeps the full original image.
3. **Composable crop + focal-point pipeline:** when a raster `media` record has
   a valid non-full crop rectangle, `MediaStore::variant` crops the original
   once into a content-keyed PNG under `{MEDIA_PATH}/originals/_crops/` using
   the `image` crate (already in `Cargo.lock`) and passes that cropped source
   to Murklet. Any configured `(focal_x, focal_y)` is remapped into the cropped
   coordinate space (`(focal - crop_origin) / crop_size`, clamped to `0..=1`)
   so focal-point gravity and CropBox compose cleanly. Deleting or purging a
   media record removes its `_crops/` entries alongside Murklet cache files.
4. **Admin Media editor UI:** enhance the existing image preview frame with a
   calm mode toggle (**Focal point** / **Crop box** + **Reset crop**), allowing
   editors to click for focal point or drag a rectangle for non-destructive
   cropping without mutating the uploaded original.

## Consequences

- Decoupled frontends receive a ready-to-use `variants.lqip` blurred
  placeholder URL alongside `thumb`, `card`, and `large`, plus `crop_x`,
  `crop_y`, `crop_w`, and `crop_h` in `asset_json` when set.
- Adding optional fields to `MEDIA_DEFINITION` is semantically compatible with
  existing databases and requires no data migration.
- `crates/application` promotes `image` (already a workspace dependency in
  `Cargo.lock`) from `[dev-dependencies]` to `[dependencies]` with `png`,
  `jpeg`, `webp`, and `gif` features enabled.
