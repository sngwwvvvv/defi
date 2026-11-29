//! HTTP error type mapping domain errors to status codes.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::error::Error;

/// Wraps a domain error so handlers can return it directly.
pub struct ApiError(pub Error);

impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = status_for(&self.0);
        let body = Json(serde_json::json!({ "error": self.0.to_string() }));
        (status, body).into_response()
    }
}

fn status_for(error: &Error) -> StatusCode {
    match error {
        Error::NotFound { .. } => StatusCode::NOT_FOUND,
        Error::Conflict(_) => StatusCode::CONFLICT,
        Error::Config(_) | Error::Usage(_) | Error::InvalidAddress(_) => StatusCode::BAD_REQUEST,
        Error::AmbiguousSymbol { .. } => StatusCode::BAD_REQUEST,
        Error::UnsupportedPool { .. } | Error::UnsupportedCurrency { .. } => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        Error::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
        Error::MissingApiKey { .. } => StatusCode::SERVICE_UNAVAILABLE,
        Error::Database(_) | Error::Io(_) | Error::Decode { .. } => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
        Error::Api { .. }
        | Error::Http { .. }
        | Error::Network { .. }
        | Error::Data { .. }
        | Error::QuotaExceeded { .. } => StatusCode::BAD_GATEWAY,
    }
}
