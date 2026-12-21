//! Basic per-IP rate limiting for the sensitive auth endpoints
//! (platform rules, section 6: login, forgot password, OTP and account
//! activation get the strictest limits).
//!
//! One shared middleware counts requests per peer IP and endpoint in a
//! fixed in-memory window. This is a first defensive layer only: the
//! per-identity login lockout (email + center slug) stays in place, and
//! rate limiting never replaces authentication or authorization.
//!
//! Deliberate limits of this slice, recorded here so they are not
//! mistaken for guarantees:
//!
//! - Counters live in process memory, which is only correct while the
//!   backend runs as a single replica. Running several replicas needs a
//!   shared counter store (PostgreSQL or Redis) so the limit is the
//!   configured value, not that value times the replica count, and so
//!   counters survive restarts.
//! - The bucket key is the real TCP peer address from
//!   `ConnectInfo<SocketAddr>`. `X-Forwarded-For` and similar headers
//!   are never trusted: there is no trusted-proxy configuration yet, so
//!   a forged header must not be able to mint a fresh bucket. Behind a
//!   reverse proxy every client would share the proxy's bucket until a
//!   trusted-proxy setting is designed and added.
//! - Requests without connection info (unit tests, in-process calls)
//!   share one `unknown` bucket instead of bypassing the limit.
//!
//! For `forgot-password` the limit is keyed by IP and endpoint only,
//! never by the submitted email, so a `429` says the same thing for
//! every email from that IP and cannot reveal whether an account
//! exists; the handler's generic `204` behaviour is unchanged below the
//! threshold.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::ApiError;

/// Bucket name for the public landing-page form submission
/// (feature 70): the concrete path carries center and page slugs,
/// so every public submission shares one bucket per peer under
/// this fixed name instead of minting a bucket per slug.
const PUBLIC_FORM_SUBMISSION_BUCKET: &str = "/api/v1/public/landing-pages/submissions";

/// Sensitive auth endpoints covered by the shared limit (platform rules,
/// section 6.2). Authenticated endpoints such as
/// `logout`/`change-password` are not part of the unauthenticated
/// guessing surface.
const SENSITIVE_AUTH_PATHS: &[&str] = &[
    "/api/v1/auth/login",
    "/api/v1/auth/register",
    "/api/v1/auth/verify-otp",
    "/api/v1/auth/forgot-password",
    "/api/v1/auth/reset-password",
    "/api/v1/auth/activate",
    "/api/v1/auth/refresh",
    "/api/v1/auth/two-factor/verify",
    "/api/v1/auth/captcha/challenge",
];

/// Bucket peer used when the transport provides no peer address.
const UNKNOWN_PEER: &str = "unknown";

/// One fixed window for one (peer, endpoint) pair.
struct Window {
    started_at: Instant,
    count: u32,
}

#[derive(PartialEq, Eq, Hash)]
struct BucketKey {
    peer: String,
    path: &'static str,
}

struct Inner {
    buckets: HashMap<BucketKey, Window>,
    last_cleanup: Instant,
}

/// Fixed-window in-memory rate limiter for the sensitive auth group.
/// See the module documentation for the single-replica limitation.
pub struct AuthRateLimiter {
    max_requests: u32,
    window: Duration,
    inner: Mutex<Inner>,
}

impl AuthRateLimiter {
    pub fn new(max_requests: u32, window_seconds: u64) -> Self {
        Self {
            max_requests,
            window: Duration::from_secs(window_seconds),
            inner: Mutex::new(Inner {
                buckets: HashMap::new(),
                last_cleanup: Instant::now(),
            }),
        }
    }

    /// Records one request at `now`; `Err(retry_after_seconds)` when the
    /// window is already full. Expired buckets are swept at most once
    /// per window so the map cannot grow without bound under a spray of
    /// distinct peer addresses.
    fn check(&self, key: BucketKey, now: Instant) -> Result<(), u64> {
        // A poisoned lock only means another thread panicked while
        // counting; the counters are still usable, so recover instead
        // of failing every auth request from then on.
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if now.saturating_duration_since(inner.last_cleanup) >= self.window {
            let window = self.window;
            inner
                .buckets
                .retain(|_, bucket| now.saturating_duration_since(bucket.started_at) < window);
            inner.last_cleanup = now;
        }
        let bucket = inner.buckets.entry(key).or_insert(Window {
            started_at: now,
            count: 0,
        });
        if now.saturating_duration_since(bucket.started_at) >= self.window {
            bucket.started_at = now;
            bucket.count = 0;
        }
        if bucket.count >= self.max_requests {
            let remaining = (bucket.started_at + self.window).saturating_duration_since(now);
            // Round up so a client that waits exactly `Retry-After`
            // seconds lands in the next window, and never advise 0.
            let retry_after_seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
            return Err(retry_after_seconds.max(1));
        }
        bucket.count += 1;
        Ok(())
    }

    #[cfg(test)]
    fn bucket_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .buckets
            .len()
    }
}

/// Rate-limit middleware for the sensitive auth group. Only `POST` to a
/// listed path is counted, so CORS preflights (`OPTIONS`) and every
/// other endpoint pass through untouched. It sits inside the
/// request-context and CORS layers, so a `429` still carries the trace
/// id, the security headers and readable CORS headers.
pub async fn auth_rate_limit(
    State(limiter): State<Arc<AuthRateLimiter>>,
    request: Request,
    next: Next,
) -> Response {
    if request.method() != Method::POST {
        return next.run(request).await;
    }
    let request_path = request.uri().path();
    // The public landing-page submission (feature 70) is an
    // unauthenticated write, so it shares this limit under one
    // fixed bucket name; its slugs never mint fresh buckets.
    let public_submission = request_path.starts_with("/api/v1/public/landing-pages/")
        && request_path.ends_with("/submissions");
    let Some(path) = SENSITIVE_AUTH_PATHS
        .iter()
        .find(|path| **path == request_path)
        .copied()
        .or_else(|| public_submission.then_some(PUBLIC_FORM_SUBMISSION_BUCKET))
    else {
        return next.run(request).await;
    };
    // The real TCP peer only. Forwarding headers are client-controlled
    // until a trusted proxy is configured, so they are ignored here.
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or_else(
            || UNKNOWN_PEER.to_string(),
            |connect_info| connect_info.0.ip().to_string(),
        );
    let key = BucketKey { peer, path };
    match limiter.check(key, Instant::now()) {
        Ok(()) => next.run(request).await,
        Err(retry_after_seconds) => {
            // Path and wait time only: no peer address, email or body,
            // matching the request log's no-personal-data rule.
            tracing::warn!(
                path = %path,
                retry_after_seconds,
                "auth rate limit exceeded"
            );
            // The message deliberately does not state the configured
            // threshold, so probing cannot read the limit back.
            ApiError::too_many_requests(
                "RATE_LIMIT_EXCEEDED",
                "Too many requests. Please try again later.",
                retry_after_seconds,
            )
            .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(peer: &str, path: &'static str) -> BucketKey {
        BucketKey {
            peer: peer.to_string(),
            path,
        }
    }

    #[test]
    fn allows_up_to_the_limit_then_reports_retry_after() {
        let limiter = AuthRateLimiter::new(3, 60);
        let start = Instant::now();
        for _ in 0..3 {
            assert!(limiter
                .check(key("203.0.113.1", "/api/v1/auth/login"), start)
                .is_ok());
        }
        let retry_after = limiter
            .check(
                key("203.0.113.1", "/api/v1/auth/login"),
                start + Duration::from_secs(10),
            )
            .unwrap_err();
        assert_eq!(retry_after, 50);
    }

    #[test]
    fn other_peers_and_endpoints_have_their_own_buckets() {
        let limiter = AuthRateLimiter::new(1, 60);
        let start = Instant::now();
        assert!(limiter
            .check(key("203.0.113.1", "/api/v1/auth/login"), start)
            .is_ok());
        assert!(limiter
            .check(key("203.0.113.1", "/api/v1/auth/login"), start)
            .is_err());
        assert!(limiter
            .check(key("203.0.113.2", "/api/v1/auth/login"), start)
            .is_ok());
        assert!(limiter
            .check(key("203.0.113.1", "/api/v1/auth/refresh"), start)
            .is_ok());
    }

    #[test]
    fn a_new_window_resets_the_count() {
        let limiter = AuthRateLimiter::new(1, 60);
        let start = Instant::now();
        assert!(limiter
            .check(key("203.0.113.1", "/api/v1/auth/login"), start)
            .is_ok());
        assert!(limiter
            .check(
                key("203.0.113.1", "/api/v1/auth/login"),
                start + Duration::from_secs(59)
            )
            .is_err());
        assert!(limiter
            .check(
                key("203.0.113.1", "/api/v1/auth/login"),
                start + Duration::from_secs(60)
            )
            .is_ok());
    }

    #[test]
    fn expired_buckets_are_swept() {
        let limiter = AuthRateLimiter::new(10, 60);
        let start = Instant::now();
        for peer in ["203.0.113.1", "203.0.113.2", "203.0.113.3"] {
            assert!(limiter
                .check(key(peer, "/api/v1/auth/login"), start)
                .is_ok());
        }
        assert_eq!(limiter.bucket_count(), 3);
        // One window later the next request sweeps the expired buckets
        // instead of letting the map grow with every peer ever seen.
        assert!(limiter
            .check(
                key("203.0.113.4", "/api/v1/auth/login"),
                start + Duration::from_secs(61)
            )
            .is_ok());
        assert_eq!(limiter.bucket_count(), 1);
    }
}
