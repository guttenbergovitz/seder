# 25. Standalone default deployment

- Status: Proposed
- Date: 2026-12-12

## Context

ADR 0021 makes containerised development and production the default and
describes a scratch-based static binary image. The product mandate targets a
small self-hosted installation with one executable, configuration, writable
data directory and SQLite. PostgreSQL remains available, while containers
and external services are optional. A container-first default raises the
operational floor for the target audience.

## Decision

Proposed: make the documented default a directly runnable Seder executable
with SQLite, configuration and a writable data directory. Keep containers as
an optional development and deployment path. Keep PostgreSQL as a supported
alternative. Do not require Redis, Node.js, a queue service or orchestration.

This proposal would supersede the default-deployment portion of ADR 0021 if
accepted. Taskfile automation and reproducible Rust builds remain applicable.

## Alternatives considered

- **Keep container-first operations.** Consistent environments are useful, but
  require container tooling for the basic self-hosted case.
- **Support a direct binary and optional containers.** Adds documentation and
  release coverage for two paths while keeping the default installation
  simple.
- **Support only a direct binary.** Lowest operational burden, but removes a
  useful deployment and CI option without product evidence.

## Consequences

- Release and operational guides must describe configuration and writable
  paths for direct execution.
- CI should exercise the direct binary; container builds remain useful but
  are not the only deployment proof.
- PostgreSQL parity remains a separate verification obligation.
- This does not claim that a distributable binary or `seder init` command
  currently exists.

## Acceptance criteria

Before acceptance, demonstrate a clean direct install with a fresh SQLite
database, persistent content across restart, configurable paths, and an
optional PostgreSQL deployment. Record binary and runtime baselines.
