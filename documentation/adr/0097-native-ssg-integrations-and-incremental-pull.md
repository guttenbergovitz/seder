# ADR 0097: Native SSG integrations (`seder pull` for Zola/Hugo and Astro Content Loader)

- **Status:** Accepted
- **Date:** 2026-12-24

## Context

ADR 0095 introduced `GET /api/v1/manifest` (a single-snapshot list of published
records with `schema_version`, per-record `content_hash`, `revision`, outbound
`references`, and strong `ETag`/`304 Not Modified`) together with
`seder codegen ts`. That gave static site generators the server-side primitives
required for incremental builds, but consumers still had to write bespoke HTTP
sync scripts, `ETag`/`304` handling, `content_hash` diffing, reference-graph
invalidation, stale file deletion, and frontmatter formatting for each SSG.

Seder's target SSG consumers fall into two distinct architectural camps:

- **File-driven static generators (Zola, Hugo):** read Markdown files with
  TOML (`+++`) or YAML (`---`) frontmatter from disk (`content/`) and do not
  execute JavaScript loaders during builds.
- **JavaScript content-layer generators (Astro 5+):** load remote collections
  through the typed Content Layer API (`Loader` interface with persistent
  `store` and `meta`).

## Options considered

### Option A: `seder pull` in the single binary (Zola & Hugo) + zero-dependency TypeScript Astro Content Loader (`integrations/astro`)

- **Zola & Hugo:** add an HTTP-only `seder pull --url <base> --target zola|hugo --out <dir>`
  subcommand to the `seder` binary. It talks exclusively to public (or
  bearer-authenticated) HTTP endpoints (`/api/v1/manifest` and
  `/api/v1/content/{type}/{id}`), requires no database access, persists a small
  sync state file (`.seder-sync.json`), short-circuits on `304 Not Modified`,
  re-fetches only records whose `content_hash` or referenced dependencies
  changed, writes atomic TOML/YAML Markdown files, and deletes only previously
  tracked files that were unpublished.
- **Astro:** ship a self-contained, strict TypeScript (zero `any`, zero runtime
  dependencies) Content Layer loader under `integrations/astro/` that implements
  the same manifest + `If-None-Match` + `content_hash` + `references`
  incremental protocol against Astro's `store` and `meta`.
- **Benefits:** zero extra runtime dependencies for either Rust (reuses
  existing `reqwest` + `rustls`/`ring` and `serde_saphyr`) or Astro (standard
  Web `fetch`); works cleanly in CI/CD (GitHub Actions, Cloudflare Pages,
  Netlify) with cacheable state; preserves operator-authored files; fully
  testable end-to-end in CI.
- **Costs and risks:** adds one CLI subcommand (`pull`) to `SUBCOMMANDS` and a
  small TypeScript package under `integrations/astro/` to maintain alongside
  `crates/api/frontend`.

### Option B: External shell/Node scripts only

- **Benefits:** keeps the `seder` binary unchanged.
- **Costs and risks:** forces Zola and Hugo users (who often choose those tools
  specifically to avoid Node.js toolchains) to install Node or maintain fragile
  `curl`/`jq` scripts without atomic writes or dependency invalidation.

## Decision

Adopt **Option A**:

1. Add `seder pull` (`crates/api/src/pull.rs`, registered in `SUBCOMMANDS`)
   supporting `--target zola` (TOML `+++` frontmatter and non-destructive
   section `_index.md` creation) and `--target hugo` (YAML `---` frontmatter),
   with `--url`, `--out`, `--state`, `--type`, `--locale`, `--expand`,
   `--token` / `SEDER_TOKEN`, `--dry-run`, and `--json`.
2. Enforce HTTPS-by-default on `--url` (allowing plain `http://` only for
   loopback hosts `localhost`, `127.0.0.1`, `[::1]`), strict path-containment
   within `--out`, atomic file writes, and tracked-only stale deletion.
3. Invalidate dependents automatically via the manifest's `references` graph:
   when a referenced record changes or disappears, records referencing it are
   re-fetched in the same incremental run.
4. Provide a strict TypeScript, zero-`any`, zero-runtime-dependency Astro 5+
   Content Layer loader in `integrations/astro/` verified in CI with
   `tsc --strict --exactOptionalPropertyTypes --noUncheckedIndexedAccess` and
   unit tests (`node --test`).

## Consequences

- `seder pull` adds zero new crates to `Cargo.lock`.
- Both `seder pull` and `@seder-cms/astro-loader` share the exact same
  incremental contract (`If-None-Match` → `304`, `content_hash` diff,
  `references` cascade, tracked deletion), backed by `GET /api/v1/manifest`.
- CI verifies both the Rust end-to-end HTTP pull flow and the TypeScript Astro
  loader compilation and incremental sync tests on every commit.
