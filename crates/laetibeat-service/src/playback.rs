use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use laetibeat_domain::{
    Delivery, DeliveryMode, DirectPlayback, ErrorCode, MusicSource, PlaybackPlan, ProxyPlayback,
    ResolutionStep, ResolvedAudio, SourceError, SourceKind, TrackMetadata, TrackRef,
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
    /// 实际解析出 URL 的音源（native 或 LX fallback）。
    pub source_id: String,
    pub native_id: String,
    pub quality: Option<String>,
    pub fallback: Option<FallbackTarget>,
    pub metadata: Option<TrackMetadata>,
}

#[derive(Debug, Clone)]
pub struct FallbackTarget {
    pub platform: String,
    pub metadata: TrackMetadata,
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
        metadata: Option<&TrackMetadata>,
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

        let mut actual_source_id = track_ref.source_id.clone();
        let mut active_fallback: Option<FallbackTarget> = None;
        let mut resolution_trace: Vec<ResolutionStep> = Vec::new();

        let primary_started = Instant::now();
        let mut resolved = match source
            .resolve(&track_ref.native_id, requested_quality)
            .await
        {
            Ok(resolved) => {
                let stage = if resolved.is_preview {
                    "native_preview"
                } else {
                    "native"
                };
                resolution_trace.push(ResolutionStep {
                    stage: stage.to_string(),
                    source_id: track_ref.source_id.clone(),
                    elapsed_ms: primary_started.elapsed().as_millis() as u64,
                    ok: true,
                    error: None,
                });
                resolved
            }
            Err(primary_error) => {
                resolution_trace.push(ResolutionStep {
                    stage: "native".to_string(),
                    source_id: track_ref.source_id.clone(),
                    elapsed_ms: primary_started.elapsed().as_millis() as u64,
                    ok: false,
                    error: Some(primary_error.message.clone()),
                });

                if should_try_lx_fallback(registry, &source, &primary_error, metadata) {
                    let Some(metadata) = metadata else {
                        return Err(primary_error);
                    };
                    let fallback_started = Instant::now();
                    match resolve_with_lx(registry, &source, track_ref, metadata, requested_quality)
                        .await
                    {
                        Ok((lx_source, audio)) => {
                            actual_source_id = lx_source.id().to_string();
                            active_fallback = Some(FallbackTarget {
                                platform: source.lx_platform().unwrap_or_default().to_string(),
                                metadata: metadata.clone(),
                            });
                            resolution_trace.push(ResolutionStep {
                                stage: "lx_fallback".to_string(),
                                source_id: actual_source_id.clone(),
                                elapsed_ms: fallback_started.elapsed().as_millis() as u64,
                                ok: true,
                                error: None,
                            });
                            audio
                        }
                        Err(fallback_error) => {
                            resolution_trace.push(ResolutionStep {
                                stage: "lx_fallback".to_string(),
                                source_id: registry
                                    .first_of_kind(SourceKind::Lx)
                                    .map(|source| source.id().to_string())
                                    .unwrap_or_default(),
                                elapsed_ms: fallback_started.elapsed().as_millis() as u64,
                                ok: false,
                                error: Some(fallback_error.message.clone()),
                            });
                            return Err(fallback_exhausted(
                                &primary_error,
                                &fallback_error,
                                &track_ref.source_id,
                            ));
                        }
                    }
                } else {
                    return Err(primary_error);
                }
            }
        };

        // 原生只返回试听时，按当前项目既有策略尝试 LX 完整音源；fail 则报错。
        if resolved.is_preview && source.lx_fallback_enabled() {
            if let (Some(platform), Some(metadata)) = (source.lx_platform(), metadata) {
                if registry.first_of_kind(SourceKind::Lx).is_none() {
                    tracing::warn!(
                        source = source.id(),
                        "primary returned preview, but no LX source is configured"
                    );
                } else {
                    let fallback_started = Instant::now();
                    match resolve_with_lx(registry, &source, track_ref, metadata, requested_quality)
                        .await
                    {
                        Ok((lx_source, audio)) => {
                            actual_source_id = lx_source.id().to_string();
                            active_fallback = Some(FallbackTarget {
                                platform: platform.to_string(),
                                metadata: metadata.clone(),
                            });
                            resolution_trace.push(ResolutionStep {
                                stage: "lx_fallback".to_string(),
                                source_id: actual_source_id.clone(),
                                elapsed_ms: fallback_started.elapsed().as_millis() as u64,
                                ok: true,
                                error: None,
                            });
                            resolved = audio;
                        }
                        Err(fallback_error) => {
                            resolution_trace.push(ResolutionStep {
                                stage: "lx_fallback".to_string(),
                                source_id: registry
                                    .first_of_kind(SourceKind::Lx)
                                    .map(|source| source.id().to_string())
                                    .unwrap_or_default(),
                                elapsed_ms: fallback_started.elapsed().as_millis() as u64,
                                ok: false,
                                error: Some(fallback_error.message.clone()),
                            });
                            return Err(SourceError::new(
                                ErrorCode::FallbackExhausted,
                                format!(
                                    "primary returned preview; LX fallback failed: {}",
                                    fallback_error.message
                                ),
                            )
                            .with_source(track_ref.source_id.clone()));
                        }
                    }
                }
            } else {
                tracing::warn!(
                    source = source.id(),
                    "primary returned preview, but metadata/platform is missing; LX fallback skipped"
                );
            }
        }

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
            source_id: actual_source_id,
            native_id: track_ref.native_id.clone(),
            quality: requested_quality.map(str::to_string),
            fallback: active_fallback,
            metadata: metadata.cloned(),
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
            resolution_trace,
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

        let resolved = if let Some(fallback) = &target.fallback {
            source
                .resolve_fallback(
                    &fallback.platform,
                    &target.native_id,
                    &fallback.metadata,
                    target.quality.as_deref(),
                )
                .await?
        } else {
            source
                .resolve_with_metadata(
                    &target.native_id,
                    target.quality.as_deref(),
                    target.metadata.as_ref(),
                )
                .await?
        };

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
            fallback: target.fallback.clone(),
            metadata: target.metadata.clone(),
        };
        self.tokens.replace(token, refreshed.clone());
        Ok(refreshed)
    }
}

fn should_try_lx_fallback(
    registry: &SourceRegistry,
    source: &Arc<dyn MusicSource>,
    error: &SourceError,
    metadata: Option<&TrackMetadata>,
) -> bool {
    source.lx_fallback_enabled()
        && source.lx_platform().is_some()
        && metadata.is_some()
        && registry.first_of_kind(SourceKind::Lx).is_some()
        && !matches!(
            error.code,
            ErrorCode::Unauthorized
                | ErrorCode::SourceAuthRequired
                | ErrorCode::SourceNotConfigured
        )
}

async fn resolve_with_lx(
    registry: &SourceRegistry,
    source: &Arc<dyn MusicSource>,
    track_ref: &TrackRef,
    metadata: &TrackMetadata,
    quality: Option<&str>,
) -> Result<(Arc<dyn MusicSource>, ResolvedAudio), SourceError> {
    let platform = source.lx_platform().ok_or_else(|| {
        SourceError::unsupported("source has no LX platform mapping")
            .with_source(source.id().to_string())
    })?;
    let lx = registry.first_of_kind(SourceKind::Lx).ok_or_else(|| {
        SourceError::new(
            ErrorCode::SourceNotConfigured,
            "LX source is not configured",
        )
        .with_source("lx")
    })?;

    let audio = lx
        .resolve_fallback(platform, &track_ref.native_id, metadata, quality)
        .await?;
    Ok((lx, audio))
}

fn fallback_exhausted(
    primary: &SourceError,
    fallback: &SourceError,
    source_id: &str,
) -> SourceError {
    let mut error = SourceError::new(
        ErrorCode::FallbackExhausted,
        format!(
            "primary failed: {}; LX fallback failed: {}",
            primary.message, fallback.message
        ),
    )
    .with_source(source_id.to_string());
    error.retryable = primary.retryable || fallback.retryable;
    error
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
        MusicSource, PlaybackOrigin, ResolvedAudio, SearchResult, SourceCapabilities, SourceKind,
        SourceStatus, TrackMetadata,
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

    struct PreviewSource;

    #[async_trait]
    impl MusicSource for PreviewSource {
        fn id(&self) -> &str {
            "preview"
        }

        fn name(&self) -> &str {
            "Preview"
        }

        fn kind(&self) -> SourceKind {
            SourceKind::Netease
        }

        fn capabilities(&self) -> SourceCapabilities {
            SourceCapabilities::default()
        }

        fn lx_platform(&self) -> Option<&'static str> {
            Some("wy")
        }

        fn lx_fallback_enabled(&self) -> bool {
            true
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
                url: "https://native.example/preview.mp3".to_string(),
                direct_safe: true,
                is_preview: true,
                scrobble_eligible: true,
                seekable: true,
                ..Default::default()
            })
        }
    }

    struct AuthSource;

    #[async_trait]
    impl MusicSource for AuthSource {
        fn id(&self) -> &str {
            "auth"
        }

        fn name(&self) -> &str {
            "Auth"
        }

        fn kind(&self) -> SourceKind {
            SourceKind::Netease
        }

        fn capabilities(&self) -> SourceCapabilities {
            SourceCapabilities::default()
        }

        fn lx_platform(&self) -> Option<&'static str> {
            Some("wy")
        }

        fn lx_fallback_enabled(&self) -> bool {
            true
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
            Err(SourceError::auth_required("login required"))
        }
    }

    struct FakeLxSource {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl MusicSource for FakeLxSource {
        fn id(&self) -> &str {
            "lx"
        }

        fn name(&self) -> &str {
            "LX"
        }

        fn kind(&self) -> SourceKind {
            SourceKind::Lx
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

        async fn resolve_fallback(
            &self,
            _platform: &str,
            _native_id: &str,
            _metadata: &TrackMetadata,
            _quality: Option<&str>,
        ) -> Result<ResolvedAudio, SourceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ResolvedAudio {
                url: "https://lx.example/full.mp3".to_string(),
                direct_safe: true,
                is_preview: false,
                scrobble_eligible: false,
                seekable: true,
                origin: PlaybackOrigin::LxFallback,
                ..Default::default()
            })
        }
    }

    fn metadata() -> TrackMetadata {
        TrackMetadata {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration_ms: 180_000,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn preview_uses_lx_fallback() {
        let lx = Arc::new(FakeLxSource {
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let registry = SourceRegistry::new(vec![Arc::new(PreviewSource), lx.clone()]);
        let service = PlaybackService::new(StreamTokenStore::new(), "320k");

        let plan = service
            .resolve(
                &registry,
                &TrackRef::new("preview", "1"),
                None,
                Some(&metadata()),
                Delivery::Proxy,
            )
            .await
            .unwrap();

        assert_eq!(plan.origin, PlaybackOrigin::LxFallback);
        assert!(!plan.is_preview);
        assert!(!plan.scrobble_eligible);
        assert!(plan.proxy.is_some());
        assert_eq!(lx.calls.load(Ordering::SeqCst), 1);
        let stages: Vec<_> = plan
            .resolution_trace
            .iter()
            .map(|step| step.stage.as_str())
            .collect();
        assert_eq!(stages, vec!["native_preview", "lx_fallback"]);
        assert!(plan.resolution_trace.iter().all(|step| step.ok));

        let token = plan
            .proxy
            .as_ref()
            .unwrap()
            .url
            .trim_start_matches("/v1/stream/")
            .to_string();
        let target = service.tokens().get(&token).expect("fallback target");
        assert_eq!(target.source_id, "lx");
        assert!(target.fallback.is_some());

        let refreshed = service.refresh(&registry, &token, &target).await.unwrap();
        assert!(refreshed.url.ends_with("full.mp3"));
        assert_eq!(lx.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn auth_error_does_not_trigger_lx_fallback() {
        let lx = Arc::new(FakeLxSource {
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let registry = SourceRegistry::new(vec![Arc::new(AuthSource), lx.clone()]);
        let service = PlaybackService::new(StreamTokenStore::new(), "320k");

        let error = service
            .resolve(
                &registry,
                &TrackRef::new("auth", "1"),
                None,
                Some(&metadata()),
                Delivery::Auto,
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::SourceAuthRequired);
        assert_eq!(lx.calls.load(Ordering::SeqCst), 0);
    }
}
