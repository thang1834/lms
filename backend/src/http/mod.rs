//! Shared HTTP envelope and API error type (API specification, section 1.2).
//!
//! Every JSON response uses `{ "data": ..., "error": null }` on success and
//! `{ "data": null, "error": { code, message, requestId } }` on failure.
//! Error codes are stable English `SCREAMING_SNAKE_CASE` identifiers from
//! `docs/03-backend-data/api-error-codes.md`; clients map them to localized
//! user-facing text, so `message` stays a short technical description and
//! never carries SQL, secrets or another user's data.

use axum::http::StatusCode;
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
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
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
            },
        };
        (self.status, Json(body)).into_response()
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
            },
        })
        .unwrap();
        assert!(json["data"].is_null());
        assert_eq!(json["error"]["code"], "INVALID_CREDENTIALS");
        assert_eq!(json["error"]["requestId"], "req_test");
    }
}
