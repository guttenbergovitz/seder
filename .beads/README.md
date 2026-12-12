# Beads workspace

This repository uses Beads (`bd`) to track actionable work. Start with
`bd prime`, then `bd ready`; see
[`documentation/guides/beads.md`](../documentation/guides/beads.md) for the
project workflow and remote sync policy.

The local Dolt database is ignored by Git. Versioned configuration names the
repository's Dolt remote; syncing issue history is a separate operation from
committing source changes and requires explicit authorisation.
