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
```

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
