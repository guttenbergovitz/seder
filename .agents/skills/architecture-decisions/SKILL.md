---
name: architecture-decisions
description: Create or review Seder Architecture Decision Records using the repository's ADR process.
---

# Architecture decisions

Use this guidance when a change affects system boundaries, dependencies, data
models, API contracts, security posture, or operational requirements.

1. Read `documentation/adr/README.md` and search existing ADRs for the topic.
2. Check `STATUS.md`, `ROADMAP.md`, architecture documents, and relevant
   research so the decision reflects the current project.
3. If the choice is genuinely architectural, copy
   `documentation/adr/0000-template.md` to the next number. Do not create an
   ADR for routine implementation details.
4. Write context, credible options with trade-offs, a clear decision, and
   consequences. Mark it Proposed until accepted.
5. Link relevant research and update the ADR index. Once accepted, preserve it;
   record later changes in a new ADR and mark the earlier one superseded.
6. Keep implementation status in `STATUS.md` and `ROADMAP.md`, not in the ADR.
