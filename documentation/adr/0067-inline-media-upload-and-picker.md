# ADR 0067: Inline media upload and picker in editorial fields

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

Editors currently have to leave the record editor, open `/admin/media`, upload
an asset, and then return to the record to search for that asset in an `image`,
`file`, or `richtext` field. That context switch breaks writing flow and makes
ordinary tasks such as adding an illustration to an article slower than in
reference CMSs.

Media assets are first-class records with their own lifecycle, MIME-type
validation, upload-only file facts and deletion protection (ADRs 0049–0051).
Any inline upload flow must preserve those guarantees without losing unsaved
edits in the host record.

## Options considered

### Option A: Keep media uploads exclusively in the Media Library

- Benefits: No extra UI or upload endpoint; media lifecycle stays visually
  separate.
- Costs and risks: Poor editorial ergonomics; editors lose context whenever a
  new image or file is needed while drafting.

### Option B: Embed multipart file uploads inside the record form submission

- Benefits: Works in a single HTML form post without JavaScript.
- Costs and risks: Mixes independent record lifecycles; partial failures leave
  orphaned files or lost form edits; does not work naturally inside ProseMirror
  rich-text image insertion or multi-item galleries.

### Option C: Shared inline media picker and upload drawer

- Benefits: Editors browse, search, upload and select assets in a shared
  slide-over drawer without leaving the record form or losing unsaved edits;
  reuses the existing media validation and storage service; supports `image`,
  `file`, galleries and `richtext` image insertion through one component.
- Costs and risks: Requires an authenticated JSON upload response mode with
  CSRF protection, kind filtering (`image` vs `file`) in both UI and server,
  and clear handling of draft vs published media status.

## Decision

Provide a shared inline media picker and upload drawer for `image`, `file` and
`richtext` fields (Option C).

The drawer uses a shared design-system drawer primitive from `admin::ui` and
exposes two tabs: choosing from the existing library (filtered to the allowed
asset kind) and uploading a new file. Uploads post with CSRF protection to an
authenticated admin media upload endpoint that runs the existing media
application service and returns structured JSON (`id`, `label`, `mime_type`,
`preview_url`, `status`) or field-level validation errors. On success, the
calling field or rich-text editor immediately inserts the asset ID and updates
its preview.

Without JavaScript, `image` and `file` fields keep their existing progressive
enhancement fallback (datalist-backed ID input plus a link to `/admin/media`).

## Consequences

- Media upload and picking share one drawer component across single fields,
  ordered galleries and rich-text image nodes.
- Uploading an asset from a draft record must make its publication state clear
  (and align with any future quick-publish or publish-alongside-host workflow).
- Depends on the shared drawer primitive in `crates/api/src/admin/ui.rs` and
  respects media permissions once ADR 0066 is implemented.
