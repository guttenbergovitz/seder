# 28. Group GraphQL list query options

- Status: Accepted
- Date: 2026-12-12

## Context

`QueryRoot::list_documents` currently exposes `filter`, `locale`, `sort_by`,
`sort_order`, `limit` and `offset` as separate GraphQL field arguments. With
the context and record type, the Rust resolver exceeds Clippy's
`too_many_arguments` threshold. The project denies Clippy warnings. Keeping the
flat API would require a lint exception; the other direct option changes the
GraphQL contract.

## Decision

Keep the required `type` argument and group optional list controls under an
`options` input object:

```graphql
listDocuments(type: "articles", options: {
  filter: "{\"published\":true}"
  sortBy: "published_at"
  sortOrder: "desc"
  limit: 10
  offset: 0
}) { id data }
```

The optional `options` object contains filter, locale, sort field, sort order,
limit and offset. Omitted values retain the current defaults. The resolver
then accepts one typed options value and remains below the lint threshold.
Do not add a Clippy allow or raise the workspace threshold to avoid the
warning.

## Alternatives considered

- **Retain flat arguments and allow this resolver's lint.** Preserves existing
  query syntax, but introduces an exception to the strict lint gate and can
  normalise large resolver signatures.
- **Retain flat arguments and raise the lint threshold.** Avoids a local
  annotation but weakens the check for every function in the workspace.
- **Group options in an input object.** Makes the GraphQL contract more
  structured and keeps the lint gate intact, but requires existing query
  callers to move optional arguments under `options`.

## Consequences

- Existing consumers of the prototype query must update their list calls.
- Filtering, sorting, locale and pagination semantics must remain unchanged.
- Documentation and tests must show the new nested input contract.
- This does not change the GraphQL content API decision in ADR 0005.

## Acceptance criteria

Verify omitted option defaults and each supported option, confirm
introspection exposes the input type, and keep
`cargo clippy --workspace --all-targets --locked -- -D warnings` clean without
lint exceptions.
