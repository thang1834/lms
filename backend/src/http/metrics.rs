//! Basic RED metrics for the HTTP API, rendered in Prometheus text format
//! (observability rules, section 3; ADR-0004).
//!
//! The registry is deliberately small and dependency-free for GĐ1: request
//! counts and a duration histogram keyed by method, matched route template
//! and status code, plus an in-flight gauge. Route labels always use the
//! router's path template (`/api/v1/auth/sessions/{id}`), never the concrete
//! path, so label cardinality stays bounded and no record id, email or other
//! personal data can leak into a metric label. Requests that match no route
//! share the single `unmatched` label. Scrapes of `/metrics` itself are not
//! counted, so the act of measuring never inflates the numbers.
//!
//! Counters live in process memory: correct for one backend replica, and
//! they reset on restart like any Prometheus counter (the scraper handles
//! resets). A shared/multi-replica metrics pipeline (OpenTelemetry
//! Collector) is the GĐ9 observability stack, not this slice.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;

/// Duration histogram buckets in seconds, tuned to the API latency targets
/// (read p95 < 300 ms, write p95 < 800 ms in the nonfunctional requirements)
/// with headroom for slow outliers. The `+Inf` bucket is rendered from the
/// total count, as Prometheus expects cumulative buckets.
const DURATION_BUCKETS_SECONDS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// One (method, route, status) series: total requests and the duration
/// histogram over the same requests.
#[derive(Default)]
struct Series {
    count: u64,
    /// Non-cumulative observations per bucket; rendering accumulates them.
    buckets: [u64; DURATION_BUCKETS_SECONDS.len()],
    sum_seconds: f64,
}

/// In-process HTTP metrics registry shared by the recording middleware and
/// the `/metrics` handler.
#[derive(Default)]
pub struct HttpMetrics {
    series: Mutex<BTreeMap<(String, String, u16), Series>>,
    in_flight: AtomicI64,
}

impl HttpMetrics {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one finished request. `route` must be a path template or
    /// `unmatched`, never a concrete path with ids in it.
    fn record(&self, method: &str, route: &str, status: u16, duration_seconds: f64) {
        // A poisoned lock only means another thread panicked while holding
        // it; the map itself is still usable, and metrics must never take
        // request handling down with them.
        let mut series = self
            .series
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = series
            .entry((method.to_string(), route.to_string(), status))
            .or_default();
        entry.count += 1;
        entry.sum_seconds += duration_seconds;
        for (index, bound) in DURATION_BUCKETS_SECONDS.iter().enumerate() {
            if duration_seconds <= *bound {
                entry.buckets[index] += 1;
                break;
            }
        }
    }

    /// Renders the registry plus database-pool gauges in Prometheus text
    /// exposition format. Pool sizes are passed in so this module stays
    /// free of database types.
    pub fn render(&self, db_pool_total: u32, db_pool_idle: usize) -> String {
        let series = self
            .series
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = String::new();

        let _ = writeln!(
            out,
            "# HELP http_server_requests_total Total HTTP requests by method, route template and status."
        );
        let _ = writeln!(out, "# TYPE http_server_requests_total counter");
        for ((method, route, status), entry) in series.iter() {
            let _ = writeln!(
                out,
                "http_server_requests_total{{method=\"{}\",route=\"{}\",status=\"{}\"}} {}",
                escape_label(method),
                escape_label(route),
                status,
                entry.count
            );
        }

        let _ = writeln!(
            out,
            "# HELP http_server_request_duration_seconds HTTP request duration in seconds."
        );
        let _ = writeln!(out, "# TYPE http_server_request_duration_seconds histogram");
        for ((method, route, status), entry) in series.iter() {
            let labels = format!(
                "method=\"{}\",route=\"{}\",status=\"{}\"",
                escape_label(method),
                escape_label(route),
                status
            );
            let mut cumulative: u64 = 0;
            for (index, bound) in DURATION_BUCKETS_SECONDS.iter().enumerate() {
                cumulative += entry.buckets[index];
                let _ = writeln!(
                    out,
                    "http_server_request_duration_seconds_bucket{{{labels},le=\"{bound}\"}} {cumulative}"
                );
            }
            let _ = writeln!(
                out,
                "http_server_request_duration_seconds_bucket{{{labels},le=\"+Inf\"}} {}",
                entry.count
            );
            let _ = writeln!(
                out,
                "http_server_request_duration_seconds_sum{{{labels}}} {}",
                entry.sum_seconds
            );
            let _ = writeln!(
                out,
                "http_server_request_duration_seconds_count{{{labels}}} {}",
                entry.count
            );
        }

        let _ = writeln!(
            out,
            "# HELP http_server_requests_in_flight HTTP requests currently being handled."
        );
        let _ = writeln!(out, "# TYPE http_server_requests_in_flight gauge");
        let _ = writeln!(
            out,
            "http_server_requests_in_flight {}",
            self.in_flight.load(Ordering::Relaxed)
        );

        let _ = writeln!(
            out,
            "# HELP lms_db_pool_connections PostgreSQL connection pool size by state."
        );
        let _ = writeln!(out, "# TYPE lms_db_pool_connections gauge");
        let _ = writeln!(
            out,
            "lms_db_pool_connections{{state=\"total\"}} {db_pool_total}"
        );
        let _ = writeln!(
            out,
            "lms_db_pool_connections{{state=\"idle\"}} {db_pool_idle}"
        );

        let _ = writeln!(
            out,
            "# HELP lms_build_info Build information for the running backend."
        );
        let _ = writeln!(out, "# TYPE lms_build_info gauge");
        let _ = writeln!(
            out,
            "lms_build_info{{service=\"lms-backend\",version=\"{}\"}} 1",
            env!("CARGO_PKG_VERSION")
        );
        out
    }
}

/// Escapes a label value per the Prometheus exposition format. Method and
/// route template values are server-controlled, so this is defence in depth
/// against a future label source breaking the scrape format.
fn escape_label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Recording middleware: times every request and files it under its matched
/// route template. Sits outermost so the status and duration cover the
/// whole stack, including rate-limit and CORS rejections. `/metrics`
/// scrapes are passed through uncounted.
pub async fn record_metrics(
    State(metrics): State<Arc<HttpMetrics>>,
    request: Request,
    next: Next,
) -> Response {
    if request.uri().path() == "/metrics" {
        return next.run(request).await;
    }
    let method = request.method().as_str().to_string();
    let route = request.extensions().get::<MatchedPath>().map_or_else(
        || "unmatched".to_string(),
        |matched| matched.as_str().to_string(),
    );
    metrics.in_flight.fetch_add(1, Ordering::Relaxed);
    let started = Instant::now();
    let response = next.run(request).await;
    metrics.in_flight.fetch_sub(1, Ordering::Relaxed);
    metrics.record(
        &method,
        &route,
        response.status().as_u16(),
        started.elapsed().as_secs_f64(),
    );
    response
}

/// Constant-time equality for the metrics scrape token, so response timing
/// does not reveal how many leading characters were correct. Length itself
/// is not secret, but the loop still runs over the longer input.
pub fn token_matches(provided: &str, expected: &str) -> bool {
    let provided = provided.as_bytes();
    let expected = expected.as_bytes();
    let mut difference = u8::try_from(provided.len() ^ expected.len()).unwrap_or(u8::MAX);
    for index in 0..provided.len().max(expected.len()) {
        let left = provided.get(index).copied().unwrap_or(0);
        let right = expected.get(index).copied().unwrap_or(0);
        difference |= left ^ right;
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_counter_histogram_and_gauges() {
        let metrics = HttpMetrics::new();
        metrics.record("GET", "/health", 200, 0.003);
        metrics.record("GET", "/health", 200, 0.2);
        metrics.record("POST", "/api/v1/auth/login", 429, 0.001);
        let rendered = metrics.render(10, 7);
        assert!(rendered.contains(
            "http_server_requests_total{method=\"GET\",route=\"/health\",status=\"200\"} 2"
        ));
        assert!(rendered.contains(
            "http_server_requests_total{method=\"POST\",route=\"/api/v1/auth/login\",status=\"429\"} 1"
        ));
        // Buckets are cumulative: both /health requests are <= 0.25 s, only
        // the fast one is <= 0.005 s, and +Inf equals the total count.
        assert!(rendered.contains(
            "http_server_request_duration_seconds_bucket{method=\"GET\",route=\"/health\",status=\"200\",le=\"0.005\"} 1"
        ));
        assert!(rendered.contains(
            "http_server_request_duration_seconds_bucket{method=\"GET\",route=\"/health\",status=\"200\",le=\"0.25\"} 2"
        ));
        assert!(rendered.contains(
            "http_server_request_duration_seconds_bucket{method=\"GET\",route=\"/health\",status=\"200\",le=\"+Inf\"} 2"
        ));
        assert!(rendered.contains(
            "http_server_request_duration_seconds_count{method=\"GET\",route=\"/health\",status=\"200\"} 2"
        ));
        assert!(rendered.contains("http_server_requests_in_flight 0"));
        assert!(rendered.contains("lms_db_pool_connections{state=\"total\"} 10"));
        assert!(rendered.contains("lms_db_pool_connections{state=\"idle\"} 7"));
        assert!(rendered.contains("lms_build_info{service=\"lms-backend\""));
    }

    #[test]
    fn slow_request_lands_only_in_inf_bucket() {
        let metrics = HttpMetrics::new();
        metrics.record("GET", "/slow", 200, 60.0);
        let rendered = metrics.render(1, 1);
        assert!(rendered.contains("le=\"10\"} 0"));
        assert!(rendered.contains("le=\"+Inf\"} 1"));
    }

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(escape_label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }

    #[test]
    fn token_comparison_requires_exact_match() {
        assert!(token_matches(
            "scrape-token-0123456789",
            "scrape-token-0123456789"
        ));
        assert!(!token_matches(
            "scrape-token-012345678X",
            "scrape-token-0123456789"
        ));
        assert!(!token_matches("scrape-token", "scrape-token-0123456789"));
        assert!(!token_matches(
            "scrape-token-0123456789-extra",
            "scrape-token-0123456789"
        ));
        assert!(!token_matches("", "scrape-token-0123456789"));
    }
}
