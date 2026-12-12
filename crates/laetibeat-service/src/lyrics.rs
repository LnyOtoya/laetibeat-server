use std::sync::Arc;

use laetibeat_domain::{
    ErrorCode, LyricDocument, MusicSource, SourceError, SourceKind, TrackMetadata, TrackRef,
};

use crate::SourceRegistry;

/// 歌词用例：原生歌词失败时按能力走 LX 同平台 fallback。
pub struct LyricsService;

impl LyricsService {
    pub async fn get(
        registry: &SourceRegistry,
        track_ref: &TrackRef,
        metadata: Option<&TrackMetadata>,
    ) -> Result<LyricDocument, SourceError> {
        let source = registry.get(&track_ref.source_id).ok_or_else(|| {
            SourceError::new(
                ErrorCode::SourceNotConfigured,
                format!("source not configured: {}", track_ref.source_id),
            )
            .with_source(track_ref.source_id.clone())
        })?;

        match source.lyrics(&track_ref.native_id).await {
            Ok(lyrics) => Ok(lyrics),
            Err(primary_error) => {
                if should_try_lx_fallback(registry, &source, &primary_error, metadata) {
                    let platform = source.lx_platform().unwrap_or_default();
                    let metadata = metadata.expect("metadata checked by should_try_lx_fallback");
                    let lx = registry
                        .first_of_kind(SourceKind::Lx)
                        .expect("LX source checked by should_try_lx_fallback");

                    match lx
                        .lyrics_fallback(platform, &track_ref.native_id, metadata)
                        .await
                    {
                        Ok(lyrics) => Ok(lyrics),
                        Err(fallback_error) => Err(lyrics_fallback_exhausted(
                            &primary_error,
                            &fallback_error,
                            &track_ref.source_id,
                        )),
                    }
                } else {
                    Err(primary_error)
                }
            }
        }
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

fn lyrics_fallback_exhausted(
    primary: &SourceError,
    fallback: &SourceError,
    source_id: &str,
) -> SourceError {
    let mut error = SourceError::new(
        ErrorCode::FallbackExhausted,
        format!(
            "primary lyrics failed: {}; LX lyric fallback failed: {}",
            primary.message, fallback.message
        ),
    )
    .with_source(source_id.to_string());
    error.retryable = primary.retryable || fallback.retryable;
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use laetibeat_domain::{ResolvedAudio, SearchResult, SourceCapabilities, SourceStatus};

    struct PrimaryLyricsSource;

    #[async_trait]
    impl MusicSource for PrimaryLyricsSource {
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
            Err(SourceError::not_found("primary has no lyrics"))
        }

        async fn resolve(
            &self,
            _native_id: &str,
            _quality: Option<&str>,
        ) -> Result<ResolvedAudio, SourceError> {
            Err(SourceError::not_implemented("not used"))
        }
    }

    struct LxLyricsSource;

    #[async_trait]
    impl MusicSource for LxLyricsSource {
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

        async fn lyrics_fallback(
            &self,
            platform: &str,
            _native_id: &str,
            _metadata: &TrackMetadata,
        ) -> Result<LyricDocument, SourceError> {
            Ok(LyricDocument {
                plain: Some("[00:00]fallback lyric".to_string()),
                source: Some(format!("lx:{platform}")),
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn lyrics_falls_back_to_lx() {
        let registry = SourceRegistry::new(vec![
            Arc::new(PrimaryLyricsSource),
            Arc::new(LxLyricsSource),
        ]);
        let metadata = TrackMetadata {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            ..Default::default()
        };

        let lyrics = LyricsService::get(&registry, &TrackRef::new("primary", "1"), Some(&metadata))
            .await
            .unwrap();
        assert_eq!(lyrics.plain.as_deref(), Some("[00:00]fallback lyric"));
        assert_eq!(lyrics.source.as_deref(), Some("lx:wy"));
    }
}
