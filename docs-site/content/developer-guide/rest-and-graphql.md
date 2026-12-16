+++
title = "REST, GraphQL, and search APIs"
description = "Deliver published content, query full-text search with autocomplete, and run authenticated writes."
weight = 3
+++

Both REST (`/api/v1`) and GraphQL (`/graphql`) share the exact same application service, validation, localisation, and role/field policy engine (`TypePolicy`).

## Public REST delivery

```sh
# List published articles
curl "http://127.0.0.1:3000/api/v1/content/articles?limit=10&locale=pl"

# Fetch one published article by slug
curl "http://127.0.0.1:3000/api/v1/content/articles/by-slug/harbour-notes?locale=pl"

# Full-text search and prefix autocomplete (diacritic-insensitive)
curl "http://127.0.0.1:3000/api/v1/search?q=latarnia&locale=pl"
curl "http://127.0.0.1:3000/api/v1/search/suggest?q=gdans&locale=pl&limit=8"

# Token-efficient Markdown + YAML frontmatter (with SHA-256 content hash)
curl -H "Accept: text/markdown" \
  "http://127.0.0.1:3000/api/v1/content/articles/by-slug/harbour-notes"

# LLM discovery indexes
curl "http://127.0.0.1:3000/llms.txt"
curl "http://127.0.0.1:3000/llms-full.txt"
```

Passing `Accept: text/markdown` or `?format=markdown` on any single-record REST endpoint (`/content/{type}/{id}`, `/content/{type}/by-slug/{slug}`, or `/singletons/{type}`) returns deterministic Markdown with YAML frontmatter plus `X-Seder-Revision`, `X-Seder-Content-Hash`, and `Vary: Accept` headers.

All public single-record endpoints emit strong `ETag` headers, `Cache-Control: public, max-age=60, stale-while-revalidate=300` (configurable globally via `PUBLIC_CACHE_MAX_AGE` or per content type via `constants.cache_seconds`), and return `304 Not Modified` on matching `If-None-Match` requests (RFC 9110). Draft and signed-preview responses always emit `Cache-Control: private, no-store`.

### OpenAPI 3.1, TypeScript codegen, and `?expand=`

- **OpenAPI 3.1:** fetch `GET /api/v1/openapi.json` for a live OpenAPI 3.1.0 specification generated from your loaded YAML schema.
- **TypeScript codegen:** run `seder codegen ts --out ./src/seder-types.d.ts` (or `seder codegen openapi --out ./openapi.json`) without requiring a running database.
- **Bounded relation expansion:** pass `?expand=cover,author.team` (maximum depth `2`, cycle-protected, published targets only) on public REST list, single-record, slug, or singleton endpoints to hydrate related records and media under `_expanded`.

## Authenticated writes and concurrency

Mint a personal API bearer token under **My account** (`/admin/account`) and send `Authorization: Bearer <token>`:

```sh
curl -X POST http://127.0.0.1:3000/api/v1/content/articles \
  -H "Authorization: Bearer $SEDER_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"data":{"title":"Harbour Notes"},"publish":false}'
```

- Draft reads (`?draft=true`) return an `ETag` revision header; pass `If-Match: "<revision>"` (or `expected_revision`) on `PUT` to enforce optimistic concurrency.
- Field-level permissions (`hidden` / `readonly`) and record ownership (`own`) are enforced automatically according to the token owner's role.

## Signed draft preview for decoupled frontends

Seder issues stateless, time-limited HMAC-SHA256 preview tokens scoped to a single record and optional locale so a decoupled frontend can render unpublished drafts without storing an editor API token.

1. Declare a `preview_url` template on a content type in `contenttypes.yaml` (or set `PREVIEW_URL_TEMPLATE` globally):

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    preview_url: "https://site.example.com/api/preview?token={token}&type={type}&id={id}&slug={slug}&locale={locale}"
```

2. Click **Live preview ↗** in the Admin editor (or mint a token via REST with an authenticated bearer token):

```sh
curl -X POST "http://127.0.0.1:3000/api/v1/content/articles/<id>/preview-token?locale=pl" \
  -H "Authorization: Bearer $SEDER_TOKEN"
```

3. Your frontend preview route redeems the token against Seder with no additional authentication header:

```sh
curl "http://127.0.0.1:3000/api/v1/preview/<token>"
```

Responses carry `Cache-Control: private, no-store` and return `401` once expired or tampered with.

## GraphQL (`/graphql`)

Open `GET /graphql` for the built-in interactive playground:

```graphql
query {
  searchDocuments(query: "latarnia", locale: "pl", autocomplete: true, limit: 8) {
    id
    type
    locale
    title
    slug
    rank
    snippet
  }
}
```

Public queries need no credentials and return published content. Mutations need a
personal API token in the `Authorization: Bearer` header. The token's role must
allow the action. The older `GRAPHQL_ADMIN_TOKEN` still works for writes, but it is
a legacy shared secret with no user behind it, so prefer personal tokens.
