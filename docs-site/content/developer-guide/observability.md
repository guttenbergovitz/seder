+++
title = "Observability and OpenTelemetry"
description = "Structured tracing logs, W3C Trace Context propagation, opt-in Prometheus/OpenMetrics scraping, and OpenTelemetry OTLP/HTTP export."
weight = 11
+++

Seder ships production observability in the single binary without requiring an
external sidecar or C TLS libraries (ADR 0096). Health probes work out of the
box; structured JSON logs, Prometheus scraping, and OpenTelemetry OTLP export
are each controlled by standard environment variables.

## Health and readiness probes

| Endpoint | Purpose | Success | Failure |
| --- | --- | --- | --- |
| `GET /health` | Liveness check (process is running and serving HTTP). | `200 OK` (`ok`) | — |
| `GET /ready` | Readiness check (database connection is reachable). | `200 OK` JSON with `status: "ready"` and `version` | `503 Service Unavailable` JSON with `status: "not_ready"` |

Both endpoints return `Cache-Control: no-store` and omit verbose error details.

## Structured logging (`LOG_FORMAT`, `RUST_LOG`)

Server and background-worker diagnostics (HTTP requests, webhook deliveries,
scheduled publications, search indexing, Git mirror, retention sweeps, OIDC,
and storage failures) emit structured `tracing` events to `stderr`. Secrets,
bearer tokens, passwords, and signing keys are never logged.

- **`LOG_FORMAT=text`** (default): human-readable log lines for local
  development and journald.
- **`LOG_FORMAT=json`**: one JSON object per line with `timestamp`, `level`,
  `target`, active span fields (`request_id`, `trace_id`, `http.route`), and
  structured event fields for Loki, Datadog, or CloudWatch.
- **`RUST_LOG`**: standard `tracing_subscriber` filter syntax. Defaults to
  `seder=info,application=info,storage=info,warn`.

CLI subcommands (`seder verify`, `seder migrate`, `seder codegen`,
`seder content`, `seder roles`) keep clean human or `--json` output on
`stdout`/`stderr` without initialising background OTLP exporters.

## Request correlation and W3C Trace Context

Every HTTP request passes through Seder's observability middleware:

- **Request ID (`X-Request-Id`):** if the caller or reverse proxy sends a safe
  `X-Request-Id` (1–128 ASCII characters from `[A-Za-z0-9._-]`), Seder keeps
  it; otherwise it generates a random 128-bit hex identifier and echoes it on
  the response.
- **W3C `traceparent`:** incoming `traceparent` and `tracestate` headers are
  extracted with the standard W3C `TraceContextPropagator`, attached as the
  parent of the `http.request` span, and propagated back on the response when
  tracing is active.
- **Bounded route labels:** dynamic IDs, slugs, and tokens are collapsed into
  fixed route templates (`/api/v1/content/:type/:id`, `/media/:id/:file`,
  `/admin/records/:id`) so metric and trace cardinality stays bounded.

## Prometheus / OpenMetrics (`GET /metrics`)

Metrics scraping is **disabled by default** so operational counters never leak
on a public port without explicit configuration. Choose one of two patterns:

### Dedicated internal listener (recommended)

Bind metrics to a loopback or private interface completely separate from the
public HTTP port:

```sh
METRICS_BIND=127.0.0.1:9090 seder
```

This listener serves only `GET /metrics` and `GET /health`.

### Main server endpoint with Bearer token

Expose `GET /metrics` on the main server and protect it with a static token
checked in constant time:

```sh
METRICS_ENABLED=1 \
METRICS_BEARER_TOKEN="replace-with-a-long-random-secret" \
seder
```

Requests without `Authorization: Bearer <token>` receive `401 Unauthorized`.

### Exported metrics

| Metric | Type | Description |
| --- | --- | --- |
| `seder_build_info{version}` | gauge | Build version metadata (`1`). |
| `seder_process_uptime_seconds` | gauge | Seconds since server startup. |
| `seder_http_in_flight_requests` | gauge | Active HTTP requests currently being handled. |
| `seder_http_requests_total{method,route,status_class}` | counter | Completed HTTP requests grouped by normalised route and status class (`2xx`–`5xx`). |
| `seder_http_request_duration_seconds` | histogram | HTTP latency distribution (`0.005s` to `10s` buckets). |
| `seder_idempotency_replays_total` | counter | REST responses replayed from persisted `Idempotency-Key` records. |
| `seder_webhook_deliveries_total{outcome}` | counter | Webhook delivery attempts (`delivered`, `retrying`, `failed`). |
| `seder_scheduled_publications_total{outcome}` | counter | Scheduled publication and expiry outcomes (`published`, `expired`, `rejected`, `error`). |
| `seder_search_queries_total` | counter | Full-text search queries executed. |

## OpenTelemetry OTLP/HTTP export

OpenTelemetry export stays completely inactive (zero background threads, zero
network calls) until `OTEL_EXPORTER_OTLP_ENDPOINT` — or a signal-specific
override (`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` /
`OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`) — is set.

Seder exports traces and metrics using **OTLP/HTTP binary protobuf** over
pure-Rust TLS (`rustls` + `ring`, no `openssl-sys` or gRPC/`tonic`). Standard
collector port: `:4318`.

```sh
OTEL_SERVICE_NAME=seder-prod \
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 \
OTEL_TRACES_SAMPLER_ARG=0.25 \
LOG_FORMAT=json \
seder
```

Supported standard variables:

- `OTEL_SERVICE_NAME` (default `seder`; `service.version` is attached automatically)
- `OTEL_EXPORTER_OTLP_ENDPOINT` (base URL; `/v1/traces` and `/v1/metrics` are appended automatically)
- `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` and `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`
- `OTEL_EXPORTER_OTLP_HEADERS` (`key1=value1,key2=value2`, for collector auth headers)
- `OTEL_EXPORTER_OTLP_TIMEOUT` (batch export timeout in milliseconds)
- `OTEL_TRACES_SAMPLER_ARG` (parent-based trace sampling ratio `0.0` to `1.0`; default `1.0`)

On `SIGINT` or `SIGTERM`, Seder drains HTTP connections and flushes buffered
OpenTelemetry spans and metrics before exiting.
