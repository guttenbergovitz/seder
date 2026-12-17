# ADR 0086: Downloadable documents

- **Status:** Proposed
- **Date:** 2026-12-17

## Context

Articles and other content often link to files: PDFs, Word documents, spreadsheets.
Seder already has a built-in `media` type with uploads (ADR 0049) and a `file` field
that references media records. Two gaps remain:

- The accepted formats are fixed in code: JPEG, PNG, GIF, WebP, AVIF, SVG and PDF.
  Office documents and CSV are refused.
- Every field accepts every accepted format, and PDFs are served inline from the
  same origin as the admin interface.

Seder cannot guarantee that a file is safe. Signature checks and a scanner catch known
threats, not new exploits in PDF or Office parsers. The aim is to narrow what is
accepted, to stop served files running in Seder's origin, and to make the remaining
risk explicit.

## Decision

### Formats are a closed, known set

Each format is a `MediaKind` with a MIME type, an extension and a detection rule.
Detection reads the content, never the file name.

| Format | Detection | Default |
| --- | --- | --- |
| PDF | `%PDF-` prefix | on |
| DOCX, XLSX, PPTX | ZIP signature, then `[Content_Types].xml` identifies the main part | on |
| CSV, TXT | UTF-8 text with no NUL bytes | on |
| ODT, ODS, ODP | ZIP signature, then the `mimetype` entry | off |
| DOC, XLS, PPT | OLE2 signature | off |

Macro-enabled Office files (`vbaProject.bin` inside the package, or the `.docm`, `.xlsm`,
`.pptm` content types) are always refused. Legacy OLE2 formats stay off by default
because their parsers are a large attack surface.

### Fields declare what they accept

`file` and `image` fields accept an `accept` list:

```yaml
downloads:
  type: file
  accept: [pdf, docx]
```

- An unknown format name is a schema error at load time.
- A record that references a file outside the list is refused, with a message that
  names the accepted formats. Uploads are not tied to a field, so the check runs when
  the record is saved, not when the file is uploaded.
- Without `accept`, a `file` field keeps today's behaviour (every enabled format).
  An `image` field accepts image formats only.

### Documents download, they do not render

Images stay inline. Every other format is served with `Content-Disposition: attachment`,
`X-Content-Type-Options: nosniff`, and a `Content-Security-Policy: sandbox` header.
The filename in the header is escaped and stripped of path parts. SVG keeps its
existing sandbox.

### Optional malware scanning, fail closed

If `MEDIA_SCAN` names a ClamAV endpoint (`clamd://host:port` or a Unix socket), each
upload is scanned before it is stored as published. The media record is created in
`scanning` state, and it cannot be published until the scan returns clean. If the
scanner is unreachable or times out, the upload is refused. The scan result, the
scanner version and a SHA-256 of the stored bytes are kept on the record.

Without `MEDIA_SCAN`, uploads are accepted with the limits above, and the docs say so.

### Limits for archives

Parsing a ZIP-based format rejects a file that has more than 10 000 entries, more than
200 MiB of uncompressed data, or a compression ratio above 100:1. These limits protect
the parser against zip bombs. They are fixed in this ADR and are not configurable.

### Origin

Uploaded documents may be served from a separate origin set by `MEDIA_PUBLIC_URL`.
This is optional. Without it, the attachment and sandbox headers are the protection,
and the docs say so.

## Amendment (2026-12-17): where `accept` is enforced

Media uploads belong to the library, not to a field, so one file can serve several
fields. `accept` is therefore checked when a record references a media item, as image
fields already were. The schema rejects unknown format names and non-image names in
`image` fields at load time.

## Amendment (2026-12-17): `file` and `image` stay separate types

Both fields reference media items and share `accept`. `image` additionally requires an
image format, and rich text does the same. The types remain separate so that a schema
says what it means, and so that existing schemas do not change.

## Amendment (2026-12-17): scanning is synchronous

The scan runs inside the upload request, before anything is stored. A clean verdict
stores the file; anything else refuses it. A `scanning` state is therefore not needed,
and the record keeps no scan result or hash. Unreachable scanners refuse uploads, as the
decision above requires. The scanner's signature name is not shown to editors.

## Consequences

- Editors can attach the formats they use, and developers can restrict each field.
- Office files with macros cannot enter the system.
- Scanning is opt-in. An installation that needs it must run ClamAV, and a missing
  scanner blocks uploads rather than letting them through.
- Parsing ZIP-based formats adds code that must be tested against hostile input.
- Preview of Office documents is out of scope. Downloads only.

## Out of scope

- Converting documents to HTML or previews.
- Sanitising PDF or Office content inside the process. No reliable tool exists in the
  Rust ecosystem for this.
- Per-user or per-role format rules. The `accept` list is per field.
- Expiring download links and access control on files. Publication rules still apply.

## Implementation slices

1. `MediaKind` for the new formats, with detection tests, including hostile ZIP
   inputs and macro refusal.
2. `accept` on `file` and `image` fields: schema validation and upload checks.
3. Download headers and the `attachment` default for non-image formats, with tests on
   the response headers.
4. Optional ClamAV scanning with fail-closed behaviour and a `scanning` state.
5. Documentation: user guide for uploads, reference for `accept`, `MEDIA_SCAN` and
   `MEDIA_PUBLIC_URL`, troubleshooting entries.

Slice 1 is required before 2. Slice 3 is independent. Slice 4 is independent and can land
last. Slice 5 follows the others.
