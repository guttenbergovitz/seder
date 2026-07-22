# 19. Full-text search

- Status: accepted
- Date: 2026-07-22

## Context

Content queries need keyword search beyond exact field matches. Users expect
"find articles containing 'rust cms'" to work. GraphQL filters alone
(`where: {title: {contains: "rust"}}`) do not rank results by relevance or
handle stemming ("running" matches "run").

## Decision

Full-text search on fields marked `searchable: true` in content type
definitions. Engine-specific implementation using native database capabilities:
SQLite FTS5, PostgreSQL `tsvector` with GIN index.

Field definition:

```yaml
types:
  article:
    fields:
      title:
        type: text
        searchable: true

      body:
        type: richtext
        searchable: true

      author:
        type: text
        searchable: false  # not included in search
```

GraphQL query:

```graphql
query {
  articles(search: "rust cms") {
    edges {
      node {
        id
        title
      }
      rank  # relevance score, higher = better match
    }
  }
}
```

## Implementation

### Storage

Additional column `search_vector` in `records` table:

- **SQLite:** Virtual FTS5 table `records_fts` mirroring searchable fields
- **PostgreSQL:** `tsvector` column with GIN index, updated via trigger or
  app-side on write

Searchable fields concatenated into single search document per record. Field
boundaries preserved for phrase matching.

### Ranking

- **SQLite:** FTS5 BM25 ranking (built-in)
- **PostgreSQL:** `ts_rank` or `ts_rank_cd` function

Tie-breaker: `published_at DESC` (newer records ranked higher when relevance
scores identical).

### Query behaviour

- **Tokenisation:** Whitespace + punctuation splitting, lowercased
- **Stemming:** English stemmer ("running" matches "run")
- **Stop words:** Common words ("the", "and") ignored
- **Phrase search:** Quoted strings match exact phrase: `search: "rust cms"`
- **Prefix matching:** Trailing wildcard supported: `search: "rust*"`
- **Boolean operators:** Out of scope for v1 (no AND/OR/NOT syntax)

### Limitations (v1 scope)

- **English only:** Stemming and stop words configured for English. Additional
  languages require per-language configuration and testing.
- **No multi-language ranking:** Search across locales returns results from all
  locales mixed. No locale-aware ranking.
- **No fuzzy matching:** Typo tolerance ("cmss" does not match "cms") deferred
  to later release or external search service (Meilisearch, Typesense).
- **No facets:** Cannot filter search results by taxonomy, status, or date
  ranges in same query. Use separate GraphQL filters.
- **No highlighting:** Response does not include matched snippets with
  highlighted keywords.

## Consequences

- Searchable fields declared in schema; changes require deployment.
- Search index updated synchronously on every write (INSERT/UPDATE). Adds
  latency to mutations (~10ms per write on PostgreSQL).
- Large text fields (rich text body) increase index size. Document field
  length limits in capacity planning.
- Drafts included in search results if user has read permission. Published-only
  filtering applied via `status` filter, not search layer.
- Non-searchable fields (dates, numbers, references) excluded from full-text
  index. Use GraphQL `where` filters for structured queries.
- Migration path: if search proves insufficient (non-English content, typo
  tolerance, faceted search), add external search engine (Meilisearch,
  Typesense, Elasticsearch) fed via webhooks. Search column remains for basic
  queries.
