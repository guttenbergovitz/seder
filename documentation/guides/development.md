# Development workflow

## Setup and commands

Install rustup and [Task](https://taskfile.dev/). The repository's
`rust-toolchain.toml` selects the exact compiler and required components. Run
`task --list` for available project commands. `task dev` starts the local
Docker Compose environment. Rust dependencies are resolved with Cargo.

Common commands:

| Command | Purpose |
| --- | --- |
| `task format` | Format the workspace |
| `task format-check` | Check formatting without changing files |
| `task test` | Run workspace tests |
| `task lint` | Run Clippy across targets with warnings denied |
| `task check` | Run the local formatting, lint, test, compile, and documentation checks |
| `task doc` | Build Rust documentation and reject rustdoc warnings |

## Change workflow

1. Check the current branch and working tree. Preserve unrelated changes.
2. Read `STATUS.md` and the documentation relevant to the change.
3. Make the smallest change that completes the task. Add or update tests for
   changed behaviour.
4. Update documentation that no longer describes the implementation. Record
   architectural choices before implementing them, following
   [the ADR process](../adr/README.md).
5. Run relevant checks and `task check` for code changes. Report checks that
   could not be run and why.
6. Hand off the branch and a concise summary. Do not commit or push unless
   requested.

## Documentation map

- `architecture/` describes the implemented system and its boundaries.
- `adr/` records accepted, superseded, or proposed architectural decisions.
- `reference/` specifies formats and interfaces used by contributors and
  clients.
- `research/` contains source analysis; it is not a statement of project
  behaviour.
- `ROADMAP.md` and `STATUS.md` distinguish planned work from implemented work.
