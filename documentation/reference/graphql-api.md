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
| `predicates` | `[ContentPredicate!]` | none | Field predicates combined with AND. |
| `order` | `ContentOrder` | none | A field and an explicit `ASC` or `DESC` direction. Use separately from `sortBy` and `sortOrder`. |
| `referencesId` | `String` | none | A published target ID. Retains source documents with a direct reference to the target. |

### Published singleton

A singleton declared in the content schema can be read by type without knowing
its record ID:

```graphql
query {
  getSingleton(type: "project_settings") {
    id
    data
  }
}
```

The result is null until the record is published. Later draft edits do not
change the result until they are published. An unknown singleton type is an
error. Singleton creation and publication use the existing authorised content
mutations. See [ADR 0065](../adr/0065-singleton-records.md).

### Typed list queries

For a declared list of category references, use `CONTAINS` with the term ID:

```graphql
query ArticlesByCategory($term: JSON!) {
  listDocuments(
    type: "articles"
    options: {
      predicates: [{ field: "categories", operator: CONTAINS, value: $term }]
      order: { field: "title", direction: ASC }
      locale: "en"
      limit: 20
    }
  ) {
    id
    data
  }
}
```

`EQUAL` compares a scalar field with a JSON value of the field's type. For
example, an integer compares with `50`, and a single reference compares
with the target ID string. `CONTAINS` checks a string against the elements
of an ordered multi-reference, media or select field. `GREATER_THAN`,
`GREATER_OR_EQUAL`, `LESS_THAN` and `LESS_OR_EQUAL` compare a date,
datetime, integer or number field with a bound of its type ([ADR 0099](../adr/0099-dates-for-events.md)). Unknown fields and
incompatible operands return query errors. The legacy JSON equality
filter can be combined with the new predicates. All conditions must match.

Reads only include published snapshots. Locale and predicates apply
before pagination. Ties use ascending record ID in either direction.
With no sort field, order is ascending ID. Both query forms use the
same application service, which reads at most 10,000 published records
before applying locale and field conditions in memory. Storage-level
query planning remains future work. See
[ADR 0058](../adr/0058-shared-typed-content-queries.md).

### Inverse references

Use `referencesId` to find published records of the requested type that
refer to a published term or another published document:

```graphql
query ArticlesUsingTerm($termId: String!) {
  listDocuments(
    type: "articles"
    options: {
      referencesId: $termId
      order: { field: "title", direction: ASC }
      limit: 20
    }
  ) {
    id
    data
  }
}
```

The query checks declared references, including those inside sets,
collections and typed blocks. Plain strings have no reference semantics.
Each source appears once even when it refers to the target in several
fields. A missing or unpublished target yields an empty list. Source
records are matched against their published snapshots. Other query
conditions and pagination still apply. The snapshot scan uses the same
bound as other list queries. See
[ADR 0059](../adr/0059-inverse-content-references.md).

### Filtered relations

Relation fields can declare scalar eligibility rules on their target type.
Mutations take the target ID as before. A save or publication returns a
validation error if the ID no longer identifies a record that satisfies the
filter. Public reads continue to return the IDs in the published snapshot.
See [filtered record choices](contenttypes-yaml.md#filtered-record-choices).

### Taxonomy assignments

A type that declares `taxonomies: [topics]` has a `topics` field in document
data. Send an ordered list of term IDs, or a single ID when that field is
configured as a single relation. Published documents return the stored
assignments. Use `referencesId` to find documents that refer to a published
term. See the [schema reference](contenttypes-yaml.md#vocabularies).

### Vocabulary children

In an opt-in hierarchical vocabulary, the published term carries its
parent ID in `data.parent` when set. To get direct children, use an
`EQUAL` predicate on `parent` with the parent's ID. This works even if a
vocabulary has other relations between its terms. A flat vocabulary
can use its own ordinary fields. See the
[vocabulary configuration](contenttypes-yaml.md#vocabularies).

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

## Publication status

`status` is `draft`, `published` or `changed` for a caller who can read the
draft, and `null` for everyone else. `changed` reveals unpublished work, so
public reads never receive it. The REST API follows the same rule.

## Publication times

Documents expose `firstPublishedAt` and `lastPublishedAt` as RFC 3339 UTC
strings, or `null` before first publication
([ADR 0043](../adr/0043-system-publication-metadata.md)). Unpublishing keeps
`firstPublishedAt`. Records published before these fields existed take the
time their published revision was saved. `createdAt` and `updatedAt`
remain Unix-second strings for now.

## Publication schedule

`publicationSchedule(id)` requires a token that may publish the record and returns the
pending `publishAt` and `unpublishAt` times in RFC 3339 UTC, the scheduled
`revision`, the current `draftRevision` and `version`, and any `error` from a failed
scheduled publication. Pass `draftRevision` and `version` back when changing the schedule.
It also reports schedules for records that are not public yet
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

GraphQL create, update, delete and publish mutations require a personal API
token whose rights allow the action ([authentication](api-authentication.md)).
The legacy GRAPHQL_ADMIN_TOKEN is still accepted when it is configured.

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
