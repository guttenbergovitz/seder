# Seder contributor instructions

Seder is a Rust workspace for a self-hosted, headless-first CMS compiled to a
single `seder` binary (`crates/schema`, `crates/storage`, `crates/application`,
`crates/api`). Use these instructions for all code and documentation work in
this repository.

## Product direction and boundaries

- **Headless-first, single binary:** consuming applications own public
  frontends via REST (`/api/v1`), GraphQL (`/graphql`), and native MCP
  (`/mcp`). Do not expand deprecated public HTML routes (`ENABLE_PUBLIC_HTML`).
- **YAML schema vs database operational state:** content types, fields,
  taxonomies, localisation policies, and forms are code-defined in YAML; user
  accounts, sessions, personal API tokens, custom roles/permissions, MCP mode,
  and form submissions live in SQLite and PostgreSQL and are managed in Admin.
- **Storage parity:** any persistence change must be implemented in both
  `crates/storage/src/sqlite.rs` and `crates/storage/src/postgres.rs` with
  matching `Repository` trait semantics.
- **Centralised domain rules:** validation, localisation, search indexing,
  publication lifecycle, and role/field policy enforcement (`TypePolicy`) belong
  in `crates/application` so Admin, REST, GraphQL, and MCP never drift.
- **Design-system-first admin UI:** every reusable admin pattern belongs in
  `crates/api/src/admin/assets/components.css`, `crates/api/src/admin/ui.rs`,
  and the live `/design-system` catalogue (`crates/api/src/admin/catalogue/stories.rs`)
  before use in feature pages. Avoid inline `style=` attributes and verify both
  light and dark themes.

## Start and finish

- Read `README.md`, `STATUS.md`, and the relevant architecture or reference
  documents before changing behaviour. Check `git status` first and preserve
  existing work.
- Use `task --list` to discover project commands. Run the narrowest relevant
  checks while iterating; before handing off code changes, run `task check`
  (formatting, Clippy `-D warnings`, Rust tests, workspace check, docs) and,
  for admin UI or design-system changes, the Playwright browser suite
  (`npm --prefix crates/api/frontend run test:browser`).
- Keep changes minimal: prefer the standard library and existing dependencies;
  add a crate only for a clear need. Keep workspace dependencies and
  `Cargo.lock` in sync (`Cargo.lock` is committed for reproducible builds).
- Mark a known shortcut's limit where it is introduced, without adding comments
  that merely restate the code.
- `rtk` is an optional local wrapper for reducing high-volume CLI output. Use it
  when available for supported commands; run the command directly when exact
  output, shell syntax, or interactivity matters. Do not require it for setup or
  CI.
- Keep code, comments, commits, and repository documentation in British English.
- Follow `.agents/skills/rust-idioms/SKILL.md`: production code must propagate
  expected failures instead of using `unwrap`, avoid clones and heap ownership
  added only to satisfy the borrow checker, and justify necessary exceptions.
- Lints are enforced by the compiler (ADR 0092): `[workspace.lints]` in the root
  `Cargo.toml` denies `unwrap_used`, `expect_used`, `panic`, `todo`, `dbg_macro`,
  `clone_on_ref_ptr` and `unsafe_code`. Never add `#[allow]`; use
  `#[expect(lint, reason = "...")]`. `task lint:ratchet` counts the `missing_docs`
  and pedantic debt; a lint moves into the table once every crate is at zero
  (beads epic `seder-ykn`). `crates/api/tests/architecture.rs` guards crate
  layering and storage parity.

## Architecture and documentation

- Treat accepted ADRs as the record of architectural choices. Before a change
  that alters a system boundary, dependency, data model, API contract, or
  operational requirement, add an ADR using
  `documentation/adr/0000-template.md`, register it in
  `documentation/adr/README.md`, and follow the process there.
- Update `README.md`, `STATUS.md`, `documentation/ROADMAP.md`, and reference
  documentation in the same change when implementation or project status
  changes. Label proposals and planned work clearly; do not describe planned
  behaviour as implemented.
- Keep research in `documentation/research/` and link resulting decisions to an
  ADR. Prefer small, focused changes; supersede accepted ADRs with a new ADR
  rather than rewriting history.

## Git and handoff

- Work on a topic branch named `feature/<slug>`, `fix/<slug>`,
  `chore/<slug>`, or `docs/<slug>`.
- Use Conventional Commit subjects when committing:
  `type(scope): imperative summary` (for example,
  `docs(workflow): document the ADR process`). Do not commit or push unless the
  user asks.
- At handoff, report the change, commands run and their outcomes, and any
  remaining limitation. Do not claim checks passed if they were not run.

## Reusable guidance

- For creating or reviewing an architectural decision, follow
  `.agents/skills/architecture-decisions/SKILL.md`.
- For Rust implementation or review, follow
  `.agents/skills/rust-idioms/SKILL.md`.
- For admin UI changes, follow `.agents/skills/seder-design-style/SKILL.md`,
  read `documentation/design-system/README.md`, and follow
  `documentation/design-system/catalogue.md` to add or reuse shared primitives
  first, update affected examples, and check them in both themes.
- For user and developer documentation in `docs-site/` (Zola), follow
  `.agents/skills/seder-docs-writing/SKILL.md` (humanist, no-nonsense British
  English styled with Seder's design tokens and `components.css`) and verify
  with `task docs:build`.
- For project task tracking, follow `documentation/guides/beads.md`: run
  `bd prime` and `bd ready` before picking work, then claim and close issues
  against their acceptance criteria.
- Use normal, clear English in files and messages intended for the repository.
  Personal chat style preferences do not change project artefacts.

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:46cd31e7 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for persistent knowledge — do NOT use MEMORY.md files

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   bd dolt push
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**
- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->
