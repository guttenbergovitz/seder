//! Opt-in `OpenMetrics` / Prometheus metrics registry and HTTP endpoint (ADR 0096).
//!
//! Disabled by default so operational metrics are never exposed without explicit
//! operator consent. Operators enable metrics either:
//! - on the main HTTP server via `METRICS_ENABLED=1` (with optional
//!   `METRICS_BEARER_TOKEN` authentication), or
//! - on a dedicated internal listener via `METRICS_BIND=127.0.0.1:9090`.

use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use opentelemetry::{
    global,
    metrics::{Counter, Histogram},
    KeyValue,
};
use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

/// Histogram upper bounds in seconds for HTTP request latency.
const LATENCY_BUCKETS_SECS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// Operator configuration for metrics exposure.
#[derive(Debug, Clone, Default)]
pub struct MetricsConfig {
    /// Serve `GET /metrics` on the main server router.
    pub enabled: bool,
    /// Optional Bearer token required on `GET /metrics`.
    pub bearer_token: Option<String>,
    /// Optional dedicated internal bind address for `/metrics` and `/health`.
    pub bind: Option<SocketAddr>,
}

impl MetricsConfig {
    /// Reads `METRICS_ENABLED`, `METRICS_BEARER_TOKEN`, and `METRICS_BIND` from
    /// the environment, failing startup on invalid values.
    pub fn from_env() -> Result<Self, String> {
        let enabled = match env::var("METRICS_ENABLED") {
            Ok(raw) => parse_strict_bool("METRICS_ENABLED", &raw)?,
            Err(_) => false,
        };
        let bearer_token = env::var("METRICS_BEARER_TOKEN")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let bind = match env::var("METRICS_BIND") {
            Ok(raw) if !raw.trim().is_empty() => {
                let trimmed = raw.trim();
                let addr = trimmed.parse::<SocketAddr>().map_err(|error| {
                    format!("METRICS_BIND must be a valid host:port socket address (for example 127.0.0.1:9090), got {trimmed:?}: {error}")
                })?;
                Some(addr)
            }
            _ => None,
        };
        Ok(Self {
            enabled,
            bearer_token,
            bind,
        })
    }
}

/// Process-wide metrics store shared between HTTP middleware, REST handlers,
/// and the optional `/metrics` endpoint.
pub struct MetricsRegistry {
    started_at: Instant,
    in_flight_requests: AtomicU64,
    requests_total: Mutex<BTreeMap<(&'static str, &'static str, &'static str), u64>>,
    duration_buckets: [AtomicU64; 12],
    duration_sum_micros: AtomicU64,
    duration_count: AtomicU64,
    idempotency_replays_total: AtomicU64,
    otel_instruments: OnceLock<OtelHttpInstruments>,
}

struct OtelHttpInstruments {
    requests: Counter<u64>,
    duration_secs: Histogram<f64>,
}

impl MetricsRegistry {
    /// Creates an empty metrics registry.
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            in_flight_requests: AtomicU64::new(0),
            requests_total: Mutex::new(BTreeMap::new()),
            duration_buckets: std::array::from_fn(|_| AtomicU64::new(0)),
            duration_sum_micros: AtomicU64::new(0),
            duration_count: AtomicU64::new(0),
            idempotency_replays_total: AtomicU64::new(0),
            otel_instruments: OnceLock::new(),
        }
    }

    /// Attaches OpenTelemetry SDK instruments once the global meter provider has
    /// been initialised.
    pub fn attach_otel_meter(&self) {
        let meter = global::meter("seder");
        let requests = meter
            .u64_counter("seder.http.requests")
            .with_description("Total HTTP requests handled by Seder")
            .build();
        let duration_secs = meter
            .f64_histogram("seder.http.request.duration")
            .with_unit("s")
            .with_description("HTTP request duration in seconds")
            .build();
        let _ = self.otel_instruments.set(OtelHttpInstruments {
            requests,
            duration_secs,
        });
    }

    /// Marks an HTTP request as in-flight and returns an RAII guard that
    /// decrements the gauge on drop.
    pub fn enter_http_request(self: &Arc<Self>) -> InFlightGuard {
        self.in_flight_requests.fetch_add(1, Ordering::Relaxed);
        InFlightGuard {
            registry: Arc::clone(self),
        }
    }

    /// Records a completed HTTP request with bounded low-cardinality labels.
    pub fn record_http_request(
        &self,
        method: &'static str,
        route: &'static str,
        status: StatusCode,
        duration: Duration,
    ) {
        let status_class = status_class_label(status);
        {
            let mut map = self
                .requests_total
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *map.entry((method, route, status_class)).or_insert(0) += 1;
        }
        let secs = duration.as_secs_f64();
        let micros = u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
        self.duration_sum_micros
            .fetch_add(micros, Ordering::Relaxed);
        self.duration_count.fetch_add(1, Ordering::Relaxed);
        for (idx, bound) in LATENCY_BUCKETS_SECS.iter().enumerate() {
            if secs <= *bound {
                self.duration_buckets[idx].fetch_add(1, Ordering::Relaxed);
            }
        }
        self.duration_buckets[LATENCY_BUCKETS_SECS.len()].fetch_add(1, Ordering::Relaxed);

        if let Some(otel) = self.otel_instruments.get() {
            let attrs = [
                KeyValue::new("http.request.method", method),
                KeyValue::new("http.route", route),
                KeyValue::new("http.response.status_code", i64::from(status.as_u16())),
            ];
            otel.requests.add(1, &attrs);
            otel.duration_secs.record(secs, &attrs);
        }
    }

    /// Increments the counter of replayed REST `Idempotency-Key` responses.
    pub fn record_idempotency_replay(&self) {
        self.idempotency_replays_total
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Renders all process, HTTP, and domain metrics in Prometheus / `OpenMetrics`
    /// text exposition format (`0.0.4`).
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub fn render_openmetrics(&self) -> String {
        let mut out = String::with_capacity(2048);
        let version = env!("CARGO_PKG_VERSION");

        let _ = writeln!(out, "# HELP seder_build_info Build version metadata.");
        let _ = writeln!(out, "# TYPE seder_build_info gauge");
        let _ = writeln!(out, "seder_build_info{{version=\"{version}\"}} 1");

        let uptime = self.started_at.elapsed().as_secs_f64();
        let _ = writeln!(
            out,
            "# HELP seder_process_uptime_seconds Process uptime in seconds."
        );
        let _ = writeln!(out, "# TYPE seder_process_uptime_seconds gauge");
        let _ = writeln!(out, "seder_process_uptime_seconds {uptime:.3}");

        let in_flight = self.in_flight_requests.load(Ordering::Relaxed);
        let _ = writeln!(
            out,
            "# HELP seder_http_in_flight_requests Current number of active HTTP requests."
        );
        let _ = writeln!(out, "# TYPE seder_http_in_flight_requests gauge");
        let _ = writeln!(out, "seder_http_in_flight_requests {in_flight}");

        let _ = writeln!(
            out,
            "# HELP seder_http_requests_total Total HTTP requests handled by method, normalised route, and status class."
        );
        let _ = writeln!(out, "# TYPE seder_http_requests_total counter");
        let snapshot: Vec<((&'static str, &'static str, &'static str), u64)> = {
            let map = self
                .requests_total
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.iter().map(|(&k, &v)| (k, v)).collect()
        };
        for ((method, route, status_class), count) in snapshot {
            let _ = writeln!(
                out,
                "seder_http_requests_total{{method=\"{method}\",route=\"{route}\",status_class=\"{status_class}\"}} {count}"
            );
        }

        let _ = writeln!(
            out,
            "# HELP seder_http_request_duration_seconds HTTP request duration histogram in seconds."
        );
        let _ = writeln!(out, "# TYPE seder_http_request_duration_seconds histogram");
        for (idx, bound) in LATENCY_BUCKETS_SECS.iter().enumerate() {
            let count = self.duration_buckets[idx].load(Ordering::Relaxed);
            let _ = writeln!(
                out,
                "seder_http_request_duration_seconds_bucket{{le=\"{bound}\"}} {count}"
            );
        }
        let inf_count = self.duration_buckets[LATENCY_BUCKETS_SECS.len()].load(Ordering::Relaxed);
        let _ = writeln!(
            out,
            "seder_http_request_duration_seconds_bucket{{le=\"+Inf\"}} {inf_count}"
        );
        #[expect(clippy::cast_precision_loss, reason = "approximate value for display")]
        let sum_secs = (self.duration_sum_micros.load(Ordering::Relaxed) as f64) / 1_000_000.0;
        let total_count = self.duration_count.load(Ordering::Relaxed);
        let _ = writeln!(out, "seder_http_request_duration_seconds_sum {sum_secs:.6}");
        let _ = writeln!(
            out,
            "seder_http_request_duration_seconds_count {total_count}"
        );

        let replays = self.idempotency_replays_total.load(Ordering::Relaxed);
        let _ = writeln!(
            out,
            "# HELP seder_idempotency_replays_total Replayed REST responses served from stored Idempotency-Key records."
        );
        let _ = writeln!(out, "# TYPE seder_idempotency_replays_total counter");
        let _ = writeln!(out, "seder_idempotency_replays_total {replays}");

        let domain = application::observability::snapshot();
        let _ = writeln!(
            out,
            "# HELP seder_webhook_deliveries_total Outbound webhook delivery attempts by outcome."
        );
        let _ = writeln!(out, "# TYPE seder_webhook_deliveries_total counter");
        let _ = writeln!(
            out,
            "seder_webhook_deliveries_total{{outcome=\"delivered\"}} {}",
            domain.webhook_delivered
        );
        let _ = writeln!(
            out,
            "seder_webhook_deliveries_total{{outcome=\"retrying\"}} {}",
            domain.webhook_retrying
        );
        let _ = writeln!(
            out,
            "seder_webhook_deliveries_total{{outcome=\"failed\"}} {}",
            domain.webhook_failed
        );

        let _ = writeln!(
            out,
            "# HELP seder_scheduled_publications_total Scheduled publication and expiry outcomes."
        );
        let _ = writeln!(out, "# TYPE seder_scheduled_publications_total counter");
        let _ = writeln!(
            out,
            "seder_scheduled_publications_total{{outcome=\"published\"}} {}",
            domain.schedule_published
        );
        let _ = writeln!(
            out,
            "seder_scheduled_publications_total{{outcome=\"expired\"}} {}",
            domain.schedule_expired
        );
        let _ = writeln!(
            out,
            "seder_scheduled_publications_total{{outcome=\"rejected\"}} {}",
            domain.schedule_rejected
        );
        let _ = writeln!(
            out,
            "seder_scheduled_publications_total{{outcome=\"error\"}} {}",
            domain.schedule_error
        );

        let _ = writeln!(
            out,
            "# HELP seder_search_queries_total Full-text search queries executed."
        );
        let _ = writeln!(out, "# TYPE seder_search_queries_total counter");
        let _ = writeln!(out, "seder_search_queries_total {}", domain.search_queries);

        out
    }
}

impl Default for MetricsRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Decrements `seder_http_in_flight_requests` when the HTTP request finishes or
/// is cancelled.
pub struct InFlightGuard {
    registry: Arc<MetricsRegistry>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.registry
            .in_flight_requests
            .fetch_sub(1, Ordering::Relaxed);
    }
}

/// Global process metrics singleton so REST handlers and HTTP middleware share
/// one registry without polluting every internal struct signature.
static GLOBAL_METRICS: OnceLock<Arc<MetricsRegistry>> = OnceLock::new();

/// Returns the shared process-wide [`MetricsRegistry`].
pub fn global_metrics() -> Arc<MetricsRegistry> {
    Arc::clone(GLOBAL_METRICS.get_or_init(|| Arc::new(MetricsRegistry::new())))
}

/// State attached to the `/metrics` route.
#[derive(Clone)]
pub struct MetricsEndpointState {
    pub registry: Arc<MetricsRegistry>,
    pub bearer_token: Option<String>,
}

/// Serves `GET /metrics` in Prometheus / `OpenMetrics` text format, enforcing
/// `METRICS_BEARER_TOKEN` in constant time when configured.
pub async fn metrics_handler(
    State(state): State<MetricsEndpointState>,
    headers: HeaderMap,
) -> Response {
    if let Some(expected) = &state.bearer_token {
        let provided = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        let authorised = provided.is_some_and(|token| constant_time_eq(token, expected));
        if !authorised {
            let mut response = (
                StatusCode::UNAUTHORIZED,
                "Bearer token required for /metrics.",
            )
                .into_response();
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"seder-metrics\""),
            );
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return response;
        }
    }

    let body = state.registry.render_openmetrics();
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Builds the standalone internal router used when `METRICS_BIND` is set.
pub fn standalone_metrics_router(state: MetricsEndpointState) -> Router {
    Router::new()
        .route("/metrics", get(metrics_handler))
        .route("/health", get(|| async { (StatusCode::OK, "ok") }))
        .with_state(state)
}

fn status_class_label(status: StatusCode) -> &'static str {
    match status.as_u16() {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        _ => "5xx",
    }
}

fn constant_time_eq(provided: &str, expected: &str) -> bool {
    if provided.len() != expected.len() {
        return false;
    }
    provided
        .as_bytes()
        .iter()
        .zip(expected.as_bytes())
        .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

fn parse_strict_bool(name: &str, raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(format!(
            "{name} must be a boolean (1/0, true/false, yes/no, on/off), got {other:?}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn renders_valid_openmetrics_counters_and_histogram() {
        let registry = MetricsRegistry::new();
        registry.record_http_request(
            "GET",
            "/api/v1/content/:type",
            StatusCode::OK,
            Duration::from_millis(12),
        );
        registry.record_http_request(
            "POST",
            "/api/v1/content/:type",
            StatusCode::CREATED,
            Duration::from_millis(45),
        );
        registry.record_idempotency_replay();

        let text = registry.render_openmetrics();
        assert!(text.contains("seder_build_info{version="));
        assert!(text.contains(
            "seder_http_requests_total{method=\"GET\",route=\"/api/v1/content/:type\",status_class=\"2xx\"} 1"
        ));
        assert!(text.contains(
            "seder_http_requests_total{method=\"POST\",route=\"/api/v1/content/:type\",status_class=\"2xx\"} 1"
        ));
        assert!(text.contains("seder_http_request_duration_seconds_bucket{le=\"0.025\"} 1"));
        assert!(text.contains("seder_http_request_duration_seconds_bucket{le=\"0.05\"} 2"));
        assert!(text.contains("seder_http_request_duration_seconds_count 2"));
        assert!(text.contains("seder_idempotency_replays_total 1"));
    }

    #[tokio::test]
    async fn metrics_endpoint_enforces_optional_bearer_token() {
        let registry = Arc::new(MetricsRegistry::new());
        let app = standalone_metrics_router(MetricsEndpointState {
            registry,
            bearer_token: Some("scrape-secret-123".to_string()),
        });

        let unauth = app
            .clone()
            .oneshot(
                Request::get("/metrics")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let wrong = app
            .clone()
            .oneshot(
                Request::get("/metrics")
                    .header(header::AUTHORIZATION, "Bearer wrong")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

        let ok = app
            .oneshot(
                Request::get("/metrics")
                    .header(header::AUTHORIZATION, "Bearer scrape-secret-123")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(
            ok.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let body = to_bytes(ok.into_body(), 64 * 1024).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains("seder_build_info"));
    }
}
