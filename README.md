# Seder

A headless-first content management system written in Rust.

## What is this?

Seder is a CMS where content types are defined in YAML files kept under version
control. The same definitions drive storage, validation, a GraphQL API, and an
admin panel. No database migrations for content model changes, no UI-driven
schema editing.

**Current status:** Documentation and architecture phase. No production code yet.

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
2. `documentation/adr/` (numbered 0001–0021)
3. `documentation/reference/contenttypes-yaml.md`

## Quick start

Not yet implemented. Development setup documented in ADR 0021.

Planned:
```bash
task dev      # Start development environment
task test     # Run tests
task build    # Compile production binary
```

## License

Not yet specified.
