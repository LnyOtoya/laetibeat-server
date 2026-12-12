use std::collections::BTreeMap;

use async_trait::async_trait;
use laetibeat_domain::{
    AlbumSummary, LyricDocument, MusicSource, PlaybackOrigin, PlaylistSummary, ResolvedAudio,
    SearchResult, SourceCapabilities, SourceError, SourceKind, SourceStatus, TrackRef,
    TrackSummary,
};
use laetibeat_online::{OnlineAlbum, OnlineClient, OnlinePlaylist, OnlineTrack};

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

/// 通过 Laetibeat host 访问的在线音源。
///
/// 网易云和 QQ 共用同一套 host HTTP 契约，平台差异只在 `platform` 和
/// capability 声明里。QQ 的收藏/首页/最近播放仍是 TODO。
#[derive(Clone)]
pub struct OnlineSource {
    id: String,
    name: String,
    kind: SourceKind,
    base_url: String,
    token: Option<String>,
    platform: &'static str,
    lx_fallback: bool,
}

/// 语义别名，方便配置层阅读。
pub type NeteaseSource = OnlineSource;

impl OnlineSource {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        kind: SourceKind,
        base_url: impl Into<String>,
        token: Option<String>,
        lx_fallback: bool,
    ) -> Self {
        let platform = match kind {
            SourceKind::Netease => "netease",
            SourceKind::Qq => "qq",
            _ => "unknown",
        };
        Self {
            id: id.into(),
            name: name.into(),
            kind,
            base_url: base_url.into(),
            token,
            platform,
            lx_fallback,
        }
    }

    fn client(&self) -> Result<OnlineClient, SourceError> {
        OnlineClient::new(&self.base_url, self.token.as_deref())
            .map_err(|error| SourceError::upstream(error.to_string()).with_source(self.id.clone()))
    }

    fn map_track(&self, track: &OnlineTrack) -> TrackSummary {
        TrackSummary {
            reference: TrackRef::new(&self.id, &track.platform_id),
            source_id: self.id.clone(),
            source_kind: self.kind,
            native_id: track.platform_id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            album_id: if track.album_id.is_empty() {
                None
            } else {
                Some(track.album_id.clone())
            },
            artist_id: None,
            cover_url: track.cover_url.clone(),
            duration_ms: track.duration_seconds.saturating_mul(1000),
            bitrate: track.bitrate,
            is_vip: track.is_vip,
            extra: track
                .extra_json
                .as_deref()
                .and_then(|raw| serde_json::from_str(raw).ok()),
        }
    }

    fn map_album(&self, album: &OnlineAlbum) -> AlbumSummary {
        AlbumSummary {
            source_id: self.id.clone(),
            source_kind: self.kind,
            id: album.id.clone(),
            title: album.name.clone(),
            artist: album.artist.clone().unwrap_or_default(),
            cover_url: album.cover_url.clone(),
            track_count: Some(album.track_count),
            year: None,
        }
    }

    fn map_playlist(&self, playlist: &OnlinePlaylist) -> PlaylistSummary {
        PlaylistSummary {
            source_id: self.id.clone(),
            source_kind: self.kind,
            id: playlist.id.clone(),
            name: playlist.name.clone(),
            cover_url: playlist.cover_url.clone(),
            track_count: Some(playlist.track_count),
            owner: playlist.creator.clone(),
            description: playlist.description.clone(),
        }
    }

    fn referer(&self) -> &'static str {
        match self.kind {
            SourceKind::Netease => "https://music.163.com/",
            SourceKind::Qq => "https://y.qq.com/",
            _ => "",
        }
    }

    fn search_blocking(
        &self,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> Result<SearchResult, SourceError> {
        let client = self.client()?;
        let songs = client
            .search_songs(self.platform, query, limit, offset)
            .map_err(|error| {
                SourceError::upstream(error.to_string()).with_source(self.id.clone())
            })?;
        let albums = client
            .search_albums(self.platform, query, limit, offset)
            .map_err(|error| {
                SourceError::upstream(error.to_string()).with_source(self.id.clone())
            })?;
        let playlists = client
            .search_playlists(self.platform, query, limit, offset)
            .map_err(|error| {
                SourceError::upstream(error.to_string()).with_source(self.id.clone())
            })?;

        Ok(SearchResult {
            tracks: songs.iter().map(|track| self.map_track(track)).collect(),
            albums: albums.iter().map(|album| self.map_album(album)).collect(),
            artists: Vec::new(),
            playlists: playlists
                .iter()
                .map(|playlist| self.map_playlist(playlist))
                .collect(),
        })
    }

    fn resolve_blocking(
        &self,
        native_id: &str,
        quality: Option<&str>,
    ) -> Result<ResolvedAudio, SourceError> {
        let client = self.client()?;
        let audio = client
            .resolve_audio(self.platform, native_id, quality.unwrap_or("320k"))
            .map_err(|error| {
                SourceError::playback_unavailable(error.to_string()).with_source(self.id.clone())
            })?;

        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), USER_AGENT.to_string());
        let referer = self.referer();
        if !referer.is_empty() {
            headers.insert("Referer".to_string(), referer.to_string());
        }

        Ok(ResolvedAudio {
            url: audio.url,
            quality: Some(audio.quality),
            container: if audio.ext.trim().is_empty() {
                None
            } else {
                Some(audio.ext)
            },
            bitrate: None,
            is_preview: audio.is_preview,
            headers,
            direct_safe: true,
            enforce_https: true,
            expires_at_ms: None,
            seekable: true,
            origin: PlaybackOrigin::Native,
            scrobble_eligible: !audio.is_preview,
        })
    }

    fn lyrics_blocking(&self, native_id: &str) -> Result<LyricDocument, SourceError> {
        let client = self.client()?;
        let lyric = client.lyric(self.platform, native_id).map_err(|error| {
            SourceError::upstream(error.to_string()).with_source(self.id.clone())
        })?;

        if lyric.lyric.trim().is_empty()
            && lyric.translation.is_none()
            && lyric.romanization.is_none()
        {
            return Err(SourceError::not_found("lyrics are empty").with_source(self.id.clone()));
        }

        Ok(LyricDocument {
            plain: Some(lyric.lyric),
            synced: None,
            translation: lyric.translation,
            romanization: lyric.romanization,
            source: Some(self.platform.to_string()),
        })
    }

    fn status_blocking(&self) -> Result<SourceStatus, SourceError> {
        let client = self.client()?;
        client.health().map_err(|error| {
            SourceError::unavailable(error.to_string()).with_source(self.id.clone())
        })?;
        let statuses = client.platform_statuses().map_err(|error| {
            SourceError::upstream(error.to_string()).with_source(self.id.clone())
        })?;
        let authenticated = statuses
            .iter()
            .find(|status| status.source == self.platform)
            .map(|status| status.has_cookie);

        Ok(SourceStatus {
            configured: true,
            authenticated,
            online: Some(true),
            message: None,
        })
    }
}

#[async_trait]
impl MusicSource for OnlineSource {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> SourceKind {
        self.kind
    }

    fn lx_platform(&self) -> Option<&'static str> {
        match self.kind {
            SourceKind::Netease => Some("wy"),
            SourceKind::Qq => Some("tx"),
            _ => None,
        }
    }

    fn lx_fallback_enabled(&self) -> bool {
        self.lx_fallback
    }

    fn capabilities(&self) -> SourceCapabilities {
        let mut capabilities = SourceCapabilities {
            search: true,
            stream: true,
            lyrics: true,
            playlists: true,
            direct_playback: true,
            ..Default::default()
        };

        match self.kind {
            SourceKind::Netease => {
                capabilities.favorites = true;
                capabilities.recommendations = true;
                capabilities.scrobble = true;
                capabilities.login_qr = true;
            }
            SourceKind::Qq => {
                // QQ 的收藏/首页/最近播放尚未接入，先只声明已具备的能力。
                capabilities.recommendations = true;
                capabilities.login_qr = true;
            }
            _ => {}
        }

        capabilities
    }

    async fn status(&self) -> SourceStatus {
        let this = self.clone();
        match tokio::task::spawn_blocking(move || this.status_blocking()).await {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => SourceStatus {
                configured: true,
                authenticated: None,
                online: Some(false),
                message: Some(error.message),
            },
            Err(error) => SourceStatus::offline(format!("status task failed: {error}")),
        }
    }

    async fn search(
        &self,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> Result<SearchResult, SourceError> {
        let this = self.clone();
        let query = query.to_string();
        tokio::task::spawn_blocking(move || this.search_blocking(&query, limit, offset))
            .await
            .map_err(|error| SourceError::internal(format!("search task failed: {error}")))?
    }

    async fn lyrics(&self, native_id: &str) -> Result<LyricDocument, SourceError> {
        let this = self.clone();
        let native_id = native_id.to_string();
        tokio::task::spawn_blocking(move || this.lyrics_blocking(&native_id))
            .await
            .map_err(|error| SourceError::internal(format!("lyrics task failed: {error}")))?
    }

    async fn resolve(
        &self,
        native_id: &str,
        quality: Option<&str>,
    ) -> Result<ResolvedAudio, SourceError> {
        let this = self.clone();
        let native_id = native_id.to_string();
        let quality = quality.map(str::to_string);
        tokio::task::spawn_blocking(move || this.resolve_blocking(&native_id, quality.as_deref()))
            .await
            .map_err(|error| SourceError::internal(format!("resolve task failed: {error}")))?
    }
}
