use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use laetibeat_domain::{
    Delivery, DeliveryMode, DirectPlayback, ErrorCode, PlaybackPlan, ProxyPlayback, SourceError,
    TrackRef,
};
use uuid::Uuid;

use crate::SourceRegistry;

const DEFAULT_PROXY_TTL_MS: u64 = 10 * 60 * 1000;

/// 服务端代理流的上游目标。
#[derive(Debug, Clone)]
pub struct StreamTarget {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub expires_at_ms: u64,
}

/// 内存中的 stream token 表。
///
/// 第一版用随机 token + 内存映射；服务重启后 token 失效。后续可以换成
/// HMAC 签名 token，或落 SQLite。
#[derive(Clone, Default)]
pub struct StreamTokenStore {
    inner: Arc<Mutex<HashMap<String, StreamTarget>>>,
}

impl StreamTokenStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, target: StreamTarget) -> String {
        let token = Uuid::new_v4().simple().to_string();
        if let Ok(mut inner) = self.inner.lock() {
            inner.retain(|_, value| value.expires_at_ms > now_ms());
            inner.insert(token.clone(), target);
        }
        token
    }

    pub fn get(&self, token: &str) -> Option<StreamTarget> {
        let mut inner = self.inner.lock().ok()?;
        let now = now_ms();
        inner.retain(|_, value| value.expires_at_ms > now);
        inner.get(token).cloned()
    }
}

pub struct PlaybackService {
    tokens: StreamTokenStore,
    default_quality: String,
    proxy_ttl_ms: u64,
}

impl PlaybackService {
    pub fn new(tokens: StreamTokenStore, default_quality: impl Into<String>) -> Self {
        Self {
            tokens,
            default_quality: default_quality.into(),
            proxy_ttl_ms: DEFAULT_PROXY_TTL_MS,
        }
    }

    pub fn tokens(&self) -> &StreamTokenStore {
        &self.tokens
    }

    pub async fn resolve(
        &self,
        registry: &SourceRegistry,
        track_ref: &TrackRef,
        quality: Option<&str>,
        delivery: Delivery,
    ) -> Result<PlaybackPlan, SourceError> {
        let source = registry.get(&track_ref.source_id).ok_or_else(|| {
            SourceError::new(
                ErrorCode::SourceNotConfigured,
                format!("source not configured: {}", track_ref.source_id),
            )
            .with_source(track_ref.source_id.clone())
        })?;

        let requested_quality = quality
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                let value = self.default_quality.trim();
                if value.is_empty() {
                    None
                } else {
                    Some(value)
                }
            });

        let resolved = source
            .resolve(&track_ref.native_id, requested_quality)
            .await?;

        if resolved.url.trim().is_empty() {
            return Err(
                SourceError::playback_unavailable("source returned an empty playback URL")
                    .with_source(track_ref.source_id.clone()),
            );
        }

        let now = now_ms();
        let expires_at_ms = resolved
            .expires_at_ms
            .unwrap_or(now.saturating_add(self.proxy_ttl_ms));

        let token = self.tokens.insert(StreamTarget {
            url: resolved.url.clone(),
            headers: resolved.headers.clone(),
            expires_at_ms,
        });
        let proxy = ProxyPlayback {
            url: format!("/v1/stream/{token}"),
            expires_at_ms: Some(expires_at_ms),
        };

        // 客户端明确要求 proxy 时，不返回带凭据/headers 的上游直链。
        let direct = if resolved.direct_safe && delivery != Delivery::Proxy {
            Some(DirectPlayback {
                url: resolved.url.clone(),
                headers: resolved.headers.clone(),
                expires_at_ms: resolved.expires_at_ms,
                seekable: resolved.seekable,
                enforce_https: resolved.enforce_https,
                requires_local_proxy: resolved.enforce_https || !resolved.headers.is_empty(),
            })
        } else {
            None
        };

        let preferred = match delivery {
            Delivery::Proxy => DeliveryMode::Proxy,
            Delivery::Direct => {
                if direct.is_some() {
                    DeliveryMode::Direct
                } else {
                    DeliveryMode::Proxy
                }
            }
            Delivery::Auto => {
                if direct.is_some() {
                    DeliveryMode::Direct
                } else {
                    DeliveryMode::Proxy
                }
            }
        };

        let fallback = if preferred == DeliveryMode::Direct {
            vec![DeliveryMode::Direct, DeliveryMode::Proxy]
        } else {
            vec![DeliveryMode::Proxy]
        };

        Ok(PlaybackPlan {
            track_ref: track_ref.clone(),
            preferred,
            direct,
            proxy: Some(proxy),
            fallback,
            origin: resolved.origin,
            is_preview: resolved.is_preview,
            scrobble_eligible: resolved.scrobble_eligible && !resolved.is_preview,
            quality: resolved.quality,
            container: resolved.container,
            bitrate: resolved.bitrate,
            expires_at_ms: Some(expires_at_ms),
            seekable: resolved.seekable,
        })
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use laetibeat_domain::{
        MusicSource, ResolvedAudio, SearchResult, SourceCapabilities, SourceKind, SourceStatus,
    };
    use std::sync::Arc;

    struct FakeSource;

    #[async_trait]
    impl MusicSource for FakeSource {
        fn id(&self) -> &str {
            "fake"
        }

        fn name(&self) -> &str {
            "Fake"
        }

        fn kind(&self) -> SourceKind {
            SourceKind::Subsonic
        }

        fn capabilities(&self) -> SourceCapabilities {
            SourceCapabilities::default()
        }

        async fn status(&self) -> SourceStatus {
            SourceStatus::online()
        }

        async fn search(
            &self,
            _query: &str,
            _limit: u32,
            _offset: u32,
        ) -> Result<SearchResult, SourceError> {
            Ok(SearchResult::default())
        }

        async fn resolve(
            &self,
            _native_id: &str,
            _quality: Option<&str>,
        ) -> Result<ResolvedAudio, SourceError> {
            Ok(ResolvedAudio {
                url: "http://example.test/audio.flac".to_string(),
                direct_safe: true,
                enforce_https: false,
                seekable: true,
                scrobble_eligible: true,
                ..Default::default()
            })
        }
    }

    fn registry() -> SourceRegistry {
        SourceRegistry::new(vec![Arc::new(FakeSource)])
    }

    #[tokio::test]
    async fn proxy_request_omits_direct_url() {
        let service = PlaybackService::new(StreamTokenStore::new(), "320k");
        let plan = service
            .resolve(
                &registry(),
                &TrackRef::new("fake", "1"),
                None,
                Delivery::Proxy,
            )
            .await
            .unwrap();

        assert_eq!(plan.preferred, DeliveryMode::Proxy);
        assert!(plan.direct.is_none());
        assert_eq!(plan.fallback, vec![DeliveryMode::Proxy]);
        assert!(plan.proxy.is_some());
    }

    #[tokio::test]
    async fn auto_uses_adapter_https_policy() {
        let service = PlaybackService::new(StreamTokenStore::new(), "320k");
        let plan = service
            .resolve(
                &registry(),
                &TrackRef::new("fake", "1"),
                None,
                Delivery::Auto,
            )
            .await
            .unwrap();

        assert_eq!(plan.preferred, DeliveryMode::Direct);
        let direct = plan.direct.expect("direct plan");
        assert!(!direct.enforce_https);
        assert!(!direct.requires_local_proxy);
        assert_eq!(
            plan.fallback,
            vec![DeliveryMode::Direct, DeliveryMode::Proxy]
        );
    }
}
