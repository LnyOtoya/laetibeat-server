use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use laetibeat_domain::{
    MusicSource, SearchGroup, SearchGroupStatus, SearchResponse, SourceError, SourceInfo,
    SourceKind, SourceStatus,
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

    pub fn first_of_kind(&self, kind: SourceKind) -> Option<Arc<dyn MusicSource>> {
        self.sources
            .iter()
            .find(|source| source.kind() == kind)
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

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use laetibeat_domain::{
        ErrorCode, SearchResult, SourceCapabilities, SourceKind, TrackRef, TrackSummary,
    };

    struct FakeSource {
        id: &'static str,
        fail: bool,
    }

    #[async_trait]
    impl MusicSource for FakeSource {
        fn id(&self) -> &str {
            self.id
        }

        fn name(&self) -> &str {
            self.id
        }

        fn kind(&self) -> SourceKind {
            SourceKind::Unknown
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
            if self.fail {
                return Err(SourceError::upstream("boom"));
            }

            Ok(SearchResult {
                tracks: vec![TrackSummary {
                    reference: TrackRef::new(self.id, "1"),
                    source_id: self.id.to_string(),
                    source_kind: SourceKind::Unknown,
                    native_id: "1".to_string(),
                    title: "title".to_string(),
                    artist: "artist".to_string(),
                    album: "album".to_string(),
                    album_id: None,
                    artist_id: None,
                    cover_url: None,
                    duration_ms: 0,
                    bitrate: None,
                    is_vip: false,
                    extra: None,
                }],
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn marks_partial_when_one_source_fails() {
        let registry = SourceRegistry::new(vec![
            Arc::new(FakeSource {
                id: "ok",
                fail: false,
            }),
            Arc::new(FakeSource {
                id: "bad",
                fail: true,
            }),
        ]);

        let response = registry.search("query", None, 10, 0).await;
        assert!(response.partial);
        assert_eq!(response.groups.len(), 2);

        let bad = response
            .groups
            .iter()
            .find(|group| group.source_id == "bad")
            .expect("bad group");
        assert_eq!(bad.status, SearchGroupStatus::Error);
        assert_eq!(
            bad.error.as_ref().expect("error").code,
            ErrorCode::UpstreamError
        );
    }

    #[tokio::test]
    async fn filters_sources() {
        let registry = SourceRegistry::new(vec![
            Arc::new(FakeSource {
                id: "a",
                fail: false,
            }),
            Arc::new(FakeSource {
                id: "b",
                fail: false,
            }),
        ]);

        let response = registry
            .search("query", Some(vec!["b".to_string()]), 10, 0)
            .await;
        assert!(!response.partial);
        assert_eq!(response.groups.len(), 1);
        assert_eq!(response.groups[0].source_id, "b");
    }
}
