+++
title = "REST API"
description = "Complete reference for the /api/v1 REST interface: authentication, listing and filtering, reads, writes, publishing, revisions, translations, previews, search, forms, audit and errors."
weight = 5
+++

Seder's REST API lives under `/api/v1`. It serves published content to anyone, and
lets authorised clients read drafts and write content. Everything it does is also
available to the admin interface, and enforced by the same policy engine, so the
rules described in [Accounts, roles and permissions](@/user-guide/accounts-and-roles.md)
apply here without exception.

Examples use `http://127.0.0.1:3000`. Replace it with your own origin.

## Authentication

| Request | Credential |
| --- | --- |
| Read published content, search, forms | None. |
| Read drafts, write, publish, read the audit log, mint previews | `Authorization: Bearer <token>`. |

Create a personal API token under **My account** (`/admin/account`). Tokens have the
form `seder_` followed by 64 hexadecimal characters. Seder shows the token once. It
stores a SHA-256 hash of it and cannot show it again. Revoke a token there at any
time. A revoked or expired token stops working on the next request.

A token acts as its owner, and can be limited to a role. It may then do only what both
the owner and that role may do. Field and ownership rules apply in full. A request with
an invalid, revoked or expired token returns `401`. A request that is not allowed
returns `403`, and the message names the role of a limited token:
`Token role 'viewer' does not permit this action on 'articles'.` See
[Personal API tokens](@/user-guide/accounts-and-roles.md#personal-api-tokens).

## Content types and addressing

Each collection, singleton, taxonomy and component is addressed by its key from the
schema. Media items are the built-in `media` type. Unknown keys return `404`.

Records are addressed in three ways:

- by ID, the 32-character hexadecimal string Seder assigns: `/content/articles/{id}`,
- by slug, within a locale: `/content/articles/by-slug/{slug}`,
- as a singleton, by type only: `/singletons/site`.

## Record representation

Every record is returned in one envelope:

```json
{
  "id": "c819efc284a77b319683362ef19fa3bb",
  "type": "articles",
  "data": {
    "title": "Harbour notes",
    "slug": "harbour-notes",
    "featured": true,
    "rank": 5,
    "body": { "type": "doc", "content": [] },
    "seo": {
      "title": "Harbour notes",
      "description": "A short one",
      "canonical": "/articles/c819efc284a77b319683362ef19fa3bb",
      "noindex": false,
      "nofollow": false,
      "og_title": "Harbour notes",
      "og_description": "A short one"
    }
  },
  "derived_fields": [],
  "seo_overridden_fields": [],
  "created_at": "1797460409",
  "updated_at": "1797460409",
  "constants": {}
}
```

| Member | Meaning |
| --- | --- |
| `id` | Record ID. |
| `type` | Type key. |
| `data` | Field values, in the shape described in [Field types](@/developer-guide/field-types.md). |
| `derived_fields` | Names of values that were filled in from a fallback rather than stored. |
| `seo_overridden_fields` | SEO values that an editor set, rather than the derived default. |
| `created_at`, `updated_at` | Unix time in seconds, as a string. |
| `constants` | Values from `constants:` in the schema. |
| `locale`, `resolved_locale`, `requested_locale`, `field_locales`, `alternates` | Present when localisation is configured. |
| `_expanded` | Present when `expand` was requested. |

{% notice() %}
Timestamps are Unix seconds, sent as strings, for example `"1797460409"`. The
generated OpenAPI document describes them as RFC 3339 `date-time` strings. Use the
value as an integer after parsing it. This difference is tracked as a documentation
fix.
{% end %}

## Listing published records

```http
GET /api/v1/content/{type}
```

Returns published records of one type. Drafts are never listed here.

| Parameter | Default | Meaning |
| --- | --- | --- |
| `limit` | `10` | Records to return, from `1` to `100`. Other values are refused with `400`. |
| `offset` | `0` | Records to skip. |
| `sort` | unset | Field to sort by. Prefix with `-` for descending order. The field must exist on the type. |
| `filter` | unset | A JSON object. Each key must be a field of the type, and each value is matched exactly. |
| `predicates` | unset | A JSON array of conditions, described below. |
| `references_id` | unset | Only records that reference this record ID. |
| `locale` | default locale | Locale to read. |
| `expand` | unset | Relations to include, described in [Expansion](#expansion). |
| `total` | `false` | `true` adds `meta.total`, the number of matches, described below. |

```sh
curl "http://127.0.0.1:3000/api/v1/content/articles?limit=5&sort=-rank&filter=%7B%22featured%22%3Atrue%7D"
```

The response contains the items and a `meta` object:

```json
{
  "items": [ { "id": "…", "type": "articles", "data": { } } ],
  "meta": { "limit": 5, "offset": 0, "count": 1, "has_next": false }
}
```

`count` is the number of items in this page, not the total. `has_next` is `true` when
another page exists; page through a list with `offset`, and stop when it is `false`.

To show a page count, or "37 events in May", add `total=true`. `meta.total` is then the number
of records that match the filters and predicates, whatever `limit` and `offset`; with
`draft=true`, the records you may read. Counting reads every match, so ask only when you show
it. The page and the total are read separately, so a publication in between can make them
differ for that one response.

```sh
curl "http://127.0.0.1:3000/api/v1/content/events?limit=10&total=true"
```

When more than one page exists (or `offset > 0`), paginated list endpoints
(`GET /api/v1/content/{type}`, `GET /api/v1/search`, and `GET /api/v1/audit`) also
emit an **RFC 8288 `Link`** header with standard `rel="first"`, `rel="prev"`, and
`rel="next"` relations preserving all non-pagination query parameters:

```http
Link: </api/v1/content/articles?sort=title&limit=5&offset=0>; rel="first", </api/v1/content/articles?sort=title&limit=5&offset=5>; rel="next"
```

### Predicates

Each predicate is an object with `field`, `operator` and `value`:

| Operator | Accepted on | Matches when |
| --- | --- | --- |
| `eq` or `equal` | a scalar field (`text`, `slug`, `integer`, `number`, `boolean`, `date`, `datetime`, `select` with one value, `email`, `url`) | the stored value equals `value` |
| `contains` | a `relation`, `file` or `image` field with `multiple: true`, or a `select` with `multiple: true` | the array contains `value` |
| `gt`, `gte`, `lt`, `lte` | a `date`, `datetime`, `integer` or `number` field | the stored value is above, at least, below or at most `value` |

A bound is written like a value of the field. Times compare as instants, so a bound may carry
any UTC offset. A record with no value is in no range. All predicates must match, so events that
overlap May are those that start before 1 June and end on or after 1 May:

```sh
curl -G "http://127.0.0.1:3000/api/v1/content/events" \
  --data-urlencode 'predicates=[{"field":"starts_on","operator":"lt","value":"2027-06-01"},{"field":"ends_on","operator":"gte","value":"2027-05-01"}]' \
  --data-urlencode 'sort=starts_on'
```

```sh
curl -G "http://127.0.0.1:3000/api/v1/content/articles" \
  --data-urlencode 'predicates=[{"field":"status_choice","operator":"eq","value":"final"}]'
```

Predicates against a field that does not exist, or with an operator the field does not
support, return `400` with the reason.

### Sorting and filtering

Sorting and filtering run on the published records of the type, and pagination is applied
after both. The database does the work when the fields involved are public as stored. It runs
in memory when they are hidden from the public or filled by a fallback, and for some localised
lists. Two consequences follow:

- In memory, the whole type is read before the page is cut. Keep types with very large
  record counts behind an index or a dedicated endpoint.
- `filter` compares the stored value exactly. It does not match inside arrays. Use
  `predicates` with `contains` for that.

## Reading one record

| Request | Returns |
| --- | --- |
| `GET /api/v1/content/{type}/{id}` | The published record with this ID. |
| `GET /api/v1/content/{type}/by-slug/{slug}` | The published record with this slug, in the requested locale. |
| `GET /api/v1/singletons/{type}` | The published singleton. |

All three accept `locale`, `expand` and `format`. Reading by ID and reading a singleton also accept
`draft`.

| Parameter | Meaning |
| --- | --- |
| `draft=true` | Returns the current draft instead of the published version. Requires a token with read access. Responses are `Cache-Control: private, no-store`. |
| `format=markdown` | Returns Markdown with YAML front matter. The same as `Accept: text/markdown`. |

A record that is not published returns `404`, unless `draft=true` is used with a
token that can read it.

### Former slugs

When a record is published with another slug, or unpublished, Seder remembers the slug it had. A
request for a former slug answers `307` with the present address in `Location`, and keeps the query
parameters. `fetch` follows it, so an old link keeps working without any change in your site.

Until your site redirects too, the page has two addresses. To send visitors to the present one:

```js
const response = await fetch(`${api}/content/pages/by-slug/${slug}`);
const page = await response.json();
if (response.redirected) return redirect(301, `/${page.data.slug}`);
```

A site that is built in advance reads all pairs at once:

```http
GET /api/v1/redirects?type=pages&locale=de
```

```json
{
  "items": [
    {
      "type": "pages",
      "id": "c819efc284a77b319683362ef19fa3bb",
      "locale": "de",
      "from": "preise",
      "to": "preisliste"
    }
  ],
  "meta": { "limit": 100, "offset": 0, "count": 1, "has_next": false }
}
```

| Parameter | Meaning |
| --- | --- |
| `type` | One content type. Without it, every type that can be read by slug. |
| `locale` | The pairs that hold for requests in this language. Without it, each pair in its own language. |
| `limit`, `offset` | Page size from 1 to 100, by default 100, and the number of pairs to skip. |

- A slug in use always wins. When another record publishes a former slug, the slug leads to that
  record.
- A former slug works while its record is public in that language and still has a slug of its own
  there. Otherwise it answers `404`, like an unknown one.
- A former slug belongs to its language: a German one does not answer an English request.
- Slugs that were only in a draft are not remembered. A slug field hidden from the public never
  redirects and is not listed.
- The `307` is temporary on purpose, because the slug may be used again.

### Markdown

```sh
curl -H "Accept: text/markdown" "http://127.0.0.1:3000/api/v1/content/articles/by-slug/harbour-notes"
```

The Markdown view carries the record as YAML front matter and a deterministic body,
with a SHA-256 content hash in `X-Seder-Content-Hash` and the revision in
`X-Seder-Revision`. `Vary: Accept` is set so that caches keep the two forms apart.
Rich text images appear with their `/media/…` address while they are published, also in
a draft.

### Expansion

`expand` replaces relation IDs with the related records, placed under `_expanded`:

```sh
curl "http://127.0.0.1:3000/api/v1/content/articles/by-slug/harbour-notes?expand=cover,author.team"
```

| Limit | Value |
| --- | --- |
| Expansion specifications per request | 16 |
| Items expanded per field | 50 |
| Depth of a dotted path | 2 |
| Target resolves per request, across all records in a list | 200 |

For a `menu` field, `_expanded` holds the finished menu for the requested language, described in
[Navigation menus](@/developer-guide/navigation-menus.md#the-finished-menu). The limit of 50 items
does not apply to it, but every record in the menu counts towards the resolve budget.

For a `richtext` field, `_expanded` holds a list of the records placed as
[cards](@/developer-guide/rich-text-and-embeds.md#record-cards), each once.

Expansion is cycle-protected and resolves published targets only. Relations to
drafts are not included.

An unknown field, a field that is not a relation, media, file or `richtext` field (for
dotted paths, not a relation), a path deeper than two segments, or an empty segment is refused with `400`
`Invalid expand`. When the resolve budget runs out, the response is still `200`, with
`x-expand-truncated: true` and the remaining relations left out of `_expanded`.

## Caching

Public reads carry:

```
Cache-Control: public, max-age=60, stale-while-revalidate=300
ETag: "4"
```

- `max-age` is `PUBLIC_CACHE_MAX_AGE`, default `60`. Set `0` for `no-cache`. A
  content type can override it with `constants.cache_seconds`.
- `stale-while-revalidate` is five times `max-age`.
- `ETag` is the record's revision. A request with a matching `If-None-Match` returns
  `304 Not Modified`.

Draft reads and previews are always `private, no-store`. Authenticated draft
reads (`?draft=true`) emit a strong `ETag` of the form `"<revision>-<hex>"`.
The hash suffix distinguishes locales, roles, expansions, and formats for
`If-None-Match` (`304 Not Modified`), while `If-Match` on writes and publishes
compares the leading revision number (revision-based optimistic concurrency,
not representation-byte equality).

## Writing records

Writes need a token whose role can create or update the type.

### Create

```http
POST /api/v1/content/{type}
Content-Type: application/json
Authorization: Bearer <token>
```

```json
{
  "data": { "title": "Harbour notes", "summary": "A short one" },
  "locale": "en",
  "base_id": null,
  "publish": false
}
```

| Member | Required | Meaning |
| --- | --- | --- |
| `data` | yes | Field values. Missing fields are filled from defaults. |
| `locale` | no | Locale for the new record. |
| `base_id` | no | Base record of a translation. |
| `publish` | no | `true` publishes immediately. Needs publish permission. Default `false`. |

Returns `201 Created` and the record. A slug is derived from `uses` when the body does
not set one.

### Update

```http
PUT /api/v1/content/{type}/{id}
```

```json
{
  "data": { "title": "Harbour notes, revised" },
  "publish": false,
  "expected_revision": 3
}
```

`data` replaces the values it names. Fields you omit keep their values.

Optimistic concurrency is available in two forms. Use `expected_revision` in the body,
or `If-Match` in the header — either a bare/quoted revision (`"3"`) or the verbatim
draft `ETag` returned by `GET ?draft=true` (`"3-<hex>"`). `If-Match` enforces
revision-based optimistic locking (comparing the leading revision number across
representations rather than the representation hash suffix, which is reserved for
`If-None-Match` caching). When the revision on the server is different, Seder returns
`409 Conflict` and the current revision. Read the record first, and send the revision
or draft `ETag` you read. `If-Match: *` asks for no check. A malformed `If-Match`, or
one that names a different revision from `expected_revision`, returns `400 Bad Request`
and changes nothing.

Expanded reads (`?expand=…`) carry their own `ETag`, computed from the body that is sent,
so a change to a related record invalidates the cached copy even when the record itself
has not changed.

Returns `200 OK` and the record.

### Delete

```http
DELETE /api/v1/content/{type}/{id}
```

Moves the record to the Trash and returns `204 No Content`. The record is unpublished,
its schedule is cancelled, and it leaves search. Restore and purge are available from
the admin interface. See [Trash and recovery](@/user-guide/trash.md).

A record that another live record still references cannot be trashed, and returns
`409`.

## Publishing

### Schedule

| Request | Effect | Returns |
| --- | --- | --- |
| `GET /api/v1/content/{type}/{id}/schedule` | Reads the schedule of a draft. | `200` with `{"publish_at", "unpublish_at", "revision", "draft_revision", "version", "error"}` |
| `PUT /api/v1/content/{type}/{id}/schedule` | Sets or clears the schedule. Body `{"revision", "version", "publish_at", "unpublish_at"}`; `revision` takes the `draft_revision` read from GET. | `200` with the new schedule. `409` on a stale revision or version, with the current `draft_revision` and `version` in `errors` |

Send the `revision` and `version` you read. A stale pair returns `409` with the title
`Schedule conflict`. Times are RFC 3339 in UTC, for example `2026-12-18T09:00:00Z`; `null`
or an omitted time clears it. A malformed time returns `422`. For a type with
`workflow: approval`, scheduling needs an approved review of the current revision.

| Request | Effect | Returns |
| --- | --- | --- |
| `POST /api/v1/content/{type}/{id}/publish` | Publishes the current draft. | `200` with `{"id", "published": true}` |
| `POST /api/v1/content/{type}/{id}/unpublish` | Takes the record off the public API. The draft is kept. | `200` with `{"id", "published": false}` |

Publishing checks the rules for the whole record, including required fields, and the
references it uses.

To publish only a revision you have read, send `If-Match: <revision>` with the publish
request. If the draft has moved on, publish returns `409` and nothing is published.

When a save with `"publish": true` succeeds but its publish then fails, the draft is kept.
The error is `Draft saved, not published` and carries `saved_revision`. Publish that
revision with `If-Match` to retry.

### Editorial review

For a type with `workflow: approval`, publishing needs an approved review of the
current revision. Otherwise publish returns `409` with the title `Review required`.

| Request | Effect | Returns |
| --- | --- | --- |
| `POST /api/v1/content/{type}/{id}/review/request` | Sends the current draft for review. Idempotent while in review. | `200` with the review state |
| `POST /api/v1/content/{type}/{id}/review/approve` | Approves the current revision. Optional body `{"note"}`. | `200` with the review state |
| `POST /api/v1/content/{type}/{id}/review/reject` | Rejects the current revision. Optional body `{"note"}`. | `200` with the review state |

The review state is `{"id", "revision", "status", "requested_by", "decided_by", "note",
"updated_at"}`, where `status` is `in_review`, `approved` or `rejected`. A decision
on a revision that has since changed is refused: the record has no pending review.
The author of a request cannot decide it; that returns `409` with the title
`Invalid review`. Callers need the `request_review` or `approve` scope for the type,
otherwise `403`.

## Revisions

Every save creates a revision. Revisions are never overwritten.

| Request | Returns |
| --- | --- |
| `GET /api/v1/content/{type}/{id}/revisions` | `{"items": [...]}`, newest first. Each item holds the revision number and the data at that time. |
| `POST /api/v1/content/{type}/{id}/revisions/{revision}/restore` | `200` with the record. The restored data becomes the draft. Nothing is published. |

## Translations

Translations exist only where the type's localisation policy allows them. Until
localisation can be configured from YAML, these endpoints return `422`. See
[Localisation architecture](@/developer-guide/localisation-architecture.md).

| Request | Effect |
| --- | --- |
| `PUT /api/v1/content/{type}/{id}/translations/{locale}` | Saves a draft for the locale. Body as for update. |
| `POST /api/v1/content/{type}/{id}/translations/{locale}/publish` | Publishes that locale only. |
| `POST /api/v1/content/{type}/{id}/translations/{locale}/unpublish` | Unpublishes that locale only. |
| `DELETE /api/v1/content/{type}/{id}/translations/{locale}` | Removes the locale's translation. Returns `204`. |

## Signed previews

A preview token lets your frontend show a draft without holding an API token.

1. Mint a token. It is valid for `PREVIEW_TTL_SECONDS`, 15 minutes by default:

   ```sh
   curl -X POST "http://127.0.0.1:3000/api/v1/content/articles/{id}/preview-token?locale=en" \
     -H "Authorization: Bearer $SEDER_TOKEN"
   ```

   ```json
   { "token": "…", "expires_at": 1797461780, "preview_api_url": "/api/v1/preview/…" }
   ```

2. Redeem it from your frontend, with no other credential:

   ```sh
   curl "http://127.0.0.1:3000/api/v1/preview/<token>"
   ```

The redemption returns the draft with `Cache-Control: private, no-store`, and only the
fields that the API token of step 1 may read. A tampered or
expired token returns `401`. Tokens are signed with `PREVIEW_SECRET`. Set it explicitly
when you run more than one instance.

## Search

| Request | Returns |
| --- | --- |
| `GET /api/v1/search?q=…` | `{"query", "results": [...]}` |
| `GET /api/v1/search/suggest?q=…` | `{"query", "suggestions": [...]}` |

| Parameter | Default | Meaning |
| --- | --- | --- |
| `q` | required | Query text. Diacritics are ignored. |
| `type` | all types | Restrict to one type. |
| `locale` | any | Restrict to one locale. |
| `limit` | `20` | Results per page, from 1 to 50. Other values are refused with `400`. |
| `offset` | `0` | Results to skip. Up to 1000. Other values are refused with `400`. |

Each result has `id`, `type`, `locale`, `title`, `slug`, `rank` and `snippet`. The
response's `meta` gives `limit`, `offset` and `has_next`, which is true when another
page follows. Only published records are indexed. Search reads only fields marked
`searchable`. A query with more than 12 terms is refused with `400`; it is not cut short.

**Diacritics and ranking contract:**

- Both SQLite FTS5 and PostgreSQL `tsvector` fold Unicode text with the same
  diacritic-insensitive normaliser (Unicode NFD combining-mark removal plus non-decomposing
  Latin letters such as Polish `ł`/`Ł`, `đ`/`Đ`, `ø`/`Ø`, and `ß` → `ss`), so accented
  and plain queries — including prefix matches — return identical results on both backends.
- Higher `rank` values always indicate a better match (title matches are weighted higher
  than body matches on both backends). Equal ranks always break ties deterministically by
  `record_id ASC, locale ASC`. Absolute `rank` numbers are backend-specific and should only
  be compared within one response.

## Forms

| Request | Returns |
| --- | --- |
| `GET /api/v1/forms/{key}` | The public form definition: fields, labels, limits, honeypot name and confirmation text. |
| `POST /api/v1/forms/{key}/submissions` | Submits the form. |

```sh
curl -X POST http://127.0.0.1:3000/api/v1/forms/contact/submissions \
  -H 'Content-Type: application/json' \
  -d '{"data": {"name": "Ada", "email": "ada@example.com", "message": "Hello"}}'
```

| Status | Meaning |
| --- | --- |
| `201` | Stored. Body: `{"id", "form", "message"}`. |
| `202` | The honeypot field was filled. Body: `{"accepted": true, "message"}`. Nothing is stored. |
| `404` | Unknown form. |
| `422` | Validation failed. The body lists `errors`. |
| `429` | Rate limit reached. See [Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md#rate-limiting). |

Full behaviour is described in [Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md).

## Audit log

```http
GET /api/v1/audit?limit=50&offset=0
Authorization: Bearer <token>
```

Returns recorded events, newest first. Each event has `id`, `timestamp`, `actor_id`,
`actor_username`, `action`, `resource_type`, `resource_id` and `details`. `limit` is
at most 500. The log is read-only; events cannot be edited or deleted through the
API.

## Errors

Every error body is a problem document, as described in RFC 9457, served with
`Content-Type: application/problem+json`. Every problem carries a `code`: the title in
lower snake case (`invalid_limit`, `revision_conflict`, `not_found`). Titles are fixed per
kind of error, so branch on `code`, not on `detail`. Errors raised by the server before a
handler runs, such as a malformed query value, are converted to the same shape. The format
and status codes are described in [Errors](@/reference/errors.md).

## OpenAPI

```http
GET /api/v1/openapi.json
GET /api/v1/schema.json
GET /api/v1/manifest
```

`GET /api/v1/openapi.json` returns an OpenAPI 3.1.0 specification (with explicit
`jsonSchemaDialect: "https://json-schema.org/draft/2020-12/schema"`) covering every
`/api/v1` route, parameter default/bound, `Idempotency-Key`, `If-Match`, and RFC 8288
`Link` headers, `SederProblemDetails` (`code`), `SederSearchResponse`,
`SederAuditListResponse`, and `SederRecordEnvelope` (`revision`, `status`,
localisation fields).

`GET /api/v1/schema.json` returns a standalone **JSON Schema Draft 2020-12**
(`application/schema+json`) document for every content type and form with strong
`ETag` / `304 Not Modified` support.

`GET /api/v1/manifest` (optional `?type=` and `?locale=`) returns a deterministic
incremental build manifest read from a single transactional database snapshot
(SQLite `DEFERRED`, PostgreSQL `REPEATABLE READ READ ONLY`), containing the
`schema_version` digest plus every published item's `id`, `type`, `slug`,
`locale`, `revision`, `updated_at`, public `content_hash`, and outbound
`references` with a strong body-hash `ETag` (`304 Not Modified`) and an RFC 8288
`Link: </api/v1/schema.json>; rel="describedby"; type="application/schema+json"`
header, designed for Hugo, Zola, Astro, and custom incremental build scripts.

Generate offline artefacts from the CLI with
`seder codegen ts|openapi|json-schema|config-schema|graphql`. See the
[CLI reference](@/reference/cli.md#seder-codegen).

## Endpoint summary

| Method | Path | Auth | Purpose |
| --- | --- | --- | --- |
| GET | `/content/{type}` | public | List published records. |
| POST | `/content/{type}` | token | Create a draft or publish. |
| GET | `/content/{type}/{id}` | public, token for drafts | Read by ID. |
| PUT | `/content/{type}/{id}` | token | Update. |
| DELETE | `/content/{type}/{id}` | token | Move to Trash. |
| GET | `/content/{type}/by-slug/{slug}` | public | Read by slug. A former slug redirects. |
| POST | `/content/{type}/{id}/publish` | token | Publish. |
| POST | `/content/{type}/{id}/unpublish` | token | Unpublish. |
| GET | `/content/{type}/{id}/schedule` | token | Read the publication schedule. |
| PUT | `/content/{type}/{id}/schedule` | token | Set or clear the publication schedule. |
| POST | `/content/{type}/{id}/review/request` | token | Send a draft for review. |
| POST | `/content/{type}/{id}/review/approve` | token | Approve the current revision. |
| POST | `/content/{type}/{id}/review/reject` | token | Reject the current revision. |
| GET | `/content/{type}/{id}/revisions` | token | List revisions. |
| POST | `/content/{type}/{id}/revisions/{revision}/restore` | token | Restore a revision as draft. |
| PUT | `/content/{type}/{id}/translations/{locale}` | token | Save a translation. |
| DELETE | `/content/{type}/{id}/translations/{locale}` | token | Remove a translation. |
| POST | `/content/{type}/{id}/translations/{locale}/publish` | token | Publish a translation. |
| POST | `/content/{type}/{id}/translations/{locale}/unpublish` | token | Unpublish a translation. |
| POST | `/content/{type}/{id}/preview-token` | token | Mint a preview token. |
| GET | `/preview/{token}` | token in path | Redeem a preview. |
| GET | `/singletons/{type}` | public, token for drafts | Read a singleton. |
| GET | `/search` | public | Full-text search. |
| GET | `/search/suggest` | public | Autocomplete. |
| GET | `/forms/{key}` | public | Form definition. |
| POST | `/forms/{key}/submissions` | public | Submit a form. |
| GET | `/audit` | token | Audit log. |
| GET | `/openapi.json` | public | OpenAPI 3.1 document. |
| GET | `/schema.json` | public | Standalone JSON Schema Draft 2020-12 for content models and forms. |
| GET | `/redirects` | public | Former slugs, each with the present one. |
| GET | `/manifest` | public | Incremental build manifest with `content_hash`, `references`, and `304` ETag. |
