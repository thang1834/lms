//! Shared HTTP envelope and API error type (API specification, section 1.2).
//!
//! Every JSON response uses `{ "data": ..., "error": null }` on success and
//! `{ "data": null, "error": { code, message, requestId } }` on failure.
//! Error codes are stable English `SCREAMING_SNAKE_CASE` identifiers from
//! `docs/03-backend-data/api-error-codes.md`; clients map them to localized
//! user-facing text, so `message` stays a short technical description and
//! never carries SQL, secrets or another user's data.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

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
                request_id: format!("req_{}", uuid::Uuid::new_v4().simple()),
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
