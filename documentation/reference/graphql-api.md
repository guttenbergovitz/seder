# GraphQL API: documents

**Status:** This describes the current `listDocuments` query contract. The
API is exposed at `/graphql`.

## Query

`type` is required. Optional filtering, locale, sorting and pagination are
grouped in the `ListDocumentsOptions` input object:

```graphql
query {
  listDocuments(
    type: "articles"
    options: {
      filter: "{\"published\":true}"
      locale: "en"
      sortBy: "published_at"
      sortOrder: "desc"
      limit: 10
      offset: 0
    }
  ) {
    id
    type
    data
  }
}
```

The options fields are all optional:

| Field | Type | Default | Behaviour |
| --- | --- | --- | --- |
| `filter` | `String` | none | A JSON object with equality conditions on record fields. |
| `locale` | `String` | none | Retains records with the requested locale. |
| `sortBy` | `String` | none | Field used for ordering. |
| `sortOrder` | `String` | `asc` | `asc` sorts ascending; other values currently sort descending. |
| `limit` | `Int` | `10` | Maximum number of records returned; values are capped at 100. |
| `offset` | `Int` | `0` | Number of matching records skipped before returning records. |

Omitting `options` preserves those defaults. Reads return published snapshots only. Filtering, sorting, locale and pagination use the shared application service. It validates field names against the registry, reads at most 10,000 published records for an operation, then filters, sorts and paginates them in memory. Locale filtering currently happens after pagination, so a page can contain fewer than `limit` records. This bound is intended for the first editorial slice; a storage-level query plan is future work.

### Table grids

`tableGrid(table: JSON!)` expands a table node from rich text or a `table`
field into rows of equal length. Each `TableSlot` names its source cell at
`table.content[row].content[cell]`; a merged cell fills every position it
covers, with `origin: true` only at its top-left position, and `header`
marks header cells. Invalid tables return an error with the failing path
([ADR 0053](../adr/0053-tables-in-rich-text-and-the-table-field.md)).

```graphql
query ($table: JSON!) {
  tableGrid(table: $table) { row cell origin header }
}
```

### Read-time scalar values

The `data` object on a GraphQL document includes resolved scalar
[fallbacks](contenttypes-yaml.md#read-time-field-fallbacks).
The `derivedFields` array lists the top-level keys supplied at read time.
An explicit override takes precedence and is omitted from `derivedFields`.
Filters and sorting in `listDocuments` use the resolved values.

### SEO metadata

For opted-in types, `data.seo` contains the resolved metadata, and
`seoOverriddenFields` lists the explicit keys in the requested snapshot.
For example, a write with `seo: {title: "Harbour notes", noindex: true}`
stores those two overrides. Other SEO properties follow their sources.
A blank or null override clears that key. See the
[SEO preset reference](contenttypes-yaml.md#seo-preset).

## Publication times

Documents expose `firstPublishedAt` and `lastPublishedAt` as RFC 3339 UTC
strings, or `null` before first publication
([ADR 0043](../adr/0043-system-publication-metadata.md)). Unpublishing keeps
`firstPublishedAt`. Records published before these fields existed take the
time their published revision was saved. `createdAt` and `updatedAt`
remain Unix-second strings for now.

## Publication schedule

`publicationSchedule(id)` requires the write bearer token and returns the
pending `publishAt` and `unpublishAt` times in RFC 3339 UTC, the scheduled
`revision` and any `error` from a failed scheduled publication. It also
reports schedules for records that are not public yet
([ADR 0047](../adr/0047-scheduled-publication.md)).

## Media

Media records are documents of type `media`. `mediaUrl` returns the path of
the original, `/media/{id}/original.{ext}`, for media documents and `null`
otherwise. The path serves the file while the record is published.
Every document also exposes `assets`, the published media it references
through `file`, `image` or relation fields and rich text image nodes. Each asset has `id`, `url`,
`mime` and, when known, `title`, `alt`, `filename`, `width`, `height`,
`focal_x` and `focal_y`. Raster images also have `variants`, WebP URLs
keyed by preset name, such as `/media/{id}/card.webp`
([ADR 0052](../adr/0052-media-derivative-urls-and-presets.md)). `data` keeps the referenced IDs in their saved
order ([ADR 0050](../adr/0050-file-and-image-fields.md)).
`createDocument(type: "media")` is rejected; upload files through the admin
([ADR 0049](../adr/0049-media-uploads-and-original-delivery.md)). Updates can
change `title`, `alt`, `focal_x` and `focal_y`; the file fields keep their
uploaded values.

## Content mutations

GraphQL create, update, delete and publish mutations require the configured
GRAPHQL_ADMIN_TOKEN as a Bearer token. If the setting is absent or empty, all
content mutations are disabled. The API does not issue tokens in this slice.

Create and update retain their previous immediate-publication behaviour by
default. Pass publish: false to save a draft. Publishing moves the public
pointer to the latest revision; edits to a published record do not change the
public snapshot until the draft is published. Admin forms always save drafts.

Reusable components are records of a type declared under `components`.
They use the same document queries and mutations. Host data keeps its
original reference entries, such as `{"type":"cta","ref":"signup-cta-id"}`.
Clients composing their own pages can read published component records by ID.
Hosted page templates receive the resolved fields separately.

`deleteDocument(id: ...)` checks declared relations in other records'
current documents and published snapshots. A reference blocks deletion and
produces a GraphQL error giving the referring record ID, type, version and
field path. Remove or replace the reference and publish the corrected version
if a snapshot still uses it. An inactive revision or a self-reference does
not block deletion. Successful deletion returns `true`; a missing record
returns `false`. See [ADR 0040](../adr/0040-restrict-deletion-of-referenced-records.md).
