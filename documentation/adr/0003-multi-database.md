# 3. Multi-database storage

- Status: accepted
- Date: 2026-07-22

## Context

A single-engine system (SQLite only) would be simplest, but rules out
production deployments that need managed databases. Supporting one engine per
deployment type without an abstraction would fork the persistence code.

## Decision

Storage sits behind an abstraction with three engines: SQLite, PostgreSQL and
MySQL. SQLite is the default for development and small installations.
PostgreSQL is the recommended production engine. Content is stored as JSON
documents with relations and taxonomies in relational tables.

## Rationale

- AWS-friendliness requires a managed database option: RDS and Aurora cover
  PostgreSQL and MySQL.
- Content values are schema-shaped documents; JSON storage avoids per-type
  table generation and schema migrations on every content type change.

## Consequences

- Engine capabilities differ and must be documented as a capability matrix in
  `architecture/03-storage.md`: JSON operators, full-text search (FTS5 vs
  `tsvector` vs MySQL fulltext), transactional DDL.
- Features are limited to the common denominator unless an engine-specific
  path is explicitly justified.
- `sqlx` with runtime queries or `sea-query` are the candidate
  implementations; compile-time checked queries are unusable under a dynamic
  schema.
- Integration tests run against all three engines in CI.
