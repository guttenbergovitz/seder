//! Lightweight, exporter-free atomic counters for domain operations (ADR 0096).
//!
//! `crates/application` intentionally avoids depending on OpenTelemetry SDK or
//! Prometheus crates. Background workers and services increment these atomic
//! counters directly, and `crates/api` exposes them through `/metrics` and OTLP.

use std::sync::atomic::{AtomicU64, Ordering};

/// Outcome of a single outbound webhook delivery attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookDeliveryOutcome {
    /// The receiver accepted the delivery.
    Delivered,
    /// The delivery failed and will be retried.
    Retrying,
    /// The delivery failed permanently.
    Failed,
}

/// Outcome of processing a due scheduled publication or expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduledPublicationOutcome {
    /// A scheduled publication was carried out.
    Published,
    /// A scheduled unpublication was carried out.
    Expired,
    /// The scheduled action was refused.
    Rejected,
    /// The scheduled action failed.
    Error,
}

/// Point-in-time snapshot of domain counters for metrics export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainMetricsSnapshot {
    /// Webhook deliveries accepted.
    pub webhook_delivered: u64,
    /// Webhook delivery attempts awaiting retry.
    pub webhook_retrying: u64,
    /// Webhook deliveries that failed permanently.
    pub webhook_failed: u64,
    /// Scheduled publications carried out.
    pub schedule_published: u64,
    /// Scheduled unpublications carried out.
    pub schedule_expired: u64,
    /// Scheduled actions refused.
    pub schedule_rejected: u64,
    /// Scheduled actions that failed.
    pub schedule_error: u64,
    /// Search queries served.
    pub search_queries: u64,
}

static WEBHOOK_DELIVERED: AtomicU64 = AtomicU64::new(0);
static WEBHOOK_RETRYING: AtomicU64 = AtomicU64::new(0);
static WEBHOOK_FAILED: AtomicU64 = AtomicU64::new(0);
static SCHEDULE_PUBLISHED: AtomicU64 = AtomicU64::new(0);
static SCHEDULE_EXPIRED: AtomicU64 = AtomicU64::new(0);
static SCHEDULE_REJECTED: AtomicU64 = AtomicU64::new(0);
static SCHEDULE_ERROR: AtomicU64 = AtomicU64::new(0);
static SEARCH_QUERIES: AtomicU64 = AtomicU64::new(0);

/// Records the outcome of a webhook delivery attempt.
pub fn record_webhook_delivery(outcome: WebhookDeliveryOutcome) {
    let counter = match outcome {
        WebhookDeliveryOutcome::Delivered => &WEBHOOK_DELIVERED,
        WebhookDeliveryOutcome::Retrying => &WEBHOOK_RETRYING,
        WebhookDeliveryOutcome::Failed => &WEBHOOK_FAILED,
    };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Records the outcome of a scheduled publication or expiry action.
pub fn record_scheduled_publication(outcome: ScheduledPublicationOutcome) {
    let counter = match outcome {
        ScheduledPublicationOutcome::Published => &SCHEDULE_PUBLISHED,
        ScheduledPublicationOutcome::Expired => &SCHEDULE_EXPIRED,
        ScheduledPublicationOutcome::Rejected => &SCHEDULE_REJECTED,
        ScheduledPublicationOutcome::Error => &SCHEDULE_ERROR,
    };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Records a full-text search query execution.
pub fn record_search_query() {
    SEARCH_QUERIES.fetch_add(1, Ordering::Relaxed);
}

/// Returns a consistent-enough relaxed snapshot of all domain counters.
pub fn snapshot() -> DomainMetricsSnapshot {
    DomainMetricsSnapshot {
        webhook_delivered: WEBHOOK_DELIVERED.load(Ordering::Relaxed),
        webhook_retrying: WEBHOOK_RETRYING.load(Ordering::Relaxed),
        webhook_failed: WEBHOOK_FAILED.load(Ordering::Relaxed),
        schedule_published: SCHEDULE_PUBLISHED.load(Ordering::Relaxed),
        schedule_expired: SCHEDULE_EXPIRED.load(Ordering::Relaxed),
        schedule_rejected: SCHEDULE_REJECTED.load(Ordering::Relaxed),
        schedule_error: SCHEDULE_ERROR.load(Ordering::Relaxed),
        search_queries: SEARCH_QUERIES.load(Ordering::Relaxed),
    }
}
