//! Shared HTTP envelope and API error type (API specification, section 1.2).
//!
//! Every JSON response uses `{ "data": ..., "error": null }` on success and
//! `{ "data": null, "error": { code, message, requestId } }` on failure.
//! Error codes are stable English `SCREAMING_SNAKE_CASE` identifiers from
//! `docs/03-backend-data/api-error-codes.md`; clients map them to localized
//! user-facing text, so `message` stays a short technical description and
//! never carries SQL, secrets or another user's data.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use utoipa::ToSchema;

pub mod metrics;
pub mod rate_limit;

/// Header carrying the per-request trace id in both directions. A client
/// (web/desktop/mobile) may send its own id so a user report, the client
/// log and the server log all name the same request; the server echoes
/// the accepted id on every response, including errors.
pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

tokio::task_local! {
    /// Trace id of the request currently being handled on this task, set
    /// by [`request_context`] so error envelopes and logs agree with the
    /// response header without threading the id through every handler.
    static REQUEST_ID: String;
}

/// The current request's trace id, or a fresh one outside a request
/// (unit tests, background work) so an error envelope always carries one.
pub fn current_request_id() -> String {
    REQUEST_ID
        .try_with(std::clone::Clone::clone)
        .unwrap_or_else(|_| generate_request_id())
}

fn generate_request_id() -> String {
    format!("req_{}", uuid::Uuid::new_v4().simple())
}

/// A client-supplied id is accepted only in a tight shape (1–64 chars of
/// `[A-Za-z0-9_-]`): anything else is replaced, never echoed, so the
/// header cannot smuggle log forging or oversized values into logs.
fn is_valid_request_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Per-request context middleware (platform rules, observability):
/// resolves the trace id, makes it available to handlers/errors/logs,
/// stamps it plus the baseline security headers on every response, and
/// logs one structured line per request. Only the method and path are
/// logged — never the query string, headers or body, which can carry
/// tokens and personal data.
pub async fn request_context(
    State(hsts_max_age_seconds): State<u64>,
    request: Request,
    next: Next,
) -> Response {
    let request_id = request
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|value| is_valid_request_id(value))
        .map_or_else(generate_request_id, str::to_string);
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let started = Instant::now();

    let mut response = REQUEST_ID
        .scope(request_id.clone(), next.run(request))
        .await;

    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        headers.insert(REQUEST_ID_HEADER, value);
    }
    // Baseline hardening for a JSON API (phase 9, issue #13): no MIME
    // sniffing, no framing, no referrer leakage, and no caching —
    // responses carry tokens and personal data, so shared/browser
    // caches must not store them. The backend serves JSON/text only
    // (no HTML UI), so the CSP can deny every resource type outright;
    // Permissions-Policy denies device features an API document never
    // needs, and COOP/CORP keep cross-origin windows and no-cors
    // embeds from reaching API responses (CORS-mode fetches from the
    // allowlisted web origin are governed by the CORS layer).
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static(
            "accelerometer=(), camera=(), geolocation=(), gyroscope=(), \
             magnetometer=(), microphone=(), payment=(), usb=()",
        ),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-site"),
    );
    headers.insert(
        HeaderName::from_static("x-permitted-cross-domain-policies"),
        HeaderValue::from_static("none"),
    );
    // HSTS only when the operator opted in for a real HTTPS
    // environment (`HSTS_MAX_AGE_SECONDS` > 0); see AppConfig.
    if hsts_max_age_seconds > 0 {
        if let Ok(value) = HeaderValue::from_str(&format!("max-age={hsts_max_age_seconds}")) {
            headers.insert(header::STRICT_TRANSPORT_SECURITY, value);
        }
    }

    tracing::info!(
        request_id = %request_id,
        method = %method,
        path = %path,
        status = response.status().as_u16(),
        latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "request completed"
    );
    response
}

/// Hard per-request timeout middleware (backend rules, section 16:
/// timeouts are explicit, a hung handler must not hang the client or
/// stretch graceful shutdown without bound). The budget covers the
/// handler and everything inside it; layers outside (request context,
/// CORS, metrics) still stamp the `504` with the trace id, security
/// headers and a metrics sample. Cancelling drops the handler future:
/// an uncommitted database transaction rolls back, but a write that
/// already committed before the deadline stays committed — the client
/// must check state before retrying a write (error-code catalog,
/// `REQUEST_TIMEOUT`). Synchronous CPU work (for example Argon2) is
/// not preempted until the handler next awaits.
pub async fn request_timeout(
    State(timeout): State<Duration>,
    request: Request,
    next: Next,
) -> Response {
    match tokio::time::timeout(timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_elapsed) => {
            tracing::error!(
                timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                "request exceeded the hard timeout and was cancelled"
            );
            ApiError::request_timeout().into_response()
        }
    }
}

/// Methods a browser client may use cross-origin: exactly the verbs the
/// API serves (plus `OPTIONS` itself for the preflight).
const CORS_ALLOWED_METHODS: &str = "GET, POST, PUT, PATCH, DELETE, OPTIONS";
/// Request headers a browser client may send cross-origin: bearer auth,
/// JSON bodies, the trace id and idempotency keys. Anything else fails
/// the preflight instead of being reflected back.
const CORS_ALLOWED_HEADERS: &[&str] = &[
    "authorization",
    "content-type",
    "x-request-id",
    "idempotency-key",
];
/// Response headers browser JavaScript may read beyond the CORS-safelisted
/// set: the trace id for support reports and the 429 retry hint.
const CORS_EXPOSED_HEADERS: &str = "x-request-id, retry-after";
/// How long a browser may cache a successful preflight, in seconds.
const CORS_PREFLIGHT_MAX_AGE_SECONDS: &str = "600";

/// CORS middleware (security rules, section 5): only origins on the
/// configured allowlist (`CORS_ALLOWED_ORIGINS`) may read responses
/// cross-origin, echoed back exactly — never `*`, never an arbitrary
/// reflected origin, and never `Access-Control-Allow-Credentials` (the
/// API authenticates with bearer tokens, not cookies). A preflight from
/// an allowed origin asking for an allowed method/headers is answered
/// here with `204`; anything else falls through to the router without
/// CORS headers, so the browser blocks it. Requests without an `Origin`
/// header (same-origin, native apps, probes) pass through untouched.
pub async fn cors(
    State(allowed_origins): State<Arc<Vec<String>>>,
    request: Request,
    next: Next,
) -> Response {
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let Some(origin) = origin else {
        return next.run(request).await;
    };
    let origin_allowed = allowed_origins.iter().any(|allowed| allowed == &origin);

    let is_preflight = request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    // A preflight that is not fully allowed must not fall through to the
    // actual-request branch below and pick up an allow-origin header
    // there: it gets no CORS headers at all, so the browser blocks it.
    let mut preflight_rejected = false;
    if is_preflight {
        let requested_method = request
            .headers()
            .get(header::ACCESS_CONTROL_REQUEST_METHOD)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        let requested_headers = request
            .headers()
            .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        let method_allowed = CORS_ALLOWED_METHODS
            .split(", ")
            .any(|method| method == requested_method);
        let headers_allowed = requested_headers.split(',').all(|name| {
            let name = name.trim().to_ascii_lowercase();
            name.is_empty() || CORS_ALLOWED_HEADERS.contains(&name.as_str())
        });
        if origin_allowed && method_allowed && headers_allowed {
            let mut response = StatusCode::NO_CONTENT.into_response();
            let headers = response.headers_mut();
            if let Ok(value) = HeaderValue::from_str(&origin) {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
            }
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static(CORS_ALLOWED_METHODS),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(
                    "authorization, content-type, x-request-id, idempotency-key",
                ),
            );
            headers.insert(
                header::ACCESS_CONTROL_MAX_AGE,
                HeaderValue::from_static(CORS_PREFLIGHT_MAX_AGE_SECONDS),
            );
            headers.insert(
                header::VARY,
                HeaderValue::from_static(
                    "Origin, Access-Control-Request-Method, \
                     Access-Control-Request-Headers",
                ),
            );
            return response;
        }
        preflight_rejected = true;
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    // The response differs by origin, so caches must key on it even when
    // this particular origin is not allowed to read the body.
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    if origin_allowed && !preflight_rejected {
        if let Ok(value) = HeaderValue::from_str(&origin) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
        }
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static(CORS_EXPOSED_HEADERS),
        );
    }
    response
}

/// Pagination metadata for list responses (API specification, 1.2/1.3):
/// page from 1, perPage defaults to 20 and is capped at 100.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PageMeta {
    pub page: i64,
    pub per_page: i64,
    pub total: i64,
    pub total_pages: i64,
}

/// Normalizes pagination per the API conventions (section 1.3): page from
/// 1, perPage defaults to 20 and is capped at 100. Shared by every list
/// endpoint so admin tables and self-service lists page identically.
pub(crate) fn normalize_pagination(page: Option<i64>, per_page: Option<i64>) -> (i64, i64) {
    let page = page.unwrap_or(1).max(1);
    let per_page = per_page.unwrap_or(20).clamp(1, 100);
    (page, per_page)
}

/// Builds the `meta` block for one page of a list response.
pub(crate) fn page_meta(page: i64, per_page: i64, total: i64) -> PageMeta {
    PageMeta {
        page,
        per_page,
        total,
        total_pages: if total == 0 {
            0
        } else {
            (total + per_page - 1) / per_page
        },
    }
}

/// Success envelope wrapping a payload. `meta` appears only on paginated
/// list responses.
#[derive(Serialize, ToSchema)]
pub struct Envelope<T: Serialize> {
    pub data: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<PageMeta>,
    pub error: Option<()>,
}

impl<T: Serialize> Envelope<T> {
    pub fn ok(data: T) -> Json<Self> {
        Json(Self {
            data,
            meta: None,
            error: None,
        })
    }

    pub fn paged(data: T, meta: PageMeta) -> Json<Self> {
        Json(Self {
            data,
            meta: Some(meta),
            error: None,
        })
    }
}

#[derive(Serialize, ToSchema)]
pub struct ErrorBody {
    pub code: &'static str,
    pub message: &'static str,
    #[serde(rename = "requestId")]
    pub request_id: String,
    /// Optional machine-readable context (API specification, 1.2), for
    /// example `retryAfterSeconds` on a 429. Never carries secrets or
    /// another user's data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

#[derive(Serialize, ToSchema)]
pub struct ErrorEnvelope {
    pub data: Option<()>,
    pub error: ErrorBody,
}

/// An API error with a stable machine-readable code.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: &'static str,
    pub details: Option<serde_json::Value>,
    /// Seconds the client should wait before retrying; sent as the
    /// `Retry-After` header on 429 responses (platform rules, 6.1).
    pub retry_after_seconds: Option<u64>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
            details: None,
            retry_after_seconds: None,
        }
    }

    /// A 429 with the stable code, `details.retryAfterSeconds` for the
    /// client countdown and the matching `Retry-After` header.
    pub fn too_many_requests(
        code: &'static str,
        message: &'static str,
        retry_after_seconds: u64,
    ) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            code,
            message,
            details: Some(serde_json::json!({
                "retryAfterSeconds": retry_after_seconds,
            })),
            retry_after_seconds: Some(retry_after_seconds),
        }
    }

    pub fn validation(message: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "VALIDATION_FAILED", message)
    }

    /// Unknown route. Deliberately the generic `RESOURCE_NOT_FOUND`, the
    /// same code a record outside the caller's scope returns, so probing
    /// paths reveals nothing about what exists.
    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "RESOURCE_NOT_FOUND",
            "The requested resource was not found.",
        )
    }

    /// Known path with an unsupported method.
    pub fn method_not_allowed() -> Self {
        Self::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "METHOD_NOT_ALLOWED",
            "The method is not allowed for this resource.",
        )
    }

    /// The handler did not answer within the configured budget
    /// (`REQUEST_TIMEOUT_SECONDS`); see [`request_timeout`].
    pub fn request_timeout() -> Self {
        Self::new(
            StatusCode::GATEWAY_TIMEOUT,
            "REQUEST_TIMEOUT",
            "The request took too long. Check the current state before retrying.",
        )
    }

    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "Internal server error.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorEnvelope {
            data: None,
            error: ErrorBody {
                code: self.code,
                message: self.message,
                request_id: current_request_id(),
                details: self.details,
            },
        };
        let mut response = (self.status, Json(body)).into_response();
        if let Some(seconds) = self.retry_after_seconds {
            if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
        response
    }
}

/// Maps a database failure to a generic 500 after logging the detail
/// server-side, so internal details never reach the client.
impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        tracing::error!(%error, "database error");
        Self::internal()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_envelope_has_null_error() {
        let json = serde_json::to_value(Envelope {
            data: serde_json::json!({"id": 1}),
            meta: None,
            error: None,
        })
        .unwrap();
        assert_eq!(json["data"]["id"], 1);
        assert!(json["error"].is_null());
    }

    #[test]
    fn error_envelope_has_null_data_and_request_id() {
        let json = serde_json::to_value(ErrorEnvelope {
            data: None,
            error: ErrorBody {
                code: "INVALID_CREDENTIALS",
                message: "Invalid credentials.",
                request_id: "req_test".to_string(),
                details: None,
            },
        })
        .unwrap();
        assert!(json["data"].is_null());
        assert_eq!(json["error"]["code"], "INVALID_CREDENTIALS");
        assert_eq!(json["error"]["requestId"], "req_test");
        assert!(json["error"].get("details").is_none());
    }

    #[test]
    fn request_id_shape_is_tight() {
        assert!(is_valid_request_id("req_abc-123_XYZ"));
        assert!(is_valid_request_id("a"));
        assert!(!is_valid_request_id(""));
        assert!(!is_valid_request_id(&"a".repeat(65)));
        assert!(!is_valid_request_id("has space"));
        assert!(!is_valid_request_id("line\nbreak"));
        assert!(!is_valid_request_id("semi;colon"));
    }

    #[tokio::test]
    async fn error_envelope_uses_the_scoped_request_id() {
        let response = REQUEST_ID
            .scope("req_scoped-1".to_string(), async {
                ApiError::not_found().into_response()
            })
            .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "RESOURCE_NOT_FOUND");
        assert_eq!(json["error"]["requestId"], "req_scoped-1");
    }

    #[tokio::test]
    async fn request_timeout_cancels_a_slow_handler_with_504_envelope() {
        use axum::body::Body;
        use axum::http::Request;
        use axum::routing::get;
        use axum::Router;
        use tower::ServiceExt;

        let app = Router::new()
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    "too late"
                }),
            )
            .route("/fast", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(
                Duration::from_millis(10),
                request_timeout,
            ));

        let response = app
            .clone()
            .oneshot(Request::builder().uri("/slow").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "REQUEST_TIMEOUT");
        assert!(json["data"].is_null());

        let response = app
            .oneshot(Request::builder().uri("/fast").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[test]
    fn too_many_requests_carries_retry_after() {
        let error = ApiError::too_many_requests("ACCOUNT_LOCKED", "Locked.", 900);
        assert_eq!(error.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error.retry_after_seconds, Some(900));
        assert_eq!(
            error.details.as_ref().unwrap()["retryAfterSeconds"],
            serde_json::json!(900)
        );
        let response = error.into_response();
        assert_eq!(response.headers()[header::RETRY_AFTER], "900");
    }
}
