use async_trait::async_trait;

use crate::{
    LyricDocument, ResolvedAudio, SearchResult, SourceCapabilities, SourceError, SourceKind,
    SourceStatus, TrackSummary,
};

/// 所有远程音源适配器实现的统一端口。
///
/// 平台差异留在适配器内部；service 层只依赖这个 trait。第一版全部使用
/// `async_trait` 以便 `Arc<dyn MusicSource>` 动态分发。
#[async_trait]
pub trait MusicSource: Send + Sync {
    fn id(&self) -> &str;

    fn name(&self) -> &str;

    fn kind(&self) -> SourceKind;

    fn capabilities(&self) -> SourceCapabilities;

    async fn status(&self) -> SourceStatus;

    async fn search(
        &self,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> Result<SearchResult, SourceError>;

    async fn track(&self, native_id: &str) -> Result<TrackSummary, SourceError> {
        let _ = native_id;
        Err(SourceError::not_implemented(
            "track detail is not implemented for this source",
        ))
    }

    async fn lyrics(&self, native_id: &str) -> Result<LyricDocument, SourceError> {
        let _ = native_id;
        Err(SourceError::not_implemented(
            "lyrics are not implemented for this source",
        ))
    }

    /// 返回封面字节。客户端通过服务端封面代理访问，不直接接触上游凭据。
    async fn cover(&self, cover_id: &str, size: Option<i32>) -> Result<Vec<u8>, SourceError> {
        let _ = (cover_id, size);
        Err(SourceError::not_implemented(
            "cover art is not implemented for this source",
        ))
    }

    async fn resolve(
        &self,
        native_id: &str,
        quality: Option<&str>,
    ) -> Result<ResolvedAudio, SourceError> {
        let _ = (native_id, quality);
        Err(SourceError::not_implemented(
            "playback is not implemented for this source",
        ))
    }
}
