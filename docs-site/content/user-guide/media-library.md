+++
title = "Media library"
description = "Upload images and files, set focal points and non-destructive crop boxes, and manage alternative text."
weight = 3
+++

Open **Library → Media** (`/admin/media`) to browse, upload, and organise files.

## Uploading files

Drag and drop files directly onto the dropzone at the top of the Media library, or click to select from disk. Supported formats include JPEG, PNG, GIF, WebP, AVIF, SVG, and PDF. New uploads start as drafts until published.

## Focal points, crop boxes, and derivatives

Open any image record to adjust its framing without modifying the uploaded original:

- **Alternative text (`alt`):** default description used by consuming applications. Rich-text image inserts can also set per-use alt text and captions.
- **Focal point:** in **Focal point** mode (the default), click on the image preview to mark the subject. Seder's embedded Murklet engine automatically crops aspect-ratio presets (`thumb`, `card`, or custom presets) around that focal point so portraits and key details are never cut off.
- **Crop box:** switch to **Crop box** mode and drag a rectangle over the image to trim unwanted edges non-destructively across every derivative preset (including the built-in blurred `lqip` placeholder). Click **Reset crop** at any time to return to the full original frame.

For custom preset configuration (`grayscale`, `blur`, `dpr`, custom breakpoints) and API response shapes, see [Media and Murklet image processing](@/developer-guide/media-and-murklet.md).

## Safe deletion

Seder checks both drafts and published snapshots before deleting a media record. If an image or file is still referenced by a collection field, typed block, or rich-text document, deletion is blocked with a clear list of referencing records.
