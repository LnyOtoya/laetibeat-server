use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use laetibeat_domain::{
    MusicSource, SearchGroup, SearchGroupStatus, SearchResponse, SourceError, SourceInfo,
    SourceStatus,
};

/// 已配置音源的注册表。
///
/// 第一版用 `Vec + 线性查找`；音源数量很少，不需要引入额外索引。
pub struct SourceRegistry {
    sources: Vec<Arc<dyn MusicSource>>,
}

impl SourceRegistry {
    pub fn new(sources: Vec<Arc<dyn MusicSource>>) -> Self {
        Self { sources }
    }

    pub fn sources(&self) -> &[Arc<dyn MusicSource>] {
        &self.sources
    }

    pub fn get(&self, source_id: &str) -> Option<Arc<dyn MusicSource>> {
        self.sources
            .iter()
            .find(|source| source.id() == source_id)
            .cloned()
    }

    /// 返回所有音源的能力与实时状态。
    pub async fn infos(&self) -> Vec<SourceInfo> {
        let futures = self.sources.iter().map(|source| async move {
            let status = tokio::time::timeout(Duration::from_secs(5), source.status())
                .await
                .unwrap_or_else(|_| SourceStatus::offline("status check timed out"));
            SourceInfo {
                id: source.id().to_string(),
                kind: source.kind(),
                name: source.name().to_string(),
                capabilities: source.capabilities(),
                status,
            }
        });
        join_all(futures).await
    }

    /// 聚合搜索：每个音源独立超时，失败只影响自己的分组。
    pub async fn search(
        &self,
        query: &str,
        source_ids: Option<Vec<String>>,
        limit: u32,
        offset: u32,
    ) -> SearchResponse {
        let selected: Vec<_> = self
            .sources
            .iter()
            .filter(|source| match &source_ids {
                Some(ids) => ids.iter().any(|id| id == source.id()),
                None => true,
            })
            .cloned()
            .collect();

        let futures = selected.into_iter().map(|source| {
            let query = query.to_string();
            async move {
                let source_id = source.id().to_string();
                let source_kind = source.kind();
                match tokio::time::timeout(
                    Duration::from_secs(20),
                    source.search(&query, limit, offset),
                )
                .await
                {
                    Ok(Ok(result)) => SearchGroup {
                        source_id,
                        source_kind,
                        status: SearchGroupStatus::Ok,
                        tracks: result.tracks,
                        albums: result.albums,
                        artists: result.artists,
                        playlists: result.playlists,
                        error: None,
                    },
                    Ok(Err(error)) => SearchGroup {
                        source_id,
                        source_kind,
                        status: SearchGroupStatus::Error,
                        tracks: Vec::new(),
                        albums: Vec::new(),
                        artists: Vec::new(),
                        playlists: Vec::new(),
                        error: Some(error),
                    },
                    Err(_) => SearchGroup {
                        source_id: source_id.clone(),
                        source_kind,
                        status: SearchGroupStatus::Error,
                        tracks: Vec::new(),
                        albums: Vec::new(),
                        artists: Vec::new(),
                        playlists: Vec::new(),
                        error: Some(
                            SourceError::unavailable("source search timed out")
                                .with_source(source_id),
                        ),
                    },
                }
            }
        });

        let groups = join_all(futures).await;
        let partial = groups
            .iter()
            .any(|group| group.status == SearchGroupStatus::Error);

        SearchResponse { groups, partial }
    }
}
