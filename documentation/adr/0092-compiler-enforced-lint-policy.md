# ADR 0092: Compiler-enforced lint policy and architecture test
- **Status:** Accepted
- **Date:** 2026-12-21
## Context
Seder's agent guidance said "do not use `unwrap` in production" and described the crate layering
in prose, but nothing enforced either. The gate is `cargo clippy --workspace --all-targets
--locked -- -D warnings`, so every lint set to `warn` is already a build failure. A lint can
therefore only enter the shared lint table once the whole workspace is clean for it.
Measured on production code (`cargo clippy --workspace --locked`, no `--all-targets`, so
`#[cfg(test)]` code is excluded), totals with the split schema / storage / application / api:

| Lint | Total | Split |
| --- | --- | --- |
| `unwrap_used`, `panic`, `todo`, `dbg_macro`, `unsafe` | 0 | 0 / 0 / 0 / 0 |
| `expect_used` | 1 | api `totp.rs` (HMAC accepts any key length) |
| `clone_on_ref_ptr` | 122 | 0 / 102 / 2 / 18 |
| `missing_docs` | 832 | 317 / 308 / 205 / 2 |
| pedantic `format_push_string` | 163 | 5 / 13 / 5 / 140 |
| pedantic `must_use_candidate` | 152 | 58 / 29 / 65 / 0 |
| pedantic `missing_errors_doc` | 133 | 20 / 5 / 108 / 0 |
| pedantic `map_unwrap_or` | 75 | 6 / 0 / 12 / 57 |
| pedantic `too_many_lines` | 55 | 5 / 2 / 7 / 41 |
| pedantic `wildcard_imports` | 54 | 0 / 0 / 10 / 44 |
| other pedantic lints | about 150 | about 25 lints with up to 20 hits each |

The code also held 23 `#[allow]` attributes, and `cargo deny check` had no configuration.
## Options considered
### Option A: Deny everything at once
- Benefits: the strictest result immediately.
- Costs and risks: about 1,800 pedantic and documentation hits would block the branch. A rewrite
  of that size cannot be reviewed.
### Option B: Warn everywhere
- Benefits: nothing breaks.
- Costs and risks: the gate uses `-D warnings`, so `warn` is `deny` in practice. Outside the gate
  warnings are ignored and the policy decays.
### Option C: Deny the clean lints, ratchet the rest
- Benefits: enforced from today for what is already true; the remainder is measured, tracked per
  crate and moves into the table as each crate reaches zero.
- Costs and risks: two places to look (`[workspace.lints]` and `task lint:ratchet`) until the
  ratchet is finished.
## Decision
Option C.
- **Workspace table.** The root `Cargo.toml` holds `[workspace.lints.rust]` with
  `unsafe_code = "forbid"` and `[workspace.lints.clippy]` with `unwrap_used`, `expect_used`,
  `panic`, `todo`, `dbg_macro` and `clone_on_ref_ptr` at `deny`. Every crate sets
  `[lints] workspace = true`. Cargo does not allow per-crate lint tables beside
  `workspace = true`, so there are no per-crate overrides.
- **`clone_on_ref_ptr`** exceeded the informal limit of about 40 fixes, but every hit was a
  mechanical `Arc::clone(&x)` rewrite, so it was fixed (including test code) instead of ratcheted.
- **Ratchet.** `missing_docs` and `clippy::pedantic` stay out of the table. `task lint:ratchet`
  counts them per crate on production code. It does not gate and is not part of `task check`.
  Beads epic `seder-ykn` holds one issue per crate per lint (`seder-ykn.5` to `.12`). A lint
  moves into `[workspace.lints]` only when all four crates are at zero, because the table is shared.
- **`#[allow]` is gone.** All 23 sites were converted or removed. `#[expect(lint, reason = "...")]`
  is the only way to waive a lint, and it fails the build when the lint stops firing.
  Remaining `#[expect]` attributes:
  - `clippy::too_many_arguments` (13): storage `rewrite_translation_in` in `sqlite.rs` and
    `postgres.rs`; api `render_write_error`, six editor functions, `settings` `commit` and
    GraphQL `search_documents`; application media `variant` and `service/search.rs` `search_page`.
  - `deprecated` (3): rustls `ring` default provider in application `geocode.rs`, `embed.rs`
    and `mailer.rs`, deprecated upstream.
  - `clippy::expect_used` (1): api `totp.rs` `code_at`.
  - `clippy::unwrap_used` (1): api `tests/graphql.rs` `create_test_schema`, a helper outside `#[test]`.
  - Removed because the lint does not fire at the current level: five pedantic `cast_*` allows
    (api `admin/media.rs`, application `media.rs`) and two `dead_code` allows. The casts need
    `#[expect]` again when pedantic is adopted.
- **`clippy.toml`** sets `allow-unwrap-in-tests`, `allow-expect-in-tests`,
  `allow-panic-in-tests` and `allow-dbg-in-tests`. These cover `#[test]` and `cfg(test)` code only.
- **`disallowed-methods` for `std::thread::sleep` was not adopted.** It cannot tell async from
  sync code and it hits the deliberate blocking wait at `crates/storage/src/sqlite.rs:557`.
- **`deny.toml`** (`task audit`, `cargo deny check`) sets the licence allow-list, bans
  `openssl-sys` and checks sources. Result on this branch: `advisories FAILED, bans ok, licenses
  ok, sources ok`. The advisories are `RUSTSEC-2026-0386` (tokio 1.53.1), `RUSTSEC-2026-0649`,
  `-0650`, `-0659` (serde_json 1.0.151), `RUSTSEC-2026-0459` (libsqlite3-sys 0.30.1, needs
  rusqlite 0.41 and Rust 1.89+) and `RUSTSEC-2023-0071` (rsa 0.9.10, no upstream fix). CI is
  therefore not gated on it yet; `seder-ykn.13` fixes or documents each advisory and then adds
  the CI step.
- **Architecture test** `crates/api/tests/architecture.rs` reads manifests and sources as text
  (no new dependency):
  1. dependencies point inwards: schema names no other workspace crate, storage names neither
     application nor api, application does not name api;
  2. schema and storage use no `axum`, `async_graphql`, `tower` or `hyper`;
  3. application uses `axum` only for `http`, `response` and `body` types, and never
     any other `axum` module (`Router`, `extract`, `routing`, also inside grouped `axum::{..}`
     imports) or `async_graphql`;
  4. `SqliteRepository` and `PostgresRepository` declare the same `Repository` methods. The
     compiler enforces required methods; this catches a defaulted method overridden in one backend only.
## Consequences
- New `unwrap`, `panic`, `todo`, `dbg!`, `unsafe` and `Rc`/`Arc` `.clone()` calls fail `task check`.
- Production `expect` needs a `#[expect(clippy::expect_used, reason = "...")]`.
- The architecture test is text-based. Manifest parsing covers plain, `[dependencies.foo]` and
  `[target.*]` tables for dependencies, dev-dependencies and build-dependencies, but not renamed
  packages (`package = "..."`).
- Documentation and pedantic debt stays visible through `task lint:ratchet` and beads.
- `cargo deny` is a local check until `seder-ykn.13` lands.

## Amendment (2026-12-25): ratchet complete

`schema`, `storage`, `application` and `api` are at zero for `missing_docs` and
`clippy::pedantic` on production code. Both lints are enforced by a crate-level `deny` in each
crate root rather than by `[workspace.lints]`: the shared table would also cover test code, which
the ratchet never measured. `storage`, `application` and `api` use
`cfg_attr(not(test), deny(...))`; `schema` denies both in all builds. This supersedes the
"moves into `[workspace.lints]`" rule in the decision above for these two lints.
