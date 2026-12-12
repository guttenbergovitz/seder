# Beads issue tracking

Seder uses [Beads (`bd`)](https://github.com/gastownhall/beads) for durable
project work. `documentation/ROADMAP.md` records product slices and outcomes;
Beads records actionable issues, dependencies and status.

## Start work

```sh
bd prime
bd ready
bd show <issue-id>
bd update <issue-id> --claim
```

Before implementation, claim a ready issue or create one with a clear
description and acceptance criteria. Use parent epics for large efforts and
dependencies for actual blockers. Do not copy the backlog into Markdown TODO
lists.

## Finish work

Close an issue only after its acceptance criteria are met and the relevant
behaviour and checks have evidence. Leave unfinished work open and record the
blocker or next step in Beads.

```sh
bd close <issue-id> --reason="Acceptance criteria met; verification recorded"
bd ready
```

## Storage and synchronisation

The local Dolt database under `.beads/` is the source of truth. The database
files are ignored by Git; the project configuration and hooks are versioned.
`.beads/issues.jsonl`, when generated, is an export rather than a backup or
sync mechanism. Cross-machine collaboration uses Beads Dolt sync on
`refs/dolt/data`, separate from source branches. Do not run `bd dolt push`,
`git push`, or other remote writes without explicit authorisation. A fresh
clone must bootstrap the Beads data after that data has been published.

See [Beads sync concepts](https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md)
and [sync setup](https://github.com/gastownhall/beads/blob/main/docs/getting-started/sync-setup.md).
