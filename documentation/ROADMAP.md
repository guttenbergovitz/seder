# Implementation Roadmap: Seder CMS

## Context

**Current state:**
- 22 ADRs fully documented (complete architecture)
- Zero Rust code (no Cargo.toml, no crates/, no src/)
- Zero infrastructure (no Docker, Taskfile)
- Clean working tree on `feature/groundworks`

**Architecture:**
- 5 crates: schema, storage, api, media, admin
- Multi-database: SQLite (dev), PostgreSQL (prod)
- GraphQL-only API (v1)
- YAML-defined content types
- Docker Compose dev environment

## Recommended Approach

Start with two small, achievable phases:

**Phase 0 (Groundwork):** Prove toolchain works — minimal HTTP server, SQLite connection, Docker stack, production build

**Phase 1 (First Milestone):** Parse `contenttypes.yaml`, validate JSON documents, expose via GraphQL — no storage layer yet

Each phase incremental, testable, low-risk.

---

## Phase 0: Groundwork

**Goal:** Compile and run "Hello World" HTTP server with SQLite, proving dev environment works.

**Done when:**
- `task dev` starts development environment
- HTTP server responds at localhost:3000/health
- SQLite connection verified
- Production musl binary builds

### Tasks

1. **Initialize Rust workspace**
   - Create `Cargo.toml` (workspace root)
   - Create `crates/api/` with minimal dependencies:
     - axum (HTTP server)
     - tokio (async runtime)
     - rusqlite with bundled feature (SQLite)
     - serde, serde_json
   - `.gitignore` updates (target/, .env)

2. **Development infrastructure**
   - `docker/Dockerfile.dev` (Rust base + cargo-watch)
   - `docker/docker-compose.yml` (app service, source volume mount, cargo cache)
   - `Taskfile.yml` (dev, build, lint, clean tasks)
   - `.env.example` (DATABASE_URL, PORT, HOST)

3. **Minimal HTTP server**
   - `crates/api/src/main.rs`:
     - Axum router with `GET /health` endpoint
     - Returns `{"status": "ok"}`
     - Binds to `0.0.0.0:3000`
     - Loads config from environment

4. **SQLite connection**
   - Create `./data/seder.db` on startup
   - Execute `SELECT 1` to verify connection
   - Log "Database connected" at startup

5. **Production build**
   - `docker/Dockerfile` (multi-stage: builder + scratch runtime)
   - Target: `x86_64-unknown-linux-musl`
   - Strip binary, ~2-5MB output

### Verification

```bash
task dev
# Logs: "Server listening on 0.0.0.0:3000"
# Logs: "Database connected"

curl localhost:3000/health
# Returns: {"status":"ok"}

task build
# Produces: target/x86_64-unknown-linux-musl/release/api

docker build -f docker/Dockerfile -t seder:test .
docker run --rm seder:test
# Server starts in container
```

### Critical Files

- `/Users/krzys/github.com/guttenbergovitz/seder/Cargo.toml`
- `/Users/krzys/github.com/guttenbergovitz/seder/crates/api/Cargo.toml`
- `/Users/krzys/github.com/guttenbergovitz/seder/crates/api/src/main.rs`
- `/Users/krzys/github.com/guttenbergovitz/seder/docker/docker-compose.yml`
- `/Users/krzys/github.com/guttenbergovitz/seder/docker/Dockerfile`
- `/Users/krzys/github.com/guttenbergovitz/seder/docker/Dockerfile.dev`
- `/Users/krzys/github.com/guttenbergovitz/seder/Taskfile.yml`
- `/Users/krzys/github.com/guttenbergovitz/seder/.env.example`

### Deliverables

- Working development environment
- Proven build toolchain (musl static binary)
- Docker infrastructure
- ~200-300 lines Rust code
- ~150 lines config (Docker, Taskfile)

---

## Phase 1: Schema Validation (First Milestone)

**Goal:** Parse `contenttypes.yaml`, validate JSON documents against schema, expose via GraphQL endpoint. No storage layer.

**Done when:**
- System parses minimal `contenttypes.yaml` at startup
- GraphQL query `validateDocument(type: String!, data: JSON!): ValidationResult` works
- Returns field-level validation errors
- Works with 1 collection (article) with text/integer/boolean fields

### Tasks

1. **Create schema crate**
   - `crates/schema/Cargo.toml`:
     - serde, serde_yaml
     - indexmap (ordered maps)
   - `crates/schema/src/lib.rs`:
     - `Registry` struct (collections, singletons, taxonomies)
     - `RecordType` struct (name, fields, taxonomies, versioning)
     - `Field` enum (Text, Integer, Boolean, Set, Relation, etc.)
   - Deserialize from YAML with `deny_unknown_fields`

2. **Validation engine**
   - `crates/schema/src/validate.rs`:
     - `validate(type_key: &str, data: &Value, registry: &Registry) -> Result<(), Vec<FieldError>>`
     - `FieldError { path: String, message: String }`
   - Validate scalar types:
     - Text: max_length, required
     - Integer: min, max, required
     - Boolean: type check
   - Validate sets (nested objects)
   - Structural validation: `deny_unknown_fields` equivalent

3. **Test schema**
   - Create `contenttypes.yaml` at project root:
     ```yaml
     collections:
       articles:
         name: Articles
         singular_name: Article
         fields:
           title: { type: text, required: true, max_length: 100 }
           published: { type: boolean, default: false }
           views: { type: integer, min: 0 }
     ```

4. **Integrate into API**
   - Load registry in `api/src/main.rs` at startup
   - Fail fast with diagnostic if YAML parse error
   - Share registry via axum State: `Arc<Registry>`

5. **GraphQL endpoint**
   - Add dependencies: `async-graphql`, `async-graphql-axum`
   - `api/src/graphql.rs`:
     - Query type with `validateDocument` resolver
     - Input: `type: String`, `data: JSON`
     - Output: `ValidationResult { valid: Boolean!, errors: [FieldError!]! }`
   - Mount at `/graphql`

6. **Integration tests**
   - `crates/schema/tests/validation.rs`:
     - Valid document passes
     - Missing required field returns error
     - max_length violation returns error
     - Unknown field returns error
   - `crates/api/tests/graphql.rs`:
     - GraphQL query with valid data
     - GraphQL query with invalid data

### Verification

```bash
task dev

# Valid document:
curl -X POST localhost:3000/graphql \
  -H "Content-Type: application/json" \
  -d '{
    "query": "query { validateDocument(type: \"articles\", data: {title: \"Hello\", published: false, views: 0}) { valid errors { path message } } }"
  }'
# Returns: {"data":{"validateDocument":{"valid":true,"errors":[]}}}

# Invalid (missing required):
curl -X POST localhost:3000/graphql \
  -d '{
    "query": "query { validateDocument(type: \"articles\", data: {published: false}) { valid errors { path message } } }"
  }'
# Returns: {"data":{"validateDocument":{"valid":false,"errors":[{"path":"title","message":"required field missing"}]}}}

# Invalid (max_length):
curl -X POST localhost:3000/graphql \
  -d '{
    "query": "query { validateDocument(type: \"articles\", data: {title: \"'$(printf 'x%.0s' {1..101})'\"}) { valid errors { path message } } }"
  }'
# Returns: {...,"errors":[{"path":"title","message":"max_length 100 exceeded"}]}

task test
# All unit + integration tests pass
```

### Critical Files

- `/Users/krzys/github.com/guttenbergovitz/seder/crates/schema/Cargo.toml`
- `/Users/krzys/github.com/guttenbergovitz/seder/crates/schema/src/lib.rs`
- `/Users/krzys/github.com/guttenbergovitz/seder/crates/schema/src/validate.rs`
- `/Users/krzys/github.com/guttenbergovitz/seder/crates/api/src/graphql.rs`
- `/Users/krzys/github.com/guttenbergovitz/seder/contenttypes.yaml`
- `/Users/krzys/github.com/guttenbergovitz/seder/crates/schema/tests/validation.rs`
- `/Users/krzys/github.com/guttenbergovitz/seder/crates/api/tests/graphql.rs`

### Deliverables

- `schema` crate (~500-800 lines)
- GraphQL validation endpoint
- Validation engine (scalars + sets)
- Integration tests (~200 lines)
- Working GraphQL API

---

## Roadmap Overview (Phases 2-12+)

After Phase 1, continue incrementally:

**Phase 2:** Storage abstraction (SQLite only) — create/read/update records, GraphQL mutations

**Phase 3:** PostgreSQL support — multi-database testing

**Phase 4:** Schema hash and maintenance mode — detect schema drift

**Phase 5:** Relations and references — validate foreign keys, nested GraphQL resolution

**Phase 6:** List queries and filtering — GraphQL filters, sorting, pagination

**Phase 7:** Localization — overlay documents, fallback chains

**Phase 8:** Revisions — snapshot versioning on update

**Phase 9:** Repeater and Block fields — recursive validation, nested GraphQL types

**Phase 10:** Draft/publish workflow — status management, publish mutation

**Phase 11:** Taxonomies — taxonomy record type, assignments table

**Phase 12:** Singletons — exactly-one records, auto-created on first access

**Beyond Phase 12 (toward v1):**
- Phase 13: Media crate (upload, presets, derivatives)
- Phase 14: Admin panel (Tiptap rich text, drag-drop)
- Phase 15: Forms (YAML definitions, submissions)
- Phase 16: Search (FTS5/tsvector indexes)
- Phase 17: Authentication (JWT, sessions, RBAC)
- Phase 18: Webhooks (async delivery, HMAC signatures)
- Phase 19: Migrations (data transforms)
- Phase 20: Production hardening (metrics, observability)

Each phase:
- Builds on previous phases
- Adds one feature
- Testable in isolation
- Incremental value

---

## Summary

**Start with Phase 0 + Phase 1.**

Phase 0 proves toolchain (Docker, Rust, musl builds). Low risk, high confidence.

Phase 1 validates core architecture (YAML → typed Rust → validation → GraphQL) without storage complexity. Smallest possible feature that proves design works.

Both phases: ~1000 lines code, fully tested, runnable.

Next phases add storage, relations, localization incrementally. Each phase shippable, demonstrable.

No time estimates. Focus on incremental milestones, clear verification criteria.
