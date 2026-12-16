//! Shared HTTP envelope and API error type (API specification, section 1.2).
//!
//! Every JSON response uses `{ "data": ..., "error": null }` on success and
//! `{ "data": null, "error": { code, message, requestId } }` on failure.
//! Error codes are stable English `SCREAMING_SNAKE_CASE` identifiers from
//! `docs/03-backend-data/api-error-codes.md`; clients map them to localized
//! user-facing text, so `message` stays a short technical description and
//! never carries SQL, secrets or another user's data.

use std::time::Instant;

use axum::extract::Request;
use axum::http::{header, HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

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
        .try_with(|request_id| request_id.clone())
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
pub async fn request_context(request: Request, next: Next) -> Response {
    let request_id = request
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|value| is_valid_request_id(value))
        .map(str::to_string)
        .unwrap_or_else(generate_request_id);
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let started = Instant::now();

    let mut response = REQUEST_ID
        .scope(request_id.clone(), next.run(request))
        .await;

    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        headers.insert(REQUEST_ID_HEADER.clone(), value);
    }
    // Baseline hardening for a JSON API: no MIME sniffing, no framing,
    // no referrer leakage, and no caching — responses carry tokens and
    // personal data, so shared/browser caches must not store them.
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
        HeaderValue::from_static("frame-ancestors 'none'"),
    );

    tracing::info!(
        request_id = %request_id,
        method = %method,
        path = %path,
        status = response.status().as_u16(),
        latency_ms = started.elapsed().as_millis() as u64,
        "request completed"
    );
    response
}

/// Pagination metadata for list responses (API specification, 1.2/1.3):
/// page from 1, perPage defaults to 20 and is capped at 100.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageMeta {
    pub page: i64,
    pub per_page: i64,
    pub total: i64,
    pub total_pages: i64,
}

/// Success envelope wrapping a payload. `meta` appears only on paginated
/// list responses.
#[derive(Serialize)]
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

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: &'static str,
    #[serde(rename = "requestId")]
    request_id: String,
    /// Optional machine-readable context (API specification, 1.2), for
    /// example `retryAfterSeconds` on a 429. Never carries secrets or
    /// another user's data.
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct ErrorEnvelope {
    data: Option<()>,
    error: ErrorBody,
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
