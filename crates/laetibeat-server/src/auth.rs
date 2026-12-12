use axum::http::{header::AUTHORIZATION, HeaderMap};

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

        // TODO: 换成 constant-time 比较。
        if provided == expected {
            Ok(())
        } else {
            Err(ApiError::unauthorized("invalid or missing bearer token"))
        }
    }
}
