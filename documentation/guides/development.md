# Development workflow

## Setup and commands

Install rustup and [Task](https://taskfile.dev/). The repository's
`rust-toolchain.toml` selects the exact compiler and required components. Run
`task --list` for available project commands. `task dev` starts the local
Docker Compose environment. Rust dependencies are resolved with Cargo.

The Compose app is available at `http://127.0.0.1:3000` and sets
`admin` as both the username and password for local development. The app
and PostgreSQL ports are bound to the host loopback address.

Compose enables the [component catalogue](../design-system/catalogue.md)
at `http://127.0.0.1:3000/design-system`. The catalogue guide covers
direct server runs and how to verify UI changes.

Common commands:

| Command | Purpose |
| --- | --- |
| `task dev:force` | Start the local app and acknowledge removed fields or types that still hold values |
| `task schema:plan` | Report what the next start does with a changed content schema, without writing |
| `task format` | Format the workspace |
| `task format-check` | Check formatting without changing files |
| `task test` | Run workspace tests |
| `task test-postgres` | Run ignored PostgreSQL tests using `DATABASE_URL` |
| `task lint` | Run Clippy across targets with warnings denied |
| `task check` | Run the local formatting, lint, test, compile, and documentation checks |
| `task doc` | Build Rust documentation and reject rustdoc warnings |

PostgreSQL tests are ignored in the default workspace run and shown as ignored
by Cargo. Start a test database, set `DATABASE_URL` to its connection string,
then run `task test-postgres`. The tests run in parallel, also against a
fresh database. Connection errors fail the explicitly invoked suite.

After changing `contenttypes.yaml`, run `task schema:plan` (outside Compose,
`cargo run --locked -p api -- schema-plan`) to see what the next start does: it lists field-level changes, validates every current
document and published snapshot against the new schema, and exits with 0
(start proceeds), 2 (needs acknowledgement) or 1 (start refused). Comments
and formatting are not changes. A start accepts the change on its own when
all stored content fits the new schema
([ADR 0055](../adr/0055-semantic-schema-change-checks.md)).

If only values of removed fields or records of removed types remain, run
`task dev:force` once, then return to `task dev`. The values stay in
storage but are no longer editable; an editor save drops removed fields.
Any other invalid stored value refuses the start even with
acknowledgement, and the report names each record, version and path.

Before changing cardinality on a populated field,
back up the database, stop writers, and explicitly migrate the affected
values in both versions. For example, changing a single select to multiple
selection requires converting `"news"` to `["news"]`. For the reverse
change, decide which value to retain from each array before choosing how to
represent an empty selection.

## Run the editorial workflow

From the repository root, set an administrator username and password. A
GraphQL bearer token is optional for browser editing but required for GraphQL
mutations. Disable Secure cookies only when testing over local plain HTTP:

    export ADMIN_USERNAME=editor
    export ADMIN_PASSWORD='<choose a private password>'
    export GRAPHQL_ADMIN_TOKEN='<choose a separate private token>'
    export COOKIE_SECURE=0
    cargo run --locked -p api

Every setting is listed in the
[configuration reference](../reference/configuration.md), and
[`.env.example`](../../.env.example) has a commented copy. For production,
see the [deployment guide](deployment.md).

Uploaded media are stored under `MEDIA_PATH` (default `./data/media`).
`MEDIA_MAX_BYTES` limits one file (default 20 MiB, at most 100 MiB).
Image variants are cached under `MEDIA_PATH/cache`. Set `MEDIA_PRESETS` to a
TOML file of `[presets.<name>]` tables to replace the default `thumb`,
`card` and `large` presets ([ADR 0052](../adr/0052-media-derivative-urls-and-presets.md)).

Open /admin/login, create an article, save the draft, preview it, then use
Publish to expose it at /articles/<record-id>. Public GraphQL queries return
only published snapshots. A draft can be requested through an authorised
admin preview; it is not publicly visible. Restarting the process preserves
content and publication state, but clears in-memory admin sessions. Set
COOKIE_SECURE back to its default (enabled) behind HTTPS.

## Browser regression tests

With Node.js 24 and the workspace Rust toolchain installed, run from
`crates/api/frontend`:

```sh
npm ci
npm exec -- playwright install chromium
npm run test:browser
```

The runner starts an isolated API on loopback port 39334 and uses a fixture
schema and an in-memory SQLite database. Use `npm run test:browser -- --headed`
to watch the scenarios. CI runs the same suite after checking the committed
admin bundle. See [ADR 0046](../adr/0046-editor-browser-tests.md).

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
