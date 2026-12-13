# ADR 0050: File and image fields

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

[ADR 0049](0049-media-uploads-and-original-delivery.md) adds the built-in
`media` type, which `relation` fields can already target. A plain relation
cannot say that a value must be an image, has no list limit, and leaves
themes and API clients to look up each referenced media record for its URL
and alternative text.

## Options considered

### Options on `relation`

- Benefits: no new field types.
- Costs and risks: `to: media` plus image and limit options read poorly and
  apply to only one target.

### Dedicated `file` and `image` fields

- Benefits: the schema states intent; the editor can offer only images and
  show thumbnails; API clients get resolved assets.
- Costs and risks: two more field types in every exhaustive field match.

## Decision

Add `file` and `image` field types with `required`, `multiple` and, for
lists, `limit` (1 to 100, default 100). Values are a media record ID, or an
ordered array of IDs, exactly like relation values, so storage reference
checks and the deletion rules of
[ADR 0040](0040-restrict-deletion-of-referenced-records.md) apply. Writes
reject `image` values whose media original is not an image; a media item's
type is fixed at upload, so the check is made when the value is saved.

The editor uses the record picker with media thumbnails; image fields
search images only. GraphQL documents expose `assets`, the published media
they reference with URL, MIME type, title, alternative text, dimensions and
focal point. Theme templates receive the same descriptions as `assets`,
keyed by media ID, with draft previews pointing at the authenticated
original. Stored values keep IDs only, so they are identical across content
locales.

## Consequences

- Removing a media item still fails while content references it.
- Image-only search filters after a 50-record scan, so a query can show
  fewer images than exist; a kind filter in the service query is the
  upgrade.
- `relation` fields may still target `media` for any file.
