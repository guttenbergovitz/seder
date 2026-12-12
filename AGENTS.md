# Seder contributor instructions

Seder is a Rust workspace for a headless-first CMS. Use these instructions for
all code and documentation work in this repository.

## Start and finish

- Read `README.md`, `STATUS.md`, and the relevant architecture or reference
  documents before changing behaviour. Check `git status` first and preserve
  existing work.
- Use `task --list` to discover project commands. `task check` runs formatting,
  Clippy, tests, and workspace checks; run the narrowest relevant commands while
  iterating and `task check` before handing off code changes when practical.
- Keep changes minimal: prefer the standard library and existing dependencies;
  add a crate only for a clear need. Mark a known shortcut's limit where it is
  introduced, without adding comments that merely restate the code.
- `rtk` is an optional local wrapper for reducing high-volume CLI output. Use it
  when available for supported commands; run the command directly when exact
  output, shell syntax, or interactivity matters. Do not require it for setup or
  CI.
- Do not add a dependency without a concrete need. Keep workspace dependencies
  and `Cargo.lock` in sync; `Cargo.lock` is committed for reproducible builds.
- Keep code, comments, commits, and repository documentation in British English.
- Follow `.agents/skills/rust-idioms/SKILL.md`: production code must propagate
  expected failures instead of using `unwrap`, avoid clones and heap ownership
  added only to satisfy the borrow checker, and justify necessary exceptions.

## Architecture and documentation

- Treat accepted ADRs as the record of architectural choices. Before a change
  that alters a system boundary, dependency, data model, API contract, or
  operational requirement, add an ADR using
  `documentation/adr/0000-template.md` and the process in
  `documentation/adr/README.md`.
- Update architecture, reference, and status documentation in the same change
  when implementation or project status changes. Label proposals and planned
  work clearly; do not describe planned behaviour as implemented.
- Keep implementation plans in `documentation/ROADMAP.md`; keep research in
  `documentation/research/` and link decisions that result from it to an ADR.
- Prefer small, focused changes. Do not silently broaden scope or rewrite
  accepted ADRs; supersede a decision with a new ADR.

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
- Use normal, clear English in files and messages intended for the repository.
  Personal chat style preferences do not change project artefacts.
