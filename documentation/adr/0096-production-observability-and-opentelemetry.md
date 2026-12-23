# ADR 0096: Production observability, structured logging, metrics, and OpenTelemetry

- **Status:** Accepted
- **Date:** 2026-12-23

## Context

Seder ships as a single self-hosted binary (`seder`) targeting teams that value
operational predictability and verifiable guarantees (ADR 0093). Health probes
(`GET /health`, `GET /ready`) already exist, and `tracing` is already present in
the dependency graph via `axum` and `hyper`, but runtime diagnostics are still
ad hoc:

- Server errors and background worker failures (webhooks, scheduled
  publications, search indexing, Git mirror, OIDC) are written with unstructured
  `eprintln!` calls, with no log levels, no JSON format for log aggregators, and
  no request or trace correlation.
- Incoming HTTP requests do not propagate W3C Trace Context (`traceparent`) or
  `X-Request-Id`, making it hard to trace slow requests or failures across a
  reverse proxy, Seder, and downstream webhooks.
- There is no metrics endpoint for Prometheus/OpenMetrics scraping and no
  standard OpenTelemetry OTLP exporter for distributed tracing.

At the same time, Seder must preserve its single-binary footprint, stay free of
C TLS (`openssl-sys` is banned in `deny.toml`), keep `crates/schema`,
`crates/storage`, and `crates/application` decoupled from transport/SDK crates,
and never expose operational metrics publicly by default.

## Options considered

### Option A: Structured `tracing`, opt-in OpenMetrics `/metrics`, and official OpenTelemetry SDK over OTLP/HTTP (without gRPC/`tonic`)

- **Logging & correlation:** `tracing` + `tracing-subscriber` (`RUST_LOG`,
  `LOG_FORMAT=text|json`), HTTP middleware propagating W3C `traceparent` and
  `X-Request-Id` with low-cardinality route labels, and structured spans across
  HTTP surfaces and background workers.
- **Metrics:** lightweight atomic OpenMetrics/Prometheus text registry exposed
  only when explicitly enabled (`METRICS_ENABLED=1` with optional
  `METRICS_BEARER_TOKEN`, or isolated on a dedicated internal listener via
  `METRICS_BIND`), plus OTLP metrics export when OpenTelemetry is configured.
- **OpenTelemetry:** official `opentelemetry`, `opentelemetry_sdk`,
  `tracing-opentelemetry`, and `opentelemetry-otlp` using `http-proto` over
  `reqwest` + `rustls` (no `tonic`, no `openssl-sys`), activated strictly when
  `OTEL_EXPORTER_OTLP_ENDPOINT` (or signal-specific endpoint variables) is set.
- **Benefits:** full compliance with standard `OTEL_*` environment variables,
  W3C Trace Context, and every major OTLP collector (Grafana Alloy/Tempo,
  OpenTelemetry Collector, Jaeger, Honeycomb, Datadog); zero network activity
  when unconfigured; pure-Rust TLS; modest dependency footprint compared to
  gRPC.
- **Costs and risks:** adds `opentelemetry*` + `reqwest` (rustls) to `crates/api`
  and `tracing` to `crates/application`; OTLP/gRPC (`:4317`) is not compiled in
  (collectors accept OTLP/HTTP on `:4318`).

### Option B: Custom minimal OTLP/HTTP JSON exporter over `ureq`

- **Benefits:** smallest dependency delta.
- **Costs and risks:** custom protocol maintenance, partial support for `OTEL_*`
  sampling/resource/header conventions, and no standard SDK metrics pipeline.

### Option C: Full OpenTelemetry SDK with both OTLP/gRPC (`tonic`) and OTLP/HTTP

- **Benefits:** supports native `:4317` gRPC collectors directly.
- **Costs and risks:** significantly larger dependency graph and longer release
  builds for minimal practical benefit, since virtually all modern OTel
  collectors enable OTLP/HTTP (`:4318`) alongside gRPC.

## Decision

Adopt **Option A**:

1. **Crate layering:** keep `opentelemetry*` and `tracing-subscriber` strictly
   inside `crates/api`. `crates/application` depends only on `tracing` and
   exposes lightweight atomic domain counters (`application::observability`) so
   domain services remain independent of any telemetry exporter.
2. **Structured logging (`LOG_FORMAT`, `RUST_LOG`):** initialise
   `tracing-subscriber` on server startup with `LOG_FORMAT=text` (default) or
   `LOG_FORMAT=json`, and replace server/worker `eprintln!` calls with
   structured `tracing::error!`/`warn!`/`info!` events without ever logging
   secrets or credentials. CLI subcommands keep clean human/JSON output on
   `stdout`/`stderr`.
3. **W3C Trace Context & request correlation:** install the global W3C
   `TraceContextPropagator` and an HTTP tracing middleware that extracts
   `traceparent`, assigns or sanitises `X-Request-Id`, records normalised
   low-cardinality route labels, and echoes `X-Request-Id` and `traceparent` in
   responses.
4. **Opt-in metrics (`METRICS_ENABLED`, `METRICS_BEARER_TOKEN`, `METRICS_BIND`):**
   disabled by default (`GET /metrics` returns `404`). Operators enable
   OpenMetrics/Prometheus scraping either on the main server with
   `METRICS_ENABLED=1` (and optional constant-time `METRICS_BEARER_TOKEN`) or on
   an isolated internal bind address via `METRICS_BIND` (for example
   `127.0.0.1:9090`).
5. **Opt-in OpenTelemetry OTLP/HTTP:** activated only when
   `OTEL_EXPORTER_OTLP_ENDPOINT` (or `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` /
   `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`) is configured, using `http-proto` over
   pure-Rust TLS (`rustls`), respecting `OTEL_SERVICE_NAME`,
   `OTEL_EXPORTER_OTLP_HEADERS`, and `OTEL_TRACES_SAMPLER_ARG`, and flushing
   cleanly on graceful shutdown (`SIGINT`/`SIGTERM`).

## Consequences

- `crates/api` gains `tracing-subscriber`, `tracing-opentelemetry`,
  `opentelemetry`, `opentelemetry_sdk`, and `opentelemetry-otlp` (`http-proto` +
  `reqwest-rustls`, no `tonic`, no `openssl-sys`); `crates/application` gains a
  direct `tracing` dependency (already present in `Cargo.lock`).
- `cargo deny --locked check` continues to ban `openssl-sys` and verify all
  licences; `THIRD-PARTY-NOTICES.md` must be refreshed to reflect the new
  crates.
- `crates/api/src/main.rs` adds graceful shutdown handling so buffered OTel
  spans and metrics flush before process exit.
- Route labels in HTTP metrics and spans must remain bounded (never embedding
  raw record IDs or slugs) to prevent cardinality explosions in Prometheus or
  OTLP backends.
