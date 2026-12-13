# Documentation

## Conventions

- Write repository documentation in British English.
- Describe implemented behaviour as fact only when verified against code or a
  relevant check. Label intended behaviour as a proposal or plan.
- Put lasting architectural choices in `adr/`; follow the process in
  [adr/README.md](adr/README.md). Never rewrite accepted decision history.
- Keep product slices in [ROADMAP.md](ROADMAP.md), current implementation
  evidence in [../STATUS.md](../STATUS.md), and actionable work in Beads.
- Update the relevant architecture, reference and status documents when
  implementation changes.

## Structure

```text
documentation/
├── README.md
├── ROADMAP.md
├── adr/                  # accepted decisions and proposed decisions
├── architecture/         # current architecture and clearly labelled target
├── design-system/        # admin visual language, tokens and components
├── guides/               # contributor, development and Beads workflows
├── product/              # product charter and capability assessment
├── reference/            # current configuration and API references
└── research/             # comparative research feeding product decisions
```

Some existing architecture and reference documents describe planned
capabilities that are not implemented. Check the [capability assessment](product/assessment.md)
and the status labels before using them as current contracts.

## Reading order

1. [Product charter](product/charter.md) for mission and target developer
   experience.
2. [Capability assessment](product/assessment.md) for verified implementation
   and gaps.
3. [Architecture overview](architecture/00-overview.md) for current and
   proposed boundaries.
4. [ADR index and process](adr/README.md) for architectural choices.
5. [Design system](design-system/README.md) for the admin visual language,
   design tokens, responsive composition and component rules.
6. [Content type reference](reference/contenttypes-yaml.md) for current schema
   grammar.
7. [GraphQL API reference](reference/graphql-api.md) for the current list query.
8. [Roadmap](ROADMAP.md) for product slices; use Beads for task-level work.
