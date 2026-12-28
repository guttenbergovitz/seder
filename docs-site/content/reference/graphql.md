+++
title = "GraphQL"
description = "Reference for the /graphql endpoint: queries, mutations, input and output types, authorisation rules and error behaviour."
weight = 3
+++

Seder serves GraphQL at `/graphql`. It exposes the same content as the REST API, with
the same validation and the same permissions. Use it when a client prefers to ask for
exactly the fields it needs.

Examples use `http://127.0.0.1:3000`. Replace it with your own origin.

## Authorisation

| Operation | Credential | What it sees |
| --- | --- | --- |
| Queries | None | Published records only. |
| Mutations | `Authorization: Bearer <token>` | Requires a personal API token whose role allows the write. |

A mutation without a valid token returns the error `Bearer token with content write
access required`. A token whose role denies the action returns the same kind of error
for that action.

A legacy `GRAPHQL_ADMIN_TOKEN`, if set, is still accepted for writes. New integrations
should use personal tokens, which carry an owner and a role. See
[Accounts, roles and permissions](@/user-guide/accounts-and-roles.md).

{% notice() %}
Queries never return drafts, even with a token. For draft content, use the REST API with
`draft=true`, or the MCP `get_record` tool. See [REST API: reading one record](@/developer-guide/rest-api.md#reading-one-record).
{% end %}

## Queries

| Field | Arguments | Returns |
| --- | --- | --- |
| `listDocuments` | `type: String!`, `options: ListDocumentsOptions` | `[Document!]!` |
| `getDocument` | `id: String!`, `locale: String` | `Document` |
| `getDocumentBySlug` | `type: String!`, `slug: String!`, `locale: String` | `Document` |
| `getLocalizedDocument` | `baseId: String!`, `locale: String!` | `Document` |
| `getSingleton` | `type: String!`, `locale: String` | `Document` |
| `searchDocuments` | `query: String!`, `type: String`, `locale: String`, `limit: Int`, `offset: Int`, `autocomplete: Boolean` | `[SearchDocumentHit!]!` |
| `validateDocument` | `type: String!`, `data: JSON!` | `ValidationResult!` |
| `tableGrid` | `table: JSON!` | `[TableSlot!]!` |
| `publicationSchedule` | `id: String!` | `PublicationSchedule` |

For a [former slug](@/developer-guide/rest-api.md#former-slugs), `getDocumentBySlug` returns the
record it used to lead to. Compare the slug in `data` with the one you asked for to redirect a
visitor.

`getLocalizedDocument` returns the published translation of a record, and the record in its default
language when there is none. `getDocument` with `locale` follows the type's `public_fallback` instead,
so it may return `null`.

`publicationSchedule` returns the scheduled publish and unpublish times of a record, the
revision and `version` the schedule applies to, and the last scheduling error, if any.
Pass `revision` and `version` back when you change the schedule. See
[ADR 0085](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0085-editorial-approval-and-scheduled-revisions.md).

### `listDocuments` options

`ListDocumentsOptions` is an input object. Every member is optional.

| Member | Type | Meaning |
| --- | --- | --- |
| `filter` | `String` | A JSON object. Each key is a field, and each value is matched exactly. |
| `locale` | `String` | Locale to read. |
| `sortBy` | `String` | Field to sort by. Used with `sortOrder`. |
| `sortOrder` | `String` | `asc` (default) or `desc`. Used with `sortBy`. |
| `order` | `ContentOrder` | Field and direction in one value. Cannot be combined with `sortBy` or `sortOrder`. |
| `limit` | `Int` | Records to return. |
| `offset` | `Int` | Records to skip. |
| `predicates` | `[ContentPredicate!]` | Conditions, combined with AND. |
| `referencesId` | `String` | Only records that reference this ID. |

`ContentOrder` has `field: String!` and `direction: SortDirection!`, where
`SortDirection` is `ASC` or `DESC`.

`ContentPredicate` has `field: String!`, `operator: PredicateOperator!` and
`value: JSON!`. `PredicateOperator` is `EQUAL`,
`CONTAINS`, `GREATER_THAN`, `GREATER_OR_EQUAL`, `LESS_THAN` or `LESS_OR_EQUAL`. The operators match the
REST predicates described in [REST API: predicates](@/developer-guide/rest-api.md#predicates).

```graphql
{
  listDocuments(
    type: "articles"
    options: { order: { field: "rank", direction: DESC }, limit: 5 }
  ) {
    id
    data
  }
}
```

Filtering and sorting run in memory over the published records of the type, and the
offset and limit apply afterwards. See [REST API: sorting and filtering](@/developer-guide/rest-api.md#sorting-and-filtering).

## Mutations

| Field | Arguments | Returns | Effect |
| --- | --- | --- | --- |
| `createDocument` | `type: String!`, `data: JSON!`, `locale: String`, `baseId: String`, `publish: Boolean` | `Document!` | Creates a record. Omitting `publish` saves a draft only. |
| `updateDocument` | `id: String!`, `data: JSON!`, `publish: Boolean`, `expectedRevision: Int` | `Document!` | Saves a new draft revision. Fields you omit keep their values; `null` clears a field. With `expectedRevision`, the update is refused if the draft has moved on. Omitting `publish` saves a draft only. |
| `deleteDocument` | `id: String!` | `Boolean!` | Moves the record to the Trash. |
| `publishDocument` | `id: String!`, `expectedRevision: Int` | `Boolean!` | Publishes the current draft. With `expectedRevision`, the publish is refused unless the draft is still at that revision. |
| `unpublishDocument` | `id: String!` | `Boolean!` | Unpublishes the record. Needs the Publish grant on the record, as REST does. |
| `requestReview` | `id: String!` | `Boolean!` | Sends the draft for editorial review. Needs a request-review grant on the record. The review is bound to the draft's current revision. |
| `decideReview` | `id: String!`, `decision: ReviewDecisionInput!`, `note: String` | `Boolean!` | Approves or rejects the pending review. Reviewers cannot decide on their own request. Approving a type that publishes on approval also needs the Publish grant. |
| `setPublicationSchedule` | `id: String!`, `input: PublicationScheduleInput!` | `PublicationSchedule!` | Sets or clears the schedule of a draft. Times are RFC 3339 in UTC; omit both to clear. A stale `revision` or `version` is refused. |
| `saveTranslation` | `id: String!`, `locale: String!`, `data: JSON!`, `publish: Boolean` | `Document!` | Saves a translation. |
| `publishTranslation` | `id: String!`, `locale: String!` | `Boolean!` | Publishes one locale. |
| `unpublishTranslation` | `id: String!`, `locale: String!` | `Boolean!` | Unpublishes one locale. |
| `deleteTranslation` | `id: String!`, `locale: String!` | `Boolean!` | Removes one translation. |

`publish: true` on `createDocument`, `updateDocument` or `saveTranslation` publishes in
the same call. Publishing checks the same rules as the REST API, including required
fields.

**Publish defaults.** No interface publishes unless asked. `createDocument` and
`updateDocument` save a draft when `publish` is omitted, as REST and MCP do (ADR 0088).

**Save, then publish.** A save is kept even when the publish after it fails. The error
names the saved revision. Retry with `publishDocument(id, expectedRevision: <that revision>)`.
The REST API reports the same case as `Draft saved, not published` with a
`saved_revision` field, and its publish endpoint accepts `If-Match` for the same check.

**Limits.** A query nested deeper than 12 levels, or costlier than 2000 by the complexity
count, is refused before it runs. Aliased fields count, so repeating one expensive field
under many aliases does not get around the limit. A `listDocuments` or
`searchDocuments` field costs its effective `limit` times its selection (so
`limit: 100` with `{ id }` costs 100), and `assets` costs 10 per document. A page
asking for many rows is priced as those rows.

## Types

### `Document`

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | `String!` | Record ID. |
| `revision` | `Int!` | Draft revision. Pass it back as `expectedRevision` to refuse a stale write or publish. |
| `type` | `String!` | Type key. |
| `data` | `JSON!` | Field values. See [Field types](@/developer-guide/field-types.md). |
| `derivedFields` | `[String!]!` | Values filled from a fallback rather than stored. |
| `seoOverriddenFields` | `[String!]!` | SEO values set by an editor. |
| `createdAt`, `updatedAt` | `String!` | Unix time in seconds, as a string. |
| `locale` | `String` | Locale of this record. |
| `baseId` | `String` | Base record of a translation. |
| `requestedLocale` | `String` | Locale asked for. |
| `resolvedLocale` | `String` | Locale actually returned, after fallback. |
| `fieldLocales` | `JSON!` | Locale of each field value. |
| `alternates` | `[DocumentAlternate!]!` | Other locales, with `locale`, `slug` and `isDefault`. |
| `constants` | `JSON!` | Values from `constants:` in the schema. |
| `assets` | `[JSON!]!` | Resolved media references. |
| `mediaUrl` | `String` | URL of the media item, where the record is one. |
| `firstPublishedAt`, `lastPublishedAt` | `String` | Publication times. |
| `status` | `String` | `draft`, `published` or `changed`. `null` unless the caller can read the draft. |

### `ValidationResult`

`valid: Boolean!` and `errors: [FieldError!]!`. A `FieldError` has `path: String!` and
`message: String!`. `validateDocument` runs the same validation as a save, and writes
nothing.

### `SearchDocumentHit`

`id`, `type`, `locale`, `title`, `slug`, `snippet`, and `rank: Float!`. Only
published records are indexed.

### `PublicationSchedule`

`publishAt`, `unpublishAt`, `revision` and `error`, all optional strings, and
`draftRevision` and `version`, which are always set. `draftRevision` is the draft's current
revision: pass it back as `input.revision` when changing the schedule, with `version`.
`revision` is the revision a scheduled publish will publish. `error` holds the reason a
scheduled action could not run, for example a rule the content no longer meets.

### `TableSlot`

`row`, `cell`, `origin` and `header`. `tableGrid` returns one slot per position of a
table with merged cells, so that a client can draw a rectangular grid. `origin` is true
for the cell that holds the content.

## Errors

GraphQL returns errors in the standard `errors` array, with `message`, `locations` and
`path`. Validation failures on mutations are reported as errors with the reason in
`message`. A query for a record that does not exist returns `null` for that field, not
an error.

```json
{
  "data": null,
  "errors": [
    { "message": "Bearer token with content write access required", "path": ["publishDocument"] }
  ]
}
```

A request for an unknown field fails validation before any resolver runs.

## Introspection, pagination, error codes, and SDL export

GraphQL introspection is available, and `seder codegen graphql --out ./schema.graphql`
exports the deterministic GraphQL SDL offline for `graphql-codegen` and CI diffing.
Use `listDocumentsPage` and `searchDocumentsPage` to receive `{ items, hasNext }`.
`listDocumentsPage` also has `total`, the number of records that match the options whatever
`limit` and `offset`; it is counted only when the query selects it. Branch on `error.extensions.code` (`BAD_USER_INPUT`, `UNAUTHENTICATED`, `FORBIDDEN`,
`NOT_FOUND`, `CONFLICT`, `INTERNAL_SERVER_ERROR`). See the
[CLI reference](@/reference/cli.md#seder-codegen).
