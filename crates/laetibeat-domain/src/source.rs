use async_trait::async_trait;

use crate::{
    LyricDocument, ResolvedAudio, SearchResult, SourceCapabilities, SourceError, SourceKind,
    SourceStatus, TrackMetadata, TrackSummary,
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

    /// 原生歌词失败时，用 LX 同平台解析歌词。
    async fn lyrics_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
    ) -> Result<LyricDocument, SourceError> {
        let _ = (platform, native_id, metadata);
        Err(SourceError::not_implemented(
            "LX lyric fallback is not implemented for this source",
        ))
    }

    /// 返回封面字节。客户端通过服务端封面代理访问，不直接接触上游凭据。
    async fn cover(&self, cover_id: &str, size: Option<i32>) -> Result<Vec<u8>, SourceError> {
        let _ = (cover_id, size);
        Err(SourceError::not_implemented(
            "cover art is not implemented for this source",
        ))
    }

    /// 原生封面缺失时，用 LX 同平台解析封面 URL。
    async fn cover_url_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
    ) -> Result<Option<String>, SourceError> {
        let _ = (platform, native_id, metadata);
        Ok(None)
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

    /// 带元数据解析播放。默认实现忽略 metadata，供 LX 等需要曲目信息的源覆盖。
    async fn resolve_with_metadata(
        &self,
        native_id: &str,
        quality: Option<&str>,
        metadata: Option<&TrackMetadata>,
    ) -> Result<ResolvedAudio, SourceError> {
        let _ = metadata;
        self.resolve(native_id, quality).await
    }

    /// 该音源可映射到的 LX platform（wy/tx/kw/kg/mg）。
    fn lx_platform(&self) -> Option<&'static str> {
        None
    }

    /// 是否允许原生解析失败/试听时走 LX fallback。
    fn lx_fallback_enabled(&self) -> bool {
        false
    }

    /// 使用 LX 解析同平台曲目。
    ///
    /// `platform` 由主音源的 `lx_platform()` 提供；`metadata` 来自客户端搜索
    /// 结果，用于构造 LX 脚本需要的 `LxMusicInfo`。
    async fn resolve_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
        quality: Option<&str>,
    ) -> Result<ResolvedAudio, SourceError> {
        let _ = (platform, native_id, metadata, quality);
        Err(SourceError::not_implemented(
            "LX fallback is not implemented for this source",
        ))
    }
}
