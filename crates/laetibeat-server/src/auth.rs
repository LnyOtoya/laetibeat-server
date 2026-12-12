use axum::http::{header::AUTHORIZATION, HeaderMap};
use subtle::ConstantTimeEq;

use crate::error::ApiError;

/// 客户端 -> Laetibeat Server 的 Bearer 鉴权。
///
/// 第一版只支持单个 token；后续可以扩展成 API key / 用户会话。
#[derive(Clone, Default)]
pub struct Auth {
    token: Option<String>,
}

impl Auth {
    pub fn new(token: Option<String>) -> Self {
        Self {
            token: token.filter(|value| !value.trim().is_empty()),
        }
    }

    pub fn check(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let Some(expected) = self.token.as_deref() else {
            return Ok(());
        };

        let provided = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or_default()
            .trim();

        let matches: bool = provided.as_bytes().ct_eq(expected.as_bytes()).into();
        if matches {
            Ok(())
        } else {
            Err(ApiError::unauthorized("invalid or missing bearer token"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers_with(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn allows_all_when_no_token_is_configured() {
        let auth = Auth::new(None);
        assert!(auth.check(&HeaderMap::new()).is_ok());
    }

    #[test]
    fn accepts_matching_bearer_token() {
        let auth = Auth::new(Some("dev".to_string()));
        assert!(auth.check(&headers_with("Bearer dev")).is_ok());
    }

    #[test]
    fn rejects_wrong_or_missing_token() {
        let auth = Auth::new(Some("dev".to_string()));
        assert!(auth.check(&headers_with("Bearer nope")).is_err());
        assert!(auth.check(&HeaderMap::new()).is_err());
    }
}
