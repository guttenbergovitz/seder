# ADR 0046: Browser tests for editorial workflows

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

The Rust integration tests check the editor's routes and rendered markup.
The frontend build checks that the committed bundle is reproducible. Neither
exercises rich-text editors added after page load or overlapping reference
search requests. Both interactions have caused editorial regressions.

## Options considered

### Keep exercising these workflows manually

- Benefits: no browser tooling in CI.
- Costs and risks: regressions can reach a release between manual checks.

### Run browser scenarios in CI with Playwright Test

- Benefits: exercises the deployed HTML, CSS, JavaScript and authenticated
  routes together. Test-controlled responses reproduce asynchronous cases
  without relying on fixed delays.
- Costs and risks: adds a development-only npm dependency and Chromium
  installation to the CI runner.

## Decision

Use Playwright Test and Chromium for focused editorial workflows. Start the
ordinary API binary on loopback with an in-memory SQLite database, a small
fixture schema and test credentials. Pin Playwright in the frontend package.
Run the suite alongside the existing Rust and bundle checks in CI.

## Consequences

- Tests run without an external database, shared credentials or a deployed
  instance. The browser runner is outside the production asset bundle.
- The initial suite covers one browser engine. Rust tests remain responsible
  for storage and API contracts across backends.
