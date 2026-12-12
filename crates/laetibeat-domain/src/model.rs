use serde::{Deserialize, Serialize};

use crate::{SourceError, TrackRef};

/// 音源类型。`Local` 预留给未来的 server-local / client-local 扩展。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Local,
    Subsonic,
    Netease,
    Qq,
    Lx,
    Unknown,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Subsonic => "subsonic",
            Self::Netease => "netease",
            Self::Qq => "qq",
            Self::Lx => "lx",
            Self::Unknown => "unknown",
        }
    }
}

/// 音源能力声明。
///
/// 客户端应根据能力决定显示哪些入口；不要假设所有音源都支持同一组功能。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCapabilities {
    pub search: bool,
    pub stream: bool,
    pub lyrics: bool,
    pub playlists: bool,
    pub favorites: bool,
    pub recommendations: bool,
    pub scrobble: bool,
    pub login_qr: bool,
    pub browsable_library: bool,
    pub direct_playback: bool,
}

impl Default for SourceCapabilities {
    fn default() -> Self {
        Self {
            search: false,
            stream: false,
            lyrics: false,
            playlists: false,
            favorites: false,
            recommendations: false,
            scrobble: false,
            login_qr: false,
            browsable_library: false,
            direct_playback: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceStatus {
    pub configured: bool,
    pub authenticated: Option<bool>,
    pub online: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl SourceStatus {
    pub fn configured() -> Self {
        Self {
            configured: true,
            authenticated: None,
            online: None,
            message: None,
        }
    }

    pub fn online() -> Self {
        Self {
            configured: true,
            authenticated: None,
            online: Some(true),
            message: None,
        }
    }

    pub fn offline(message: impl Into<String>) -> Self {
        Self {
            configured: true,
            authenticated: None,
            online: Some(false),
            message: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceInfo {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    pub capabilities: SourceCapabilities,
    pub status: SourceStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackSummary {
    pub reference: TrackRef,
    pub source_id: String,
    pub source_kind: SourceKind,
    pub native_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u32>,
    #[serde(default)]
    pub is_vip: bool,
    /// 平台原始扩展字段。客户端不应依赖其具体结构。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub source_id: String,
    pub source_kind: SourceKind,
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub source_id: String,
    pub source_kind: SourceKind,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub source_id: String,
    pub source_kind: SourceKind,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchResult {
    pub tracks: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
    pub artists: Vec<ArtistSummary>,
    pub playlists: Vec<PlaylistSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchGroupStatus {
    Ok,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchGroup {
    pub source_id: String,
    pub source_kind: SourceKind,
    pub status: SearchGroupStatus,
    #[serde(default)]
    pub tracks: Vec<TrackSummary>,
    #[serde(default)]
    pub albums: Vec<AlbumSummary>,
    #[serde(default)]
    pub artists: Vec<ArtistSummary>,
    #[serde(default)]
    pub playlists: Vec<PlaylistSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<SourceError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub groups: Vec<SearchGroup>,
    /// 只要有一个音源失败/超时，就为 true；客户端仍应展示成功分组。
    pub partial: bool,
}

/// 客户端在解析播放时携带的曲目元数据。
///
/// 在线源本身通常只需要 native id；LX fallback 需要标题/歌手/专辑/时长/
/// 平台扩展字段来构造 `LxMusicInfo`。客户端应把搜索结果里的这些字段传回。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// 平台原始扩展字段，例如网易云/QQ 的 songId、strMediaMid 等。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LyricDocument {
    /// 原始歌词文本，可能是 LRC 或纯文本。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plain: Option<String>,
    /// 逐行同步歌词（如果适配器能提供结构化数据）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synced: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub romanization: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}
