use serde::{Deserialize, Serialize};

/// 跨音源统一的错误码。
///
/// 客户端应该根据 `code` 做本地化和交互，而不是解析 `message`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    Unauthorized,
    SourceNotConfigured,
    SourceAuthRequired,
    SourceRateLimited,
    SourceUnavailable,
    NotFound,
    UnsupportedCapability,
    UpstreamError,
    PlaybackUnavailable,
    PreviewOnly,
    FallbackExhausted,
    NotImplemented,
    Internal,
}

impl ErrorCode {
    pub fn default_retryable(self) -> bool {
        matches!(
            self,
            Self::SourceRateLimited
                | Self::SourceUnavailable
                | Self::UpstreamError
                | Self::PlaybackUnavailable
                | Self::Internal
        )
    }
}

/// 音源适配器返回的结构化错误。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SourceError {}

impl SourceError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: code.default_retryable(),
            source: None,
        }
    }

    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unauthorized, message)
    }

    pub fn auth_required(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::SourceAuthRequired, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::UnsupportedCapability, message)
    }

    pub fn upstream(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::UpstreamError, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::SourceUnavailable, message)
    }

    pub fn playback_unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::PlaybackUnavailable, message)
    }

    pub fn not_implemented(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotImplemented, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}

impl From<String> for SourceError {
    fn from(value: String) -> Self {
        Self::upstream(value)
    }
}

impl From<&str> for SourceError {
    fn from(value: &str) -> Self {
        Self::upstream(value)
    }
}
