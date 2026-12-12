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
    /// 用于上游 URL 过期/403 时重新解析。
    pub source_id: String,
    pub native_id: String,
    pub quality: Option<String>,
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

    /// 用新的上游目标替换已有 token；token 本身保持不变。
    pub fn replace(&self, token: &str, target: StreamTarget) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        if !inner.contains_key(token) {
            return false;
        }
        inner.insert(token.to_string(), target);
        true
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
            source_id: track_ref.source_id.clone(),
            native_id: track_ref.native_id.clone(),
            quality: requested_quality.map(str::to_string),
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

    /// 上游 URL 过期/403 时重新解析，并用同一 token 替换目标。
    pub async fn refresh(
        &self,
        registry: &SourceRegistry,
        token: &str,
        target: &StreamTarget,
    ) -> Result<StreamTarget, SourceError> {
        let source = registry.get(&target.source_id).ok_or_else(|| {
            SourceError::new(
                ErrorCode::SourceNotConfigured,
                format!("source not configured: {}", target.source_id),
            )
            .with_source(target.source_id.clone())
        })?;

        let resolved = source
            .resolve(&target.native_id, target.quality.as_deref())
            .await?;
        if resolved.url.trim().is_empty() {
            return Err(
                SourceError::playback_unavailable("source returned an empty playback URL")
                    .with_source(target.source_id.clone()),
            );
        }

        let now = now_ms();
        let expires_at_ms = resolved
            .expires_at_ms
            .unwrap_or(now.saturating_add(self.proxy_ttl_ms));

        let refreshed = StreamTarget {
            url: resolved.url,
            headers: resolved.headers,
            expires_at_ms,
            source_id: target.source_id.clone(),
            native_id: target.native_id.clone(),
            quality: target.quality.clone(),
        };
        self.tokens.replace(token, refreshed.clone());
        Ok(refreshed)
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
    use std::sync::atomic::{AtomicUsize, Ordering};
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

    struct RotatingSource {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl MusicSource for RotatingSource {
        fn id(&self) -> &str {
            "rotating"
        }

        fn name(&self) -> &str {
            "Rotating"
        }

        fn kind(&self) -> SourceKind {
            SourceKind::Netease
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
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ResolvedAudio {
                url: format!("http://example.test/{call}.mp3"),
                direct_safe: true,
                enforce_https: true,
                headers: BTreeMap::from([("Referer".to_string(), "https://music.163.com/".into())]),
                seekable: true,
                scrobble_eligible: true,
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn refresh_replaces_stream_target() {
        let service = PlaybackService::new(StreamTokenStore::new(), "320k");
        let registry = SourceRegistry::new(vec![Arc::new(RotatingSource {
            calls: AtomicUsize::new(0),
        })]);

        let plan = service
            .resolve(
                &registry,
                &TrackRef::new("rotating", "1"),
                None,
                Delivery::Proxy,
            )
            .await
            .unwrap();
        let token = plan
            .proxy
            .as_ref()
            .unwrap()
            .url
            .trim_start_matches("/v1/stream/")
            .to_string();
        let first = service.tokens().get(&token).expect("first target");
        assert!(first.url.ends_with("/0.mp3"));

        let refreshed = service.refresh(&registry, &token, &first).await.unwrap();
        assert!(refreshed.url.ends_with("/1.mp3"));
        let stored = service.tokens().get(&token).expect("refreshed target");
        assert!(stored.url.ends_with("/1.mp3"));
    }
}
