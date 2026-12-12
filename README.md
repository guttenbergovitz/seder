# Seder

A headless-first content management system written in Rust.

## What is this?

Seder is a CMS where content types are defined in YAML files kept under version
control. The same definitions drive storage, validation, a GraphQL API, and an
admin panel. No database migrations for content model changes, no UI-driven
schema editing.

**Current status:** Phases 0-7 complete. Schema validation, CRUD, dual DB, schema drift, relations, filtering, sorting, and localisation working.

## Key characteristics

- **Code-defined schema:** Content types in `contenttypes.yaml`, diffable and
  reviewable
- **GraphQL API:** Single API interface derived from content type definitions
- **Headless-first:** The admin panel is a thin client of the public API
- **Multi-database:** SQLite for development, PostgreSQL for production
- **Pure Rust:** Static musl binaries, no runtime dependencies
- **Standards-based:** RFC 9110 HTTP semantics, RFC 9457 problem details, RFC
  3339 timestamps, schema.org mappings

## Documentation

All architectural decisions and specifications live in `documentation/`:

- **`architecture/`** — system overview, content model, storage, admin panel
- **`adr/`** — 21 Architecture Decision Records explaining design choices
- **`reference/`** — YAML grammar, API authentication, field types
- **`research/`** — analysis of existing CMS platforms (Drupal, Wagtail,
  Directus, Payload, etc.)

Reading order for newcomers:
1. `documentation/architecture/00-overview.md`
2. `documentation/adr/` (numbered 0001–0022; see its index and process)
3. `documentation/reference/contenttypes-yaml.md`

Contributor workflow: `AGENTS.md` and `documentation/guides/development.md`.

## Quick start

```bash
# Development environment (Docker-based)
task dev

# Run tests
task test

# Test GraphQL endpoint
curl -X POST localhost:3000/graphql \
  -H "Content-Type: application/json" \
  -d '{"query":"query { validateDocument(type: \"articles\", data: {title: \"Hello\"}) { valid errors { path message } } }"}'

# GraphQL playground
open http://localhost:3000/graphql
```

## Implementation progress

**Phase 0 (Groundwork) - Complete** ✓
- HTTP server (Axum)
- SQLite connection
- Docker dev environment
- Production build

**Phase 1 (Schema Validation) - Complete** ✓
- Schema crate (Registry, RecordType, Field types)
- Validation engine (scalars: text, integer, boolean; sets)
- GraphQL endpoint (`validateDocument` query)
- Field-level error reporting
- Integration tests (14 tests passing)

**Phase 2 (Storage) - Complete** ✓
- Storage abstraction layer
- SQLite CRUD operations
- GraphQL mutations (create, update, delete)

**Phase 3 (PostgreSQL) - Complete** ✓
- PostgreSQL repository implementation
- Async repository pattern
- Multi-database support (SQLite/PostgreSQL)
- Connection string routing

**Phase 4 (Schema Drift Detection) - Complete** ✓
- SHA256 hash of contenttypes.yaml
- Schema metadata storage
- Startup hash verification
- Maintenance mode on mismatch
- ACCEPT_SCHEMA_CHANGE override

**Phase 5 (Relations and References) - Complete** ✓
- Relation field type (single and multiple)
- Reference ID validation against target collection
- Type checking for referenced documents
- GraphQL mutation validation
- Tests for valid and invalid references

**Phase 6 (List Queries and Filtering) - Complete** ✓
- JSON-based filtering in listDocuments query
- Field-based sorting (ascending/descending)
- SQL WHERE clause generation from JSON filters
- ORDER BY clause for sorting
- Works with both SQLite and PostgreSQL

**Phase 7 (Localization) - Complete** ✓
- Locale and base_id fields in storage layer
- GraphQL locale/base_id parameters
- getLocalizedDocument query with fallback
- Locale filtering in listDocuments
- Translation grouping via base_id
- Tests for locale fallback behavior

See `documentation/ROADMAP.md` for full implementation plan.

## License

Not yet specified.
