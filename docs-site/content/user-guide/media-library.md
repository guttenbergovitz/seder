+++
title = "Media library"
description = "Upload images and files, set focal points, and manage alternative text."
weight = 3
+++

Open **Library → Media** (`/admin/media`) to browse, upload, and organise files.

## Uploading files

Drag and drop files directly onto the dropzone at the top of the Media library, or click to select from disk. Supported formats include JPEG, PNG, GIF, WebP, AVIF, SVG, and PDF. New uploads start as drafts until published.

## Focal points and derivatives

Open any image record to set:

- **Alternative text (`alt`):** default description used by consuming applications. Rich-text image inserts can also set per-use alt text and captions.
- **Focal point:** click on the image preview to mark the subject. Seder's embedded Murklet engine automatically crops derivative presets (`/media/{id}/{preset}.webp`) around that focal point so portraits and key details are never cut off. For custom preset configuration and API response shapes, see [Media and Murklet image processing](@/developer-guide/media-and-murklet.md).

## Safe deletion

Seder checks both drafts and published snapshots before deleting a media record. If an image or file is still referenced by a collection field, typed block, or rich-text document, deletion is blocked with a clear list of referencing records.
