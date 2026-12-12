use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use laetibeat_domain::{ErrorCode, SourceError};
use serde_json::json;

/// HTTP 层统一错误。
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    pub source: Option<String>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retryable: code.default_retryable(),
            source: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, ErrorCode::Unauthorized, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, message)
    }

    #[allow(dead_code)]
    pub fn not_implemented(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::NOT_IMPLEMENTED,
            ErrorCode::NotImplemented,
            message,
        )
    }

    pub fn upstream(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, ErrorCode::UpstreamError, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            message,
        )
    }

    pub fn from_source(error: SourceError) -> Self {
        let SourceError {
            code,
            message,
            retryable,
            source,
        } = error;
        let status = match code {
            ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
            ErrorCode::Unauthorized | ErrorCode::SourceAuthRequired => StatusCode::UNAUTHORIZED,
            ErrorCode::SourceNotConfigured | ErrorCode::SourceUnavailable => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            ErrorCode::SourceRateLimited => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::UnsupportedCapability => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::UpstreamError
            | ErrorCode::PlaybackUnavailable
            | ErrorCode::FallbackExhausted => StatusCode::BAD_GATEWAY,
            ErrorCode::PreviewOnly => StatusCode::CONFLICT,
            ErrorCode::NotImplemented => StatusCode::NOT_IMPLEMENTED,
            ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };

        Self {
            status,
            code,
            message,
            retryable,
            source,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(json!({
            "error": {
                "code": self.code,
                "message": self.message,
                "retryable": self.retryable,
                "source": self.source,
            }
        }));
        (self.status, body).into_response()
    }
}
