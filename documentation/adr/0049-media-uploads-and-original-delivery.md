# ADR 0049: Media uploads and original delivery

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

[ADR 0012](0012-media.md) makes media records on the unified engine, and
[ADR 0048](0048-image-delivery-through-embedded-murklet.md) leaves derivative
generation to an embedded Murklet that is not available yet. Editors still
need to upload files, describe them and reference them from content. The
record engine, validation, relation fields and deletion rules of
[ADR 0040](0040-restrict-deletion-of-referenced-records.md) already exist.

## Options considered

### A built-in record type with protected file fields

- Benefits: relation fields, pickers, labels, the editor, GraphQL and
  reference checks work without new storage tables or APIs.
- Costs and risks: the file facts live in record data and must be protected
  from ordinary writes.

### A separate media table and API

- Benefits: file facts cannot be confused with editable data.
- Costs and risks: duplicates listing, editing, references and publication
  for a single type.

## Decision

The registry adds a built-in `media` collection and reserves its key. Its
editable fields are `title` (required), `alt`, `focal_x` and `focal_y`
(0 to 1). The file fields `filename`, `mime`, `bytes`, `width` and `height`
are set only by an upload; creating `media` through other writes is
rejected, and updates keep the stored values.

Authenticated editors upload one file at a time through the admin. The
server recognises the type from the file content and accepts JPEG, PNG,
GIF, WebP, AVIF, SVG and PDF up to `MEDIA_MAX_BYTES` (default 20 MiB). It
reads raster dimensions from the header, keeps the original unchanged under
`MEDIA_PATH/originals/{id}.{ext}` and publishes the record.

The original is public at `/media/{id}/original.{ext}` while the record is
published, with `X-Content-Type-Options: nosniff`; SVG responses add a
sandboxing Content Security Policy. Editors see every original through an
authenticated admin route. GraphQL documents expose `mediaUrl` for media
records. Deleting a record follows the reference rules and then removes its
original.

## Consequences

- `/media/{id}/{preset}.{ext}` remains reserved for Murklet derivatives.
- Files are stored on the local filesystem; S3-compatible storage follows
  with Murklet.
- Public originals are cached for an hour, so unpublishing can take that
  long to reach clients and CDNs.
- Replacing the file of an existing media record was not supported at first;
  [ADR 0098](0098-replace-a-media-file.md) adds it.
- A failed file removal after deletion leaves an orphaned file, never a
  dangling reference.
