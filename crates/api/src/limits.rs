//! Request time budget and concurrency limits for reads and writes (bead 6.4b, `seder-rmc.2`).
//!
//! `REQUEST_TIMEOUT_SECS` (default 30) bounds how long a handler may run; past it the
//! client gets `503`. `MAX_CONCURRENT_READS` (default 256) bounds in-flight `GET` and
//! `HEAD` requests, and `MAX_CONCURRENT_WRITES` (default 128) bounds in-flight `POST`
//! (including `/graphql` and `/mcp`), `PUT`, `PATCH`, and `DELETE` requests; past either
//! limit the client gets `429`. Both answers carry `Retry-After`.

use std::{env, sync::Arc, time::Duration};

use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct Limits {
    timeout: Duration,
    reads: Arc<Semaphore>,
    writes: Arc<Semaphore>,
}

impl Limits {
    pub fn from_env() -> Self {
        Self::with_writes(
            Duration::from_secs(env_number("REQUEST_TIMEOUT_SECS", 30) as u64),
            env_number("MAX_CONCURRENT_READS", 256),
            env_number("MAX_CONCURRENT_WRITES", 128),
        )
    }

    #[cfg(test)]
    pub fn new(timeout: Duration, max_reads: usize) -> Self {
        Self::with_writes(timeout, max_reads, 128)
    }

    pub fn with_writes(timeout: Duration, max_reads: usize, max_writes: usize) -> Self {
        Self {
            timeout,
            reads: Arc::new(Semaphore::new(max_reads.max(1))),
            writes: Arc::new(Semaphore::new(max_writes.max(1))),
        }
    }
}

fn env_number(name: &str, default: usize) -> usize {
    env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

pub async fn enforce(State(limits): State<Limits>, request: Request, next: Next) -> Response {
    let is_read = matches!(*request.method(), Method::GET | Method::HEAD);
    let _permit = if is_read {
        match Arc::clone(&limits.reads).try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                return refused(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many concurrent reads",
                    "The server is busy with other reads. Retry shortly.",
                )
            }
        }
    } else {
        match Arc::clone(&limits.writes).try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                return refused(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many concurrent requests",
                    "The server is busy with other requests. Retry shortly.",
                )
            }
        }
    };
    match tokio::time::timeout(limits.timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_) => refused(
            StatusCode::SERVICE_UNAVAILABLE,
            "Request timed out",
            "The request took longer than the server's time budget. Retry shortly.",
        ),
    }
}

fn refused(status: StatusCode, title: &str, detail: &str) -> Response {
    let body = json!({
        "type": "about:blank",
        "title": title,
        "status": status.as_u16(),
        "code": crate::rest::problem_code(title),
        "detail": detail,
    });
    let mut response = (status, body.to_string()).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    headers.insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, routing::get, Router};
    use tower::ServiceExt;

    async fn slow() -> &'static str {
        tokio::time::sleep(Duration::from_millis(200)).await;
        "late"
    }

    #[tokio::test]
    async fn slow_requests_end_with_503_and_retry_after() {
        let app =
            Router::new()
                .route("/slow", get(slow))
                .layer(axum::middleware::from_fn_with_state(
                    Limits::new(Duration::from_millis(20), 8),
                    enforce,
                ));
        let response = app
            .oneshot(Request::builder().uri("/slow").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    }

    #[tokio::test]
    async fn reads_beyond_the_limit_get_429_and_writes_are_not_counted() {
        let limits = Limits::new(Duration::from_secs(5), 1);
        let held = Arc::clone(&limits.reads).try_acquire_owned().unwrap();
        let app = Router::new()
            .route("/r", get(|| async { "ok" }).post(|| async { "written" }))
            .layer(axum::middleware::from_fn_with_state(limits, enforce));

        let read = app
            .clone()
            .oneshot(Request::builder().uri("/r").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(read.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(read.headers()[header::RETRY_AFTER], "1");

        let write = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/r")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(write.status(), StatusCode::OK);

        drop(held);
        let again = app
            .oneshot(Request::builder().uri("/r").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(again.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn post_requests_beyond_write_limit_get_429_without_blocking_reads() {
        let limits = Limits::with_writes(Duration::from_secs(5), 2, 1);
        let held = Arc::clone(&limits.writes).try_acquire_owned().unwrap();
        let app = Router::new()
            .route(
                "/graphql",
                get(|| async { "ok" }).post(|| async { "queried" }),
            )
            .layer(axum::middleware::from_fn_with_state(limits, enforce));

        let blocked_post = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(blocked_post.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(blocked_post.headers()[header::RETRY_AFTER], "1");

        let allowed_read = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/graphql")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(allowed_read.status(), StatusCode::OK);

        drop(held);
        let allowed_post = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(allowed_post.status(), StatusCode::OK);
    }
}
