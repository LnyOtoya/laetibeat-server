use std::collections::BTreeMap;

use async_trait::async_trait;
use laetibeat_domain::{
    encode_pair, AlbumSummary, ArtistSummary, LyricDocument, MusicSource, PlaybackOrigin,
    ResolvedAudio, SearchResult, SourceCapabilities, SourceError, SourceKind, SourceStatus,
    TrackRef, TrackSummary,
};
use laetibeat_remote::{self as remote, RemoteAlbum, RemoteArtist, RemoteTrack, SubsonicConfig};

/// Navidrome / OpenSubsonic 音源适配器。
///
/// 注意：这里的 “Subsonic” 是我们消费的上游协议；Laetibeat Server 自己对外
/// 暴露的 OpenSubsonic facade 是另一个模块，二者不要混淆。
#[derive(Clone)]
pub struct SubsonicSource {
    id: String,
    name: String,
}

impl SubsonicSource {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        config: SubsonicConfig,
    ) -> Result<Self, SourceError> {
        let id = id.into();
        remote::register(&config).map_err(|error| {
            SourceError::unavailable(format!("cannot register subsonic source: {error}"))
                .with_source(id.clone())
        })?;
        Ok(Self {
            id,
            name: name.into(),
        })
    }

    fn cover_url(&self, cover_id: &str) -> String {
        format!("/v1/cover/{}", encode_pair(&self.id, cover_id))
    }

    fn map_track(&self, track: &RemoteTrack) -> TrackSummary {
        TrackSummary {
            reference: TrackRef::new(&self.id, &track.id),
            source_id: self.id.clone(),
            source_kind: SourceKind::Subsonic,
            native_id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            album_id: track.album_id.clone(),
            artist_id: track.artist_id.clone(),
            cover_url: track.cover_id.as_deref().map(|id| self.cover_url(id)),
            duration_ms: track.duration_seconds.max(0) as u64 * 1000,
            bitrate: track.bit_rate.map(|value| value as u32),
            is_vip: false,
            extra: None,
        }
    }

    fn map_album(&self, album: &RemoteAlbum) -> AlbumSummary {
        AlbumSummary {
            source_id: self.id.clone(),
            source_kind: SourceKind::Subsonic,
            id: album.id.clone(),
            title: album.title.clone(),
            artist: album.artist.clone(),
            cover_url: album.cover_id.as_deref().map(|id| self.cover_url(id)),
            track_count: album.song_count.map(|value| value.max(0) as u32),
            year: album.year,
        }
    }

    fn map_artist(&self, artist: &RemoteArtist) -> ArtistSummary {
        ArtistSummary {
            source_id: self.id.clone(),
            source_kind: SourceKind::Subsonic,
            id: artist.id.clone(),
            name: artist.name.clone(),
            cover_url: artist.cover_id.as_deref().map(|id| self.cover_url(id)),
            album_count: artist.album_count.map(|value| value.max(0) as u32),
        }
    }

    fn search_blocking(
        &self,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> Result<SearchResult, SourceError> {
        let limit = limit.max(1) as i32;
        let offset = offset as i32;
        let result =
            remote::search3_page(&self.id, query, limit, limit, limit, offset, offset, offset)
                .map_err(|error| SourceError::upstream(error).with_source(self.id.clone()))?;

        Ok(SearchResult {
            tracks: result
                .tracks
                .iter()
                .map(|track| self.map_track(track))
                .collect(),
            albums: result
                .albums
                .iter()
                .map(|album| self.map_album(album))
                .collect(),
            artists: result
                .artists
                .iter()
                .map(|artist| self.map_artist(artist))
                .collect(),
            playlists: Vec::new(),
        })
    }

    fn track_blocking(&self, native_id: &str) -> Result<TrackSummary, SourceError> {
        let track = remote::get_song(&self.id, native_id)
            .map_err(|error| SourceError::upstream(error).with_source(self.id.clone()))?;
        Ok(self.map_track(&track))
    }

    fn cover_blocking(&self, cover_id: &str, size: Option<i32>) -> Result<Vec<u8>, SourceError> {
        remote::get_cover_art(&self.id, cover_id, size)
            .map_err(|error| SourceError::upstream(error).with_source(self.id.clone()))
    }

    fn resolve_blocking(&self, native_id: &str) -> Result<ResolvedAudio, SourceError> {
        let url = remote::stream_url(&self.id, native_id).map_err(|error| {
            SourceError::playback_unavailable(error).with_source(self.id.clone())
        })?;

        Ok(ResolvedAudio {
            url,
            quality: None,
            container: None,
            bitrate: None,
            is_preview: false,
            headers: BTreeMap::new(),
            direct_safe: true,
            enforce_https: false,
            expires_at_ms: None,
            seekable: true,
            origin: PlaybackOrigin::Native,
            scrobble_eligible: true,
        })
    }

    fn lyrics_blocking(&self, native_id: &str) -> Result<LyricDocument, SourceError> {
        let text = remote::get_lyrics(&self.id, native_id, "", "")
            .map_err(|error| SourceError::upstream(error).with_source(self.id.clone()))?
            .ok_or_else(|| {
                SourceError::not_found("lyrics not found").with_source(self.id.clone())
            })?;

        Ok(LyricDocument {
            plain: Some(text),
            synced: None,
            translation: None,
            romanization: None,
            source: Some("subsonic".to_string()),
        })
    }

    fn status_blocking(&self) -> Result<SourceStatus, SourceError> {
        remote::ping(&self.id)
            .map_err(|error| SourceError::unavailable(error).with_source(self.id.clone()))?;
        Ok(SourceStatus {
            configured: true,
            authenticated: Some(true),
            online: Some(true),
            message: None,
        })
    }
}

#[async_trait]
impl MusicSource for SubsonicSource {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> SourceKind {
        SourceKind::Subsonic
    }

    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities {
            search: true,
            stream: true,
            lyrics: true,
            playlists: true,
            favorites: true,
            recommendations: false,
            scrobble: true,
            login_qr: false,
            browsable_library: true,
            direct_playback: true,
        }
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

    async fn track(&self, native_id: &str) -> Result<TrackSummary, SourceError> {
        let this = self.clone();
        let native_id = native_id.to_string();
        tokio::task::spawn_blocking(move || this.track_blocking(&native_id))
            .await
            .map_err(|error| SourceError::internal(format!("track task failed: {error}")))?
    }

    async fn cover(&self, cover_id: &str, size: Option<i32>) -> Result<Vec<u8>, SourceError> {
        let this = self.clone();
        let cover_id = cover_id.to_string();
        tokio::task::spawn_blocking(move || this.cover_blocking(&cover_id, size))
            .await
            .map_err(|error| SourceError::internal(format!("cover task failed: {error}")))?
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
        _quality: Option<&str>,
    ) -> Result<ResolvedAudio, SourceError> {
        let this = self.clone();
        let native_id = native_id.to_string();
        tokio::task::spawn_blocking(move || this.resolve_blocking(&native_id))
            .await
            .map_err(|error| SourceError::internal(format!("resolve task failed: {error}")))?
    }
}
