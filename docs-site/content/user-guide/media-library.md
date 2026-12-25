+++
title = "Media library"
description = "Upload images and files, set focal points and non-destructive crop boxes, and manage alternative text."
weight = 3
+++

Open **Library → Media** (`/admin/media`) to browse, upload, and organise files.

## Uploading files

Drag and drop files directly onto the dropzone at the top of the Media library, or click to select from disk. Supported formats are JPEG, PNG, GIF, WebP, AVIF, SVG, PDF, Word (DOCX), Excel (XLSX), PowerPoint (PPTX), CSV and plain text. Seder recognises the format from the file's content, not its name. Files with macros, and legacy Office formats such as DOC, XLS and PPT, are refused. New uploads start as drafts until published.

Documents download when opened. Images show in place.

## Replacing a file

To correct a photo or a price list, open the media record, choose a **Replacement file** and select **Replace file**. The record, its public address and every place that uses it stay the same.

- The new file must be the same type as the old one: a JPEG replaces a JPEG.
- The replacement is a draft change. Visitors see the old file until you publish, and can keep seeing it for up to an hour afterwards because of caching.
- **Discard changes**, or restoring an earlier revision, brings the earlier file back.
- Title, alternative text, folder, focal point and crop are kept. Check the framing of the new image.
- Save any other edits first; replacing does not save them.

Earlier files stay on disk until the record is permanently deleted.

## Folders

Uploads can be grouped in folders, for example `pages/covers`. A folder has up to three
levels, each made of lowercase letters, digits, `-` and `_`. The Library lists the folders
in use; choose one to see its contents and any subfolders. A field in the content type
can set a folder, so that its uploads land there and its picker offers only that
folder's media. Folders group files for editors. They do not change where files are
stored or their addresses.

## Focal points, crop boxes, and derivatives

Open any image record to adjust its framing without modifying the uploaded original:

- **Alternative text (`alt`):** default description used by consuming applications. Rich-text image inserts can also set per-use alt text and captions.
- **Focal point:** in **Focal point** mode (the default), click on the image preview to mark the subject. Seder's embedded Murklet engine automatically crops aspect-ratio presets (`thumb`, `card`, or custom presets) around that focal point so portraits and key details are never cut off.
- **Crop box:** switch to **Crop box** mode and drag a rectangle over the image to trim unwanted edges non-destructively across every derivative preset (including the built-in blurred `lqip` placeholder). Click **Reset crop** at any time to return to the full original frame.

For custom preset configuration (`grayscale`, `blur`, `dpr`, custom breakpoints) and API response shapes, see [Media and Murklet image processing](@/developer-guide/media-and-murklet.md).

## Safe deletion

Seder checks both drafts and published snapshots before deleting a media record. If an image or file is still referenced by a collection field, typed block, or rich-text document, deletion is blocked with a clear list of referencing records.
