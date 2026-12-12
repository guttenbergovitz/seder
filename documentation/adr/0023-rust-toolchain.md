# 23. Pin the Rust toolchain

- Status: accepted
- Date: 2026-12-12

## Context

The local environment, CI, and Docker development and production builds used
different Rust versions. This makes compiler behaviour and dependency
compatibility harder to reproduce.

## Decision

Use Rust 1.100.1 as the pinned toolchain in `rust-toolchain.toml`, CI, and both
Docker build images. Set `rust-version = "1.100"` for every workspace package
to declare the minimum supported Rust minor version.

When adopting a newer stable release, update these pins together and verify the
workspace on that exact release. Do not use a moving `stable` or `latest` tag
for project builds.

## Consequences

- rustup selects the repository toolchain for local Cargo commands.
- CI and container builds use the same Rust point release.
- Contributors must update the toolchain decision and pins together when
  raising the supported Rust version.
