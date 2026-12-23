//! Structured tracing, W3C Trace Context propagation, and optional OpenTelemetry
//! OTLP/HTTP export (ADR 0096).

use crate::metrics::MetricsRegistry;
use axum::{
    extract::{Request, State},
    http::{HeaderName, HeaderValue, Method},
    middleware::Next,
    response::Response,
};
use opentelemetry::{
    global,
    trace::{TraceContextExt, TracerProvider as _},
    KeyValue,
};
use opentelemetry_http::{HeaderExtractor, HeaderInjector};
use opentelemetry_otlp::{MetricExporter, Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{
    metrics::SdkMeterProvider,
    propagation::TraceContextPropagator,
    trace::{Sampler, SdkTracerProvider},
    Resource,
};
use std::{env, sync::Arc, time::Instant};
use tracing::Instrument as _;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Registry};

/// Response header echoed on every HTTP request for log/support correlation.
pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

/// Output format for server logs written to `stderr`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Text,
    Json,
}

/// Operator configuration for logging and OpenTelemetry export.
#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    pub log_format: LogFormat,
    pub log_filter: String,
    pub service_name: String,
    pub otlp_traces_enabled: bool,
    pub otlp_metrics_enabled: bool,
    pub trace_sample_ratio: Option<f64>,
}

impl TelemetryConfig {
    /// Parses `LOG_FORMAT`, `RUST_LOG`, and standard `OTEL_*` variables.
    pub fn from_env() -> Result<Self, String> {
        let log_format = match env::var("LOG_FORMAT") {
            Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "" | "text" | "pretty" => LogFormat::Text,
                "json" => LogFormat::Json,
                other => {
                    return Err(format!(
                        "LOG_FORMAT must be 'text' or 'json', got {other:?}"
                    ));
                }
            },
            Err(_) => LogFormat::Text,
        };
        let log_filter = env::var("RUST_LOG")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "seder=info,application=info,storage=info,warn".to_string());
        let service_name = env::var("OTEL_SERVICE_NAME")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "seder".to_string());

        let has_base_endpoint = env_non_empty("OTEL_EXPORTER_OTLP_ENDPOINT");
        let otlp_traces_enabled =
            has_base_endpoint || env_non_empty("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT");
        let otlp_metrics_enabled =
            has_base_endpoint || env_non_empty("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT");

        let trace_sample_ratio = match env::var("OTEL_TRACES_SAMPLER_ARG") {
            Ok(raw) if !raw.trim().is_empty() => {
                let parsed = raw.trim().parse::<f64>().map_err(|_| {
                    format!(
                        "OTEL_TRACES_SAMPLER_ARG must be a float between 0.0 and 1.0, got {raw:?}"
                    )
                })?;
                if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
                    return Err(format!(
                        "OTEL_TRACES_SAMPLER_ARG must be between 0.0 and 1.0, got {raw:?}"
                    ));
                }
                Some(parsed)
            }
            _ => None,
        };

        Ok(Self {
            log_format,
            log_filter,
            service_name,
            otlp_traces_enabled,
            otlp_metrics_enabled,
            trace_sample_ratio,
        })
    }
}

/// Owns the optional OpenTelemetry SDK providers so buffered spans and metrics
/// are flushed cleanly when the server shuts down.
pub struct TelemetryGuard {
    tracer_provider: Option<SdkTracerProvider>,
    meter_provider: Option<SdkMeterProvider>,
}

impl TelemetryGuard {
    /// Flushes and shuts down any active OpenTelemetry providers without
    /// starving the Tokio reactor driving the HTTP exporter.
    pub async fn shutdown(self) {
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(provider) = self.tracer_provider {
                if let Err(error) = provider.shutdown() {
                    tracing::warn!(error = %error, "OpenTelemetry tracer provider shutdown failed");
                }
            }
            if let Some(provider) = self.meter_provider {
                if let Err(error) = provider.shutdown() {
                    tracing::warn!(error = %error, "OpenTelemetry meter provider shutdown failed");
                }
            }
        })
        .await;
    }
}

/// Initialises the global `tracing` subscriber, W3C `TraceContextPropagator`,
/// and (when configured via `OTEL_EXPORTER_OTLP_*`) OTLP/HTTP trace and metric
/// exporters using pure-Rust TLS (`rustls` + `ring`).
pub fn init_server_telemetry(
    config: &TelemetryConfig,
    metrics: &MetricsRegistry,
) -> Result<TelemetryGuard, String> {
    // `reqwest` uses `rustls-no-provider` so we install the shared `ring`
    // crypto provider once without pulling in `aws-lc-sys` or OpenSSL.
    install_ring_crypto_provider();

    global::set_text_map_propagator(TraceContextPropagator::new());

    let resource = Resource::builder()
        .with_service_name(config.service_name.clone())
        .with_attribute(KeyValue::new("service.version", env!("CARGO_PKG_VERSION")))
        .build();

    let tracer_provider = if config.otlp_traces_enabled {
        let exporter = SpanExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .build()
            .map_err(|error| format!("cannot initialise OTLP trace exporter: {error}"))?;
        let sampler = match config.trace_sample_ratio {
            Some(ratio) => Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(ratio))),
            None => Sampler::ParentBased(Box::new(Sampler::AlwaysOn)),
        };
        let provider = SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_sampler(sampler)
            .with_batch_exporter(exporter)
            .build();
        global::set_tracer_provider(provider.clone());
        Some(provider)
    } else {
        None
    };

    let meter_provider = if config.otlp_metrics_enabled {
        let exporter = MetricExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .build()
            .map_err(|error| format!("cannot initialise OTLP metric exporter: {error}"))?;
        let provider = SdkMeterProvider::builder()
            .with_resource(resource)
            .with_periodic_exporter(exporter)
            .build();
        global::set_meter_provider(provider.clone());
        metrics.attach_otel_meter();
        Some(provider)
    } else {
        None
    };

    let env_filter = EnvFilter::try_new(&config.log_filter)
        .map_err(|error| format!("invalid RUST_LOG filter {:?}: {error}", config.log_filter))?;

    let otel_layer = tracer_provider.as_ref().map(|provider| {
        let tracer = provider.tracer("seder");
        tracing_opentelemetry::layer().with_tracer(tracer)
    });

    let base = Registry::default().with(env_filter).with(otel_layer);
    match config.log_format {
        LogFormat::Text => {
            let _ = base
                .with(fmt::layer().with_writer(std::io::stderr).with_target(true))
                .try_init();
        }
        LogFormat::Json => {
            let _ = base
                .with(
                    fmt::layer()
                        .json()
                        .with_writer(std::io::stderr)
                        .with_current_span(true)
                        .with_span_list(false)
                        .with_target(true),
                )
                .try_init();
        }
    }

    Ok(TelemetryGuard {
        tracer_provider,
        meter_provider,
    })
}

#[expect(
    deprecated,
    reason = "ring avoids aws-lc-sys C/CMake builds in single-binary and Docker images (ADR 0096)"
)]
fn install_ring_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Axum middleware that propagates W3C `traceparent`, assigns/validates
/// `X-Request-Id`, opens a structured `http.request` span, and updates
/// Prometheus/OTel HTTP metrics.
pub async fn http_observability_layer(
    State(metrics): State<Arc<MetricsRegistry>>,
    request: Request,
    next: Next,
) -> Response {
    let started = Instant::now();
    let _in_flight = metrics.enter_http_request();

    let method = method_label(request.method());
    let route = normalize_route(request.uri().path());
    let request_id = extract_or_generate_request_id(request.headers());

    let parent_cx = global::get_text_map_propagator(|propagator| {
        propagator.extract(&HeaderExtractor(request.headers()))
    });

    let span = tracing::info_span!(
        "http.request",
        "otel.name" = %format!("{method} {route}"),
        "otel.kind" = "server",
        "http.request.method" = method,
        "http.route" = route,
        "http.response.status_code" = tracing::field::Empty,
        "otel.status_code" = tracing::field::Empty,
        request_id = %request_id,
        trace_id = tracing::field::Empty,
        latency_ms = tracing::field::Empty,
    );
    let _ = span.set_parent(parent_cx);

    let span_cx = span.context();
    let trace_id = span_cx.span().span_context().trace_id().to_string();
    if span_cx.span().span_context().is_valid() {
        span.record("trace_id", tracing::field::display(&trace_id));
    }

    let mut response = next.run(request).instrument(span.clone()).await;

    let status = response.status();
    let elapsed = started.elapsed();
    let latency_ms = elapsed.as_millis();
    span.record("http.response.status_code", i64::from(status.as_u16()));
    span.record("latency_ms", latency_ms);
    if status.is_server_error() {
        span.record("otel.status_code", "ERROR");
    }

    metrics.record_http_request(method, route, status, elapsed);

    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }
    if span_cx.span().span_context().is_valid() {
        global::get_text_map_propagator(|propagator| {
            propagator.inject_context(&span_cx, &mut HeaderInjector(response.headers_mut()));
        });
    }

    if status.is_server_error() {
        tracing::error!(
            parent: &span,
            method = method,
            route = route,
            status = status.as_u16(),
            latency_ms = latency_ms,
            request_id = %request_id,
            "HTTP request completed with server error"
        );
    } else if route != "/health" && route != "/ready" && route != "/metrics" {
        tracing::info!(
            parent: &span,
            method = method,
            route = route,
            status = status.as_u16(),
            latency_ms = latency_ms,
            request_id = %request_id,
            "HTTP request completed"
        );
    }

    response
}

/// Maps arbitrary request paths onto a fixed, bounded set of route labels so
/// Prometheus and OTLP metric cardinality never grows with record IDs or slugs.
pub fn normalize_route(path: &str) -> &'static str {
    match path {
        "/" => "/",
        "/health" => "/health",
        "/ready" => "/ready",
        "/metrics" => "/metrics",
        "/favicon.ico" => "/favicon.ico",
        "/graphql" => "/graphql",
        "/mcp" => "/mcp",
        "/llms.txt" => "/llms.txt",
        "/llms-full.txt" => "/llms-full.txt",
        "/design-system" => "/design-system",
        "/api/v1/openapi.json" => "/api/v1/openapi.json",
        "/api/v1/schema.json" => "/api/v1/schema.json",
        "/api/v1/manifest" => "/api/v1/manifest",
        "/api/v1/search" => "/api/v1/search",
        "/api/v1/search/suggest" => "/api/v1/search/suggest",
        _ if path.starts_with("/api/v1/content/") => {
            let rest = &path["/api/v1/content/".len()..];
            if rest.contains('/') {
                "/api/v1/content/:type/:id"
            } else {
                "/api/v1/content/:type"
            }
        }
        _ if path.starts_with("/api/v1/forms/") => "/api/v1/forms/:key",
        _ if path.starts_with("/api/v1/preview/") => "/api/v1/preview/:token",
        _ if path.starts_with("/api/v1/") => "/api/v1/:other",
        _ if path.starts_with("/media/") => "/media/:id/:file",
        "/admin" | "/admin/" => "/admin",
        "/admin/login" => "/admin/login",
        "/admin/logout" => "/admin/logout",
        "/admin/dashboard" => "/admin/dashboard",
        _ if path.starts_with("/admin/assets/") => "/admin/assets/:file",
        _ if path.starts_with("/admin/records/") => "/admin/records/:id",
        _ if path.starts_with("/admin/media") => "/admin/media",
        _ if path.starts_with("/admin/settings") => "/admin/settings",
        _ if path.starts_with("/admin/account") => "/admin/account",
        _ if path.starts_with("/admin/forms") => "/admin/forms",
        _ if path.starts_with("/admin/") => "/admin/:other",
        _ => "/public/:route",
    }
}

fn method_label(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::HEAD => "HEAD",
        Method::OPTIONS => "OPTIONS",
        _ => "OTHER",
    }
}

fn extract_or_generate_request_id(headers: &axum::http::HeaderMap) -> String {
    if let Some(valid) = headers
        .get(&REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| is_safe_request_id(value))
    {
        return valid.to_owned();
    }
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return "00000000000000000000000000000000".to_string();
    }
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn is_safe_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn env_non_empty(name: &str) -> bool {
    env::var(name)
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request, routing::get, Router};
    use tower::ServiceExt;

    #[test]
    fn route_normalisation_keeps_cardinality_bounded() {
        assert_eq!(
            normalize_route("/api/v1/content/articles"),
            "/api/v1/content/:type"
        );
        assert_eq!(
            normalize_route("/api/v1/content/articles/9f8e7d6c/publish"),
            "/api/v1/content/:type/:id"
        );
        assert_eq!(
            normalize_route("/media/abc123/original.png"),
            "/media/:id/:file"
        );
        assert_eq!(
            normalize_route("/admin/records/deadbeef/edit"),
            "/admin/records/:id"
        );
        assert_eq!(normalize_route("/api/v1/manifest"), "/api/v1/manifest");
        assert_eq!(normalize_route("/graphql"), "/graphql");
        assert_eq!(normalize_route("/mcp"), "/mcp");
        assert_eq!(normalize_route("/articles/hello-world"), "/public/:route");
    }

    #[test]
    fn request_id_accepts_safe_tokens_and_rejects_control_characters() {
        let mut ok_headers = axum::http::HeaderMap::new();
        ok_headers.insert(REQUEST_ID_HEADER, HeaderValue::from_static("req-abc_123.9"));
        assert_eq!(extract_or_generate_request_id(&ok_headers), "req-abc_123.9");

        let mut bad_headers = axum::http::HeaderMap::new();
        bad_headers.insert(
            REQUEST_ID_HEADER,
            HeaderValue::from_static("bad id with spaces"),
        );
        let generated = extract_or_generate_request_id(&bad_headers);
        assert_eq!(generated.len(), 32);
        assert!(generated.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[tokio::test]
    async fn middleware_propagates_request_id_and_records_http_metrics() {
        let metrics = Arc::new(MetricsRegistry::new());
        let app = Router::new()
            .route("/api/v1/content/articles", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(
                Arc::clone(&metrics),
                http_observability_layer,
            ));

        let response = app
            .oneshot(
                Request::get("/api/v1/content/articles")
                    .header(REQUEST_ID_HEADER, "trace-test-42")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response.headers().get(&REQUEST_ID_HEADER).unwrap(),
            "trace-test-42"
        );
        let rendered = metrics.render_openmetrics();
        assert!(rendered.contains(
            "seder_http_requests_total{method=\"GET\",route=\"/api/v1/content/:type\",status_class=\"2xx\"} 1"
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn otlp_http_exporter_delivers_traces_with_parent_traceparent() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::net::TcpListener;

        install_ring_crypto_provider();
        global::set_text_map_propagator(TraceContextPropagator::new());

        let received_requests = Arc::new(AtomicUsize::new(0));
        let received_bytes = Arc::new(AtomicUsize::new(0));
        let req_counter = Arc::clone(&received_requests);
        let bytes_counter = Arc::clone(&received_bytes);

        let collector = Router::new().route(
            "/v1/traces",
            post(move |body: axum::body::Bytes| {
                let req_counter = Arc::clone(&req_counter);
                let bytes_counter = Arc::clone(&bytes_counter);
                async move {
                    req_counter.fetch_add(1, Ordering::SeqCst);
                    bytes_counter.fetch_add(body.len(), Ordering::SeqCst);
                    axum::http::StatusCode::OK
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, collector).await;
        });

        let endpoint = format!("http://{addr}/v1/traces");
        use opentelemetry_otlp::WithExportConfig as _;
        let exporter = SpanExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .with_endpoint(endpoint)
            .build()
            .unwrap();
        let provider = SdkTracerProvider::builder()
            .with_batch_exporter(exporter)
            .build();
        let tracer = provider.tracer("seder-test");
        let otel_layer = tracing_opentelemetry::layer().with_tracer(tracer);
        let subscriber = Registry::default().with(otel_layer);
        let _dispatch = tracing::subscriber::set_default(subscriber);

        let metrics = Arc::new(MetricsRegistry::new());
        let app = Router::new()
            .route("/api/v1/manifest", get(|| async { "manifest" }))
            .layer(axum::middleware::from_fn_with_state(
                metrics,
                http_observability_layer,
            ));

        let incoming_trace_id = "4bf92f3577b34da6a3ce929d0e0e4736";
        let traceparent = format!("00-{incoming_trace_id}-00f067aa0ba902b7-01");
        let response = app
            .oneshot(
                Request::get("/api/v1/manifest")
                    .header("traceparent", &traceparent)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let echoed = response
            .headers()
            .get("traceparent")
            .expect("response must echo W3C traceparent")
            .to_str()
            .unwrap();
        assert!(
            echoed.starts_with(&format!("00-{incoming_trace_id}-")),
            "response traceparent must preserve incoming trace ID, got {echoed}"
        );

        tokio::task::spawn_blocking(move || {
            provider.force_flush().unwrap();
            provider.shutdown().unwrap();
        })
        .await
        .unwrap();
        server_task.abort();

        assert!(
            received_requests.load(Ordering::SeqCst) >= 1,
            "mock OTLP collector must receive at least one /v1/traces POST"
        );
        assert!(
            received_bytes.load(Ordering::SeqCst) > 0,
            "mock OTLP collector must receive non-empty protobuf span payload"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn otlp_http_metric_exporter_and_dedicated_metrics_listener_work() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::net::TcpListener;

        install_ring_crypto_provider();

        // 1. Mock OTLP collector receiving `/v1/metrics`
        let metric_posts = Arc::new(AtomicUsize::new(0));
        let metric_bytes = Arc::new(AtomicUsize::new(0));
        let posts_clone = Arc::clone(&metric_posts);
        let bytes_clone = Arc::clone(&metric_bytes);

        let collector = Router::new().route(
            "/v1/metrics",
            post(move |body: axum::body::Bytes| {
                let posts_clone = Arc::clone(&posts_clone);
                let bytes_clone = Arc::clone(&bytes_clone);
                async move {
                    posts_clone.fetch_add(1, Ordering::SeqCst);
                    bytes_clone.fetch_add(body.len(), Ordering::SeqCst);
                    axum::http::StatusCode::OK
                }
            }),
        );
        let otlp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let otlp_addr = otlp_listener.local_addr().unwrap();
        let otlp_task = tokio::spawn(async move {
            let _ = axum::serve(otlp_listener, collector).await;
        });

        let exporter = MetricExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .with_endpoint(format!("http://{otlp_addr}/v1/metrics"))
            .build()
            .unwrap();
        let meter_provider = SdkMeterProvider::builder()
            .with_periodic_exporter(exporter)
            .build();
        let meter = opentelemetry::metrics::MeterProvider::meter(&meter_provider, "seder-test");
        let counter = meter.u64_counter("seder.test.requests").build();
        counter.add(1, &[KeyValue::new("route", "/health")]);

        tokio::task::spawn_blocking(move || {
            meter_provider.force_flush().unwrap();
            meter_provider.shutdown().unwrap();
        })
        .await
        .unwrap();
        otlp_task.abort();

        assert!(
            metric_posts.load(Ordering::SeqCst) >= 1,
            "mock OTLP collector must receive at least one /v1/metrics POST"
        );
        assert!(
            metric_bytes.load(Ordering::SeqCst) > 0,
            "mock OTLP collector must receive non-empty protobuf metrics payload"
        );

        // 2. Standalone dedicated METRICS_BIND listener serving OpenMetrics + /health
        let registry = Arc::new(MetricsRegistry::new());
        registry.record_http_request(
            "GET",
            "/api/v1/manifest",
            axum::http::StatusCode::OK,
            std::time::Duration::from_millis(8),
        );
        let metrics_router =
            crate::metrics::standalone_metrics_router(crate::metrics::MetricsEndpointState {
                registry,
                bearer_token: Some("internal-scrape-token".to_string()),
            });
        let metrics_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let metrics_addr = metrics_listener.local_addr().unwrap();
        let metrics_task = tokio::spawn(async move {
            let _ = axum::serve(metrics_listener, metrics_router).await;
        });

        let client = reqwest::Client::new();
        let health = client
            .get(format!("http://{metrics_addr}/health"))
            .send()
            .await
            .unwrap();
        assert_eq!(health.status(), reqwest::StatusCode::OK);

        let unauth = client
            .get(format!("http://{metrics_addr}/metrics"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        let scrape = client
            .get(format!("http://{metrics_addr}/metrics"))
            .header("authorization", "Bearer internal-scrape-token")
            .send()
            .await
            .unwrap();
        assert_eq!(scrape.status(), reqwest::StatusCode::OK);
        let body = scrape.text().await.unwrap();
        assert!(body.contains("seder_http_requests_total{method=\"GET\",route=\"/api/v1/manifest\",status_class=\"2xx\"} 1"));
        metrics_task.abort();
    }
}
