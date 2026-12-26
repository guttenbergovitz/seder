# 21. Development and deployment setup

- Status: accepted
- Date: 2026-07-22

## Context

Development requires PostgreSQL for integration tests, hot reload for rapid
iteration, and consistent environment across machines. Production deployment
needs minimal container images, static binaries, and reproducible builds.

## Decision

Containerised development and production environments. Task automation via
Taskfile. Pure Rust dependencies for static linking.

### Development environment

Docker Compose stack:
- Rust development container with `cargo-watch` hot reload
- PostgreSQL 16 for integration tests
- SQLite files in mounted volume
- Source code mounted as volume (host ↔ container sync)

Hot reload on file changes. No rebuild for code edits, only dependency changes.

### Production deployment

Multi-stage Dockerfile:
1. Builder stage: compile static musl binary
2. Runtime stage: scratch base image + binary only

Output: ~8-15MB container image, no runtime dependencies.

### Task automation

Taskfile (task runner, Go-based, simpler than Make):
- `task dev` — start development containers, attach logs
- `task test` — run unit + integration tests (both databases)
- `task build` — compile production binary
- `task lint` — clippy + rustfmt
- `task clean` — remove build artifacts, stop containers

### Pure Rust dependencies

Avoid native C libraries for static linking:

| Need           | Avoid              | Use                          |
|----------------|--------------------|------------------------------|
| PostgreSQL     | `sqlx` + libpq     | `tokio-postgres` (pure Rust) |
| SQLite         | system libsqlite3  | `rusqlite` with `bundled`    |
| TLS            | OpenSSL            | `rustls`                     |
| Compression    | zlib               | `flate2` with Rust backend   |

Result: `x86_64-unknown-linux-musl` target produces fully static binary.

## Implementation

### Directory structure

```
seder/
├── docker/
│   ├── Dockerfile          # production multi-stage
│   ├── Dockerfile.dev      # development with cargo-watch
│   └── docker-compose.yml  # dev stack
├── Taskfile.yml
├── Cargo.toml              # workspace root
├── .dockerignore
├── crates/
│   ├── schema/
│   ├── storage/
│   ├── api/
│   ├── media/
│   └── admin/
└── contenttypes.yaml
```

### docker-compose.yml

Services:
- `app` — Rust dev server with cargo-watch, port 3000
- `postgres` — PostgreSQL 16, port 5432
- `postgres-test` — isolated instance for integration tests, port 5433

Volumes:
- `./` mounted to `/workspace` (source sync)
- `cargo-cache` for dependencies (persist across restarts)
- `target-cache` for build artifacts (faster rebuilds)
- `postgres-data` for database persistence

Environment variables from `.env` file (gitignored, `.env.example` committed).

### Dockerfile (production)

```dockerfile
# Stage 1: Build
FROM rust:1.75-alpine AS builder
RUN apk add --no-cache musl-dev
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --target x86_64-unknown-linux-musl

# Stage 2: Runtime
FROM scratch
COPY --from=builder /build/target/x86_64-unknown-linux-musl/release/seder /seder
COPY contenttypes.yaml /contenttypes.yaml
ENTRYPOINT ["/seder"]
```

Size: 8-15MB (after strip + LTO).

### Taskfile.yml

```yaml
version: '3'

tasks:
  dev:
    desc: Start development environment
    cmds:
      - docker compose up

  test:
    desc: Run all tests
    cmds:
      - cargo test --workspace

  test:integration:
    desc: Run integration tests against both databases
    cmds:
      - docker compose up -d postgres postgres-test
      - cargo test --workspace --features integration-tests
      - docker compose down

  build:
    desc: Build production binary
    cmds:
      - cargo build --release --target x86_64-unknown-linux-musl

  build:docker:
    desc: Build production Docker image
    cmds:
      - docker build -f docker/Dockerfile -t seder:latest .

  lint:
    desc: Run linters
    cmds:
      - cargo clippy --workspace -- -D warnings
      - cargo fmt --check

  clean:
    desc: Clean build artifacts
    cmds:
      - cargo clean
      - docker compose down -v
```

### Environment configuration

`.env.example` (committed):
```bash
# Database
DATABASE_URL=postgresql://seder:secret@postgres:5432/seder
SQLITE_PATH=/data/seder.db

# Auth
JWT_SECRET=change-this-in-production

# Media
MEDIA_STORAGE=disk
MEDIA_PATH=/data/media

# Server
HOST=0.0.0.0
PORT=3000
```

`.env` (gitignored, created from example on first run).

## Rationale

### Why Docker Compose for dev?

- Consistent PostgreSQL version across team
- Isolated test database (parallel test runs)
- No local PostgreSQL install required
- Volume mounts = instant code reload

### Why Taskfile over Make?

- Cross-platform (Windows, macOS, Linux)
- YAML syntax (simpler than Makefile)
- Built-in dependencies between tasks
- Better error messages

### Why musl over glibc?

- Static binary (no libc version mismatch)
- Smaller scratch-based images
- Portable across distributions

Trade-off: musl slightly slower than glibc (~5-10%). Acceptable for CMS workload.

### Why cargo-watch over manual restart?

- Sub-second reload on save
- Catches compile errors immediately
- Development velocity 10x vs manual restart

## Consequences

- Local development requires Docker + Docker Compose installed.
- First `task dev` downloads images, caches dependencies (~5-10 min). Subsequent starts <10 sec.
- Production build takes ~5 min (full workspace compile). CI caching reduces to ~2 min.
- Cross-compilation from macOS/Windows requires Docker (musl toolchain not native).
- Integration tests run in CI against both SQLite and PostgreSQL (separate test tasks).
- `.env` must be created manually from `.env.example` (documented in README).
- Database migrations applied automatically on startup (fail-fast if schema hash mismatch, per ADR 0016).

## Non-goals

- Multi-architecture builds (ARM64) deferred until demanded (superseded on 2026-12-26:
  releases carry a Linux ARM64 binary and publish an x86_64 and ARM64 image to `ghcr.io`)
- Kubernetes manifests (simple deployments use docker-compose or managed platforms)
- Local non-Docker development (possible but not documented; requires manual PostgreSQL install)
