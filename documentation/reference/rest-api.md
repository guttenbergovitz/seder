# REST Content API reference

Seder exposes a resource-oriented JSON API under `/api/v1` over the same
application services, validation rules, role permissions and publication
visibility as GraphQL and the admin ([ADR 0057](../adr/0057-headless-content-delivery.md),
[ADR 0069](../adr/0069-rest-content-api.md)).

## Authentication and authorisation

Public read endpoints serve published snapshots without authentication.
Authenticated draft reads (`?draft=true`) and all write endpoints require a
persisted user API bearer token created under `/admin/account`
([ADR 0066](../adr/0066-persistent-admin-identities.md)):

```http
Authorization: Bearer seder_<token>
```

A token may be limited to a role and may expire
([ADR 0106](../adr/0106-limited-api-tokens.md)). The legacy
`GRAPHQL_ADMIN_TOKEN` is not accepted on `/api/v1`. Roles follow
[ADR 0017](../adr/0017-authentication.md):

| Role | Permitted actions |
| --- | --- |
| `admin` | `create`, `read`, `update`, `delete`, `publish` |
| `editor` | `create`, `read`, `update`, `publish` |
| `viewer` | `read` (including `?draft=true`) |

## Endpoints

### List published content

`GET /api/v1/content/{type}`

Query parameters:

- `limit` — maximum records to return (default `10`, capped at `100`)
- `offset` — pagination offset (default `0`)
- `locale` — filter by record locale
- `sort` — field name for ascending order, or `-field` for descending order
- `total` — `true` adds `meta.total`, the number of matches ([ADR 0100](../adr/0100-total-matches-on-request.md))
- `references_id` — return published records referencing the given ID ([ADR 0059](../adr/0059-inverse-content-references.md))
- `filter` — JSON equality object (for example `{"featured":true}`)
- `predicates` — JSON array of typed predicates (`[{"field":"topics","operator":"contains","value":"<id>"}]`, [ADR 0058](../adr/0058-shared-typed-content-queries.md)); `gt`, `gte`, `lt` and `lte` bound date, datetime and number fields ([ADR 0099](../adr/0099-dates-for-events.md))

Response (`200 OK`):

```json
{
  "items": [
    {
      "id": "...",
      "type": "articles",
      "data": { "title": "Hello" },
      "derived_fields": [],
      "seo_overridden_fields": [],
      "created_at": "...",
      "updated_at": "..."
    }
  ],
  "meta": { "limit": 10, "offset": 0, "count": 1 }
}
```

### Read a record

`GET /api/v1/content/{type}/{id}`

Returns the published snapshot (`200 OK`) or `404 Not Found`. Accepts optional
`?locale=` (resolved under the type's localisation policy in
[ADR 0037](../adr/0037-localisation-policy-per-content-type.md)) and
`?draft=true` with a valid bearer token to read the current draft snapshot
(`Cache-Control: private, no-store`). When localisation is configured for the
content type, responses include `requested_locale`, `resolved_locale`,
`field_locales` (in `fields` mode) and `alternates` (published locale variants
for canonical URLs and `hreflang`).

### Read a record by slug

`GET /api/v1/content/{type}/by-slug/{slug}`

Looks up a single published record by its primary top-level `slug` field
([ADR 0070](../adr/0070-slug-uniqueness-and-lookup.md)). Accepts an optional
`?locale=` query parameter. Returns `200 OK`, `404 Not Found` if missing or
unpublished, or `400 Bad Request` if the content type has no top-level `slug`
field. A former slug of a public record answers `307 Temporary Redirect` to the
present one ([ADR 0105](../adr/0105-former-slugs.md)).

### List former slugs

`GET /api/v1/redirects`

Lists `{type, id, locale, from, to}` for every former slug that leads to a public
record. Accepts `?type=`, `?locale=`, `?limit=` (1 to 100, default 100) and
`?offset=`, and has an `ETag`.

### Read a singleton

`GET /api/v1/singletons/{type}`

Returns the published singleton (`200 OK`) or `404 Not Found`. Accepts optional
`?locale=` and `?draft=true` with a valid bearer token to read the draft
singleton.

### Translations (localised content types)

- `PUT /api/v1/content/{type}/{id}/translations/{locale}` — body `{"data": {...}, "publish": false}` → `200 OK` (saves a field overlay in `fields` mode or complete edition in `document` mode)
- `POST /api/v1/content/{type}/{id}/translations/{locale}/publish` → `204 No Content`
- `POST /api/v1/content/{type}/{id}/translations/{locale}/unpublish` → `204 No Content`
- `DELETE /api/v1/content/{type}/{id}/translations/{locale}` → `204 No Content`

### Revisions, optimistic concurrency and audit events

- `GET /api/v1/content/{type}/{id}` returns `ETag: "<revision>"`; `PUT /api/v1/content/{type}/{id}` accepts `If-Match: "<revision>"` or `expected_revision` in the JSON body and returns `409 Conflict` when the revision is stale ([ADR 0072](../adr/0072-editorial-maturity.md)).
- `GET /api/v1/content/{type}/{id}/revisions` — lists stored revisions in reverse order (`200 OK`, requires `read`)
- `POST /api/v1/content/{type}/{id}/revisions/{revision}/restore` — restores historical revision as a new draft revision (`200 OK`, requires `update`)
- `GET /api/v1/audit` — lists recent audit events (`200 OK`, `admin` role required)

### Create, update, publish, unpublish and delete

- `POST /api/v1/content/{type}` — body `{"data": {...}, "locale": null, "base_id": null, "publish": false}` → `201 Created`
- `PUT /api/v1/content/{type}/{id}` — body `{"data": {...}, "publish": false}` → `200 OK`
- `POST /api/v1/content/{type}/{id}/publish` → `200 OK` (`{"id": "...", "published": true}`)
- `POST /api/v1/content/{type}/{id}/unpublish` → `200 OK` (`{"id": "...", "published": false}`)
- `DELETE /api/v1/content/{type}/{id}` → `204 No Content` (returns `409 Conflict` when referenced by another record)

## Errors

Error responses use RFC 9457 Problem Details (`Content-Type: application/problem+json`):

```json
{
  "type": "about:blank",
  "title": "Validation failed",
  "status": 422,
  "detail": "One or more fields failed validation.",
  "errors": [
    { "path": "title", "message": "required" }
  ]
}
```
