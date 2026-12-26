# ADR 0098: Replace the file of a media record

- **Status:** Accepted
- **Date:** 2026-12-25

## Context

[ADR 0049](0049-media-uploads-and-original-delivery.md) leaves replacement
unsupported: to correct a photo or a price list, an editor uploads a new
record and repoints every reference. A replacement has to keep the record,
its references and its public address.

The original is stored as `originals/{id}.{ext}`, one file per record, while
the record itself keeps a draft and a published snapshot, each with its own
`sha256`, size and dimensions. Writing over the file would change what the
public sees before anything is published.

## Options considered

### Option A: overwrite the stored file

- Benefits: smallest change; no new file naming.
- Costs and risks: the change is public at once, without publication or
  approval; the previous file is lost, so discarding a draft or restoring a
  revision points at content that no longer exists.

### Option B: keep one file per content, named by checksum

A replacement is stored as `originals/{id}-{sha256}.{ext}` and the draft
records its `sha256`. Each snapshot reads the content it names.

- Benefits: replacement is an ordinary draft change, published, approved,
  discarded and restored like any other. Derivative caches are keyed by
  source path, so a new file needs no purge on publication.
- Costs and risks: earlier files take disk space; deletion must remove all of
  a record's files.

## Decision

Option B.

- An editor with permission to update media replaces the file from the media
  editor. The upload passes the same type, size, dimension and malware checks
  as a new one.
- The new file must have the same media type as the old one, so the public
  address `/media/{id}/original.{ext}` does not change.
- The replacement changes the draft only. It reaches the public when the
  record is published.
- Title, alternative text, folder, focal point and crop are kept. The editor
  is told to check the framing.
- Earlier files are kept while the record exists, including in the Trash, and
  are removed when it is permanently deleted.
- Uploads are still stored as `originals/{id}.{ext}`, so nothing moves on
  upgrade and an older release can read them. Such a file is served for a
  checksum only after its content matches it, and is then linked under the
  checksum name.

## Consequences

- Public originals are cached for an hour (ADR 0049), so a published
  replacement can take that long to reach clients and CDNs.
- Storage grows with every replacement. Pruning old files is not part of this
  decision.
- Backups and S3 buckets hold several files per record.
- A local original that was changed outside Seder no longer matches its
  recorded checksum and is not served. S3 already refused such a file.
- An older release serves the originally uploaded file of a replaced record.
- A site built by copying media to static files must rebuild to pick up the
  new file.
