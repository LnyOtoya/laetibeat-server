use async_trait::async_trait;
use laetibeat_domain::{
    MusicSource, SearchResult, SourceCapabilities, SourceError, SourceKind, SourceStatus,
};

/// 洛雪音源宿主占位。
///
/// TODO:
/// - 把 `laetibeat_lx` 的 QuickJS 运行时放进专用阻塞线程池；
/// - 实现脚本导入/启用/优先级；
/// - 实现 `search` 与 `resolve`；
/// - 在 `PlaybackService` 中接入“原生失败 -> LX 同平台 fallback”策略。
#[derive(Clone)]
pub struct LxSource {
    id: String,
    name: String,
}

impl LxSource {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
        }
    }
}

#[async_trait]
impl MusicSource for LxSource {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> SourceKind {
        SourceKind::Lx
    }

    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities::default()
    }

    async fn status(&self) -> SourceStatus {
        SourceStatus::offline("LX adapter placeholder; runtime integration pending")
    }

    async fn search(
        &self,
        _query: &str,
        _limit: u32,
        _offset: u32,
    ) -> Result<SearchResult, SourceError> {
        Err(SourceError::not_implemented(
            "LX search is not implemented yet",
        ))
    }
}
