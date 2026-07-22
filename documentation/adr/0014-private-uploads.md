# 14. Private storage for form uploads

- Status: accepted
- Date: 2026-07-22
- Amends: ADR 0010 (upload handling), ADR 0012 (public URL assumption)

## Context

ADR 0010 stored form-uploaded files "via the media layer", and ADR 0012
serves media at public immutable URLs. Review identified two defects:
uploads from anonymous users (CVs, payment confirmations) would pollute the
editorial media library, and — worse — would be publicly downloadable,
leaking PII.

## Decision

A **private storage zone**, separate from the media library:

- Form uploads land in a dedicated area of the storage driver
  (`private/submissions/{form_key}/…`), never in the media namespace.
- No public URL exists. Files are served only through an authenticated,
  authorised endpoint bound to the submission
  (`/admin/submissions/{id}/files/{n}`), streamed by the application.
- Lifecycle follows the submission: retention deletion removes the files;
  the files never appear in the media library UI.
- The media library remains editorial-only: uploads there require
  authentication by definition.

## Consequences

- Storage drivers must support a private prefix without public exposure;
  for S3 this is a bucket policy matter, documented in
  `guides/deployment-aws.md`.
- The `file` field type in forms cannot reuse media-library references;
  submission file values store a private path, not a media record ID.
  `reference/forms-yaml.md` is updated accordingly.
