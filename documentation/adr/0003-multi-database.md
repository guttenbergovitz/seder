# 3. Multi-database storage

- Status: accepted
- Date: 2026-07-22
- Amended: 2026-07-22 (removed MySQL)

## Context

A single-engine system (SQLite only) would be simplest, but rules out
production deployments that need managed databases. Supporting one engine per
deployment type without an abstraction would fork the persistence code.

## Decision

Storage sits behind an abstraction with two engines: SQLite and PostgreSQL.
SQLite is the default for development and small installations. PostgreSQL is
the recommended production engine. Content is stored as JSON documents with
relations and taxonomies in relational tables.

## Rationale

- Cloud deployments need managed databases: RDS, Aurora and most PaaS
  platforms offer PostgreSQL.
- Content values are schema-shaped documents; JSON storage avoids per-type
  table generation and schema migrations on every content type change.
- Two engines cover real deployment patterns (local dev, cloud production)
  without the ongoing maintenance burden of a third dialect.

## Consequences

- Engine capabilities differ and must be documented as a capability matrix in
  `architecture/03-storage.md`: JSON operators, full-text search (FTS5 vs
  `tsvector`), transactional DDL.
- Features are limited to the common denominator unless an engine-specific
  path is explicitly justified.
- `sqlx` with runtime queries or `sea-query` are the candidate
  implementations; compile-time checked queries are unusable under a dynamic
  schema.
- Integration tests run against both engines in CI.

## Amendment rationale (2026-07-22)

MySQL support removed. PostgreSQL available on all major cloud platforms
including AWS (RDS, Aurora). Third SQL dialect = ongoing burden (query builder
edge cases, capability matrix complexity, CI coverage) for marginal gain. Two
engines sufficient.
