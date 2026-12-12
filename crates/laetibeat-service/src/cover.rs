use laetibeat_domain::{ErrorCode, SourceError, SourceKind, TrackMetadata, TrackRef};

use crate::SourceRegistry;

/// 封面用例：优先使用客户端已有的封面 URL，缺失时尝试 LX 同平台封面。
pub struct CoverService;

impl CoverService {
    pub async fn resolve_url(
        registry: &SourceRegistry,
        track_ref: &TrackRef,
        metadata: Option<&TrackMetadata>,
    ) -> Result<String, SourceError> {
        let source = registry.get(&track_ref.source_id).ok_or_else(|| {
            SourceError::new(
                ErrorCode::SourceNotConfigured,
                format!("source not configured: {}", track_ref.source_id),
            )
            .with_source(track_ref.source_id.clone())
        })?;

        if let Some(url) = metadata
            .and_then(|metadata| metadata.cover_url.as_deref())
            .filter(|url| !url.trim().is_empty())
        {
            return Ok(url.to_string());
        }

        if source.lx_fallback_enabled() {
            if let (Some(platform), Some(metadata)) = (source.lx_platform(), metadata) {
                if let Some(lx) = registry.first_of_kind(SourceKind::Lx) {
                    if let Some(url) = lx
                        .cover_url_fallback(platform, &track_ref.native_id, metadata)
                        .await?
                        .filter(|url| !url.trim().is_empty())
                    {
                        return Ok(url);
                    }
                }
            }
        }

        Err(SourceError::not_found("cover URL is not available")
            .with_source(track_ref.source_id.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use laetibeat_domain::{
        LyricDocument, MusicSource, ResolvedAudio, SearchResult, SourceCapabilities, SourceStatus,
    };
    use std::sync::Arc;

    struct PrimaryCoverSource;

    #[async_trait]
    impl MusicSource for PrimaryCoverSource {
        fn id(&self) -> &str {
            "primary"
        }

        fn name(&self) -> &str {
            "Primary"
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

        async fn lyrics(&self, _native_id: &str) -> Result<LyricDocument, SourceError> {
            Err(SourceError::not_implemented("not used"))
        }

        async fn resolve(
            &self,
            _native_id: &str,
            _quality: Option<&str>,
        ) -> Result<ResolvedAudio, SourceError> {
            Err(SourceError::not_implemented("not used"))
        }
    }

    struct LxCoverSource;

    #[async_trait]
    impl MusicSource for LxCoverSource {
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

        async fn cover_url_fallback(
            &self,
            platform: &str,
            _native_id: &str,
            _metadata: &TrackMetadata,
        ) -> Result<Option<String>, SourceError> {
            Ok(Some(format!("https://lx.example/{platform}.jpg")))
        }
    }

    fn metadata(cover_url: Option<&str>) -> TrackMetadata {
        TrackMetadata {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            cover_url: cover_url.map(str::to_string),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn uses_metadata_cover_before_lx() {
        let registry =
            SourceRegistry::new(vec![Arc::new(PrimaryCoverSource), Arc::new(LxCoverSource)]);
        let url = CoverService::resolve_url(
            &registry,
            &TrackRef::new("primary", "1"),
            Some(&metadata(Some("/v1/cover/abc"))),
        )
        .await
        .unwrap();
        assert_eq!(url, "/v1/cover/abc");
    }

    #[tokio::test]
    async fn falls_back_to_lx_cover() {
        let registry =
            SourceRegistry::new(vec![Arc::new(PrimaryCoverSource), Arc::new(LxCoverSource)]);
        let url = CoverService::resolve_url(
            &registry,
            &TrackRef::new("primary", "1"),
            Some(&metadata(None)),
        )
        .await
        .unwrap();
        assert_eq!(url, "https://lx.example/wy.jpg");
    }
}
