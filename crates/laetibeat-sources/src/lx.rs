use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use async_trait::async_trait;
use laetibeat_domain::{
    LyricDocument, MusicSource, PlaybackOrigin, ResolvedAudio, SearchResult, SourceCapabilities,
    SourceError, SourceKind, SourceStatus, TrackMetadata, TrackRef, TrackSummary,
};
use laetibeat_lx::{LxMusicInfo, LxSourceEntry, LxSourceManager, LxSourceStatus};
use serde::Serialize;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(25);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(15);
const COMMAND_QUEUE: usize = 32;

/// LX 内置平台搜索响应。
#[derive(Debug, Clone, Serialize)]
pub struct LxSearchResponse {
    pub tracks: Vec<TrackSummary>,
    pub total: u64,
    pub page: u32,
    pub limit: u32,
    pub has_more: bool,
}

/// 暴露给 HTTP 面板/API 的 LX 脚本信息。
#[derive(Debug, Clone, Serialize)]
pub struct LxScriptInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub enabled: bool,
    pub active: bool,
    pub priority: i32,
    pub status: String,
    pub platforms: Vec<String>,
}

enum LxCommand {
    Resolve {
        platform: String,
        info: LxMusicInfo,
        quality: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    List {
        reply: oneshot::Sender<Result<Vec<LxScriptInfo>, String>>,
    },
    Import {
        script: String,
        reply: oneshot::Sender<Result<LxScriptInfo, String>>,
    },
    Update {
        id: String,
        enabled: Option<bool>,
        active: Option<bool>,
        priority: Option<i32>,
        reply: oneshot::Sender<Result<LxScriptInfo, String>>,
    },
    Remove {
        id: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    Lyric {
        platform: String,
        info: LxMusicInfo,
        reply: oneshot::Sender<Result<serde_json::Value, String>>,
    },
    Pic {
        platform: String,
        info: LxMusicInfo,
        reply: oneshot::Sender<Result<serde_json::Value, String>>,
    },
}

/// 洛雪音源宿主。
///
/// QuickJS runtime 不是 `Send`，所以 `LxSourceManager` 被固定在专用线程里；
/// 对外只暴露一个命令 channel。这样不会阻塞 tokio worker，也不会把
/// `!Send` 的 QuickJS 对象带进 async trait。
#[derive(Clone)]
pub struct LxSource {
    id: String,
    name: String,
    tx: tokio_mpsc::Sender<LxCommand>,
}

impl LxSource {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        root: impl Into<PathBuf>,
    ) -> Result<Self, SourceError> {
        let id = id.into();
        let name = name.into();
        let root = root.into();

        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
        let (tx, rx) = tokio_mpsc::channel(COMMAND_QUEUE);
        let thread_name = format!("laetibeat-lx-{id}");

        std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || lx_worker(root, rx, init_tx))
            .map_err(|error| {
                SourceError::internal(format!("cannot spawn LX worker: {error}"))
                    .with_source(id.clone())
            })?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self { id, name, tx }),
            Ok(Err(error)) => Err(SourceError::unavailable(format!(
                "cannot open LX source store: {error}"
            ))
            .with_source(id)),
            Err(_) => {
                Err(SourceError::internal("LX worker exited during initialization").with_source(id))
            }
        }
    }

    fn send_command(&self, command: LxCommand) -> Result<(), SourceError> {
        self.tx.try_send(command).map_err(|error| match error {
            TrySendError::Full(_) => {
                SourceError::unavailable("LX worker queue is full").with_source(self.id.clone())
            }
            TrySendError::Closed(_) => {
                SourceError::unavailable("LX worker has stopped").with_source(self.id.clone())
            }
        })
    }

    async fn request_control<T: Send>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, String>>) -> LxCommand,
    ) -> Result<T, SourceError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_command(build(reply_tx))?;

        let result = tokio::time::timeout(CONTROL_TIMEOUT, reply_rx)
            .await
            .map_err(|_| {
                SourceError::unavailable("LX control request timed out")
                    .with_source(self.id.clone())
            })?
            .map_err(|_| {
                SourceError::internal("LX worker dropped reply").with_source(self.id.clone())
            })?;

        result.map_err(|error| SourceError::upstream(error).with_source(self.id.clone()))
    }

    pub async fn list_scripts(&self) -> Result<Vec<LxScriptInfo>, SourceError> {
        self.request_control(|reply| LxCommand::List { reply })
            .await
    }

    pub async fn import_script(&self, script: String) -> Result<LxScriptInfo, SourceError> {
        self.request_control(|reply| LxCommand::Import { script, reply })
            .await
    }

    pub async fn update_script(
        &self,
        id: &str,
        enabled: Option<bool>,
        active: Option<bool>,
        priority: Option<i32>,
    ) -> Result<LxScriptInfo, SourceError> {
        self.request_control(|reply| LxCommand::Update {
            id: id.to_string(),
            enabled,
            active,
            priority,
            reply,
        })
        .await
    }

    pub async fn remove_script(&self, id: &str) -> Result<bool, SourceError> {
        self.request_control(|reply| LxCommand::Remove {
            id: id.to_string(),
            reply,
        })
        .await
    }

    pub async fn resolve_lyric_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
    ) -> Result<LyricDocument, SourceError> {
        let info = music_info(platform, native_id, metadata);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_command(LxCommand::Lyric {
            platform: platform.to_string(),
            info,
            reply: reply_tx,
        })?;

        let value = tokio::time::timeout(CONTROL_TIMEOUT, reply_rx)
            .await
            .map_err(|_| {
                SourceError::unavailable("LX lyric request timed out").with_source(self.id.clone())
            })?
            .map_err(|_| {
                SourceError::internal("LX worker dropped lyric reply").with_source(self.id.clone())
            })?
            .map_err(|error| SourceError::upstream(error).with_source(self.id.clone()))?;

        lyric_document_from_value(value, platform, &self.id)
    }

    pub async fn resolve_pic_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
    ) -> Result<Option<String>, SourceError> {
        let info = music_info(platform, native_id, metadata);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_command(LxCommand::Pic {
            platform: platform.to_string(),
            info,
            reply: reply_tx,
        })?;

        let value = tokio::time::timeout(CONTROL_TIMEOUT, reply_rx)
            .await
            .map_err(|_| {
                SourceError::unavailable("LX pic request timed out").with_source(self.id.clone())
            })?
            .map_err(|_| {
                SourceError::internal("LX worker dropped pic reply").with_source(self.id.clone())
            })?
            .map_err(|error| SourceError::upstream(error).with_source(self.id.clone()))?;

        Ok(pic_url_from_value(value))
    }

    async fn resolve_for_platform(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
        quality: Option<&str>,
        origin: PlaybackOrigin,
    ) -> Result<ResolvedAudio, SourceError> {
        let info = music_info(platform, native_id, metadata);
        let mut last_error = String::new();

        for quality in quality_ladder(quality) {
            let (reply_tx, reply_rx) = oneshot::channel();
            let command = LxCommand::Resolve {
                platform: platform.to_string(),
                info: info.clone(),
                quality: quality.clone(),
                reply: reply_tx,
            };
            self.send_command(command)?;

            match tokio::time::timeout(RESOLVE_TIMEOUT, reply_rx).await {
                Ok(Ok(Ok(url))) => {
                    return Ok(ResolvedAudio {
                        url: url.clone(),
                        quality: Some(quality),
                        container: container_from_url(&url),
                        bitrate: None,
                        is_preview: false,
                        headers: BTreeMap::new(),
                        direct_safe: true,
                        enforce_https: false,
                        expires_at_ms: None,
                        seekable: true,
                        origin,
                        scrobble_eligible: false,
                    });
                }
                Ok(Ok(Err(error))) => {
                    last_error = error;
                }
                Ok(Err(_)) => {
                    last_error = "LX worker dropped reply".to_string();
                }
                Err(_) => {
                    last_error = format!("LX resolve timed out at quality {quality}");
                }
            }
        }

        Err(
            SourceError::playback_unavailable(format!("LX fallback failed: {last_error}"))
                .with_source(self.id.clone()),
        )
    }

    pub async fn search_platform(
        &self,
        platform: &str,
        query: &str,
        page: u32,
        limit: u32,
    ) -> Result<LxSearchResponse, SourceError> {
        if !laetibeat_lx::SUPPORTED_PLATFORMS.contains(&platform) {
            return Err(SourceError::invalid_request(format!(
                "unsupported LX platform: {platform}"
            )));
        }

        let platform = platform.to_string();
        let query = query.to_string();
        let page = page.max(1);
        let limit = limit.clamp(1, 50);
        let result = tokio::task::spawn_blocking(move || {
            laetibeat_lx::search::search(&platform, &query, page, limit)
        })
        .await
        .map_err(|error| SourceError::internal(format!("LX search task failed: {error}")))?
        .map_err(|error| SourceError::upstream(error.to_string()).with_source(self.id.clone()))?;

        Ok(LxSearchResponse {
            tracks: result
                .tracks
                .into_iter()
                .map(|track| self.map_search_track(track))
                .collect(),
            total: result.total,
            page: result.page,
            limit: result.limit,
            has_more: result.has_more,
        })
    }

    fn map_search_track(&self, track: laetibeat_lx::LxSearchTrack) -> TrackSummary {
        let native_id = format!("{}:{}", track.source, track.id);
        let mut extra = serde_json::Map::new();
        extra.insert(
            "lxPlatform".to_string(),
            serde_json::Value::String(track.source.clone()),
        );
        for (key, value) in track.extra {
            extra.insert(key, value);
        }

        TrackSummary {
            reference: TrackRef::new(&self.id, &native_id),
            source_id: self.id.clone(),
            source_kind: SourceKind::Lx,
            native_id,
            title: track.name,
            artist: track.singer.join("/"),
            album: track.album,
            album_id: if track.album_id.trim().is_empty() {
                None
            } else {
                Some(track.album_id)
            },
            artist_id: None,
            cover_url: track.img,
            duration_ms: track.interval.max(0) as u64 * 1000,
            bitrate: None,
            is_vip: false,
            extra: Some(serde_json::Value::Object(extra)),
        }
    }
}

fn split_lx_native_id(native_id: &str) -> Result<(&str, &str), SourceError> {
    let (platform, id) = native_id
        .split_once(':')
        .ok_or_else(|| SourceError::invalid_request("LX native id must be platform:id"))?;
    if platform.trim().is_empty() || id.trim().is_empty() {
        return Err(SourceError::invalid_request(
            "LX native id has an empty component",
        ));
    }
    Ok((platform, id))
}

fn pic_url_from_value(value: serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(url) if !url.trim().is_empty() => Some(url),
        serde_json::Value::Object(object) => ["url", "pic", "img"]
            .iter()
            .find_map(|key| object.get(*key).and_then(|value| value.as_str()))
            .filter(|url| !url.trim().is_empty())
            .map(str::to_string),
        _ => None,
    }
}

fn lyric_document_from_value(
    value: serde_json::Value,
    platform: &str,
    source_id: &str,
) -> Result<LyricDocument, SourceError> {
    if let Some(text) = value.as_str() {
        if text.trim().is_empty() {
            return Err(
                SourceError::not_found("LX lyric is empty").with_source(source_id.to_string())
            );
        }
        return Ok(LyricDocument {
            plain: Some(text.to_string()),
            source: Some(format!("lx:{platform}")),
            ..Default::default()
        });
    }

    let Some(object) = value.as_object() else {
        return Err(
            SourceError::upstream("unexpected LX lyric shape").with_source(source_id.to_string())
        );
    };
    let plain = object
        .get("lyric")
        .or_else(|| object.get("lrc"))
        .or_else(|| object.get("text"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let translation = object
        .get("tlyric")
        .or_else(|| object.get("translation"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let romanization = object
        .get("rlyric")
        .or_else(|| object.get("romanization"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let synced = object.get("lxlyric").cloned();

    if plain.is_none() && translation.is_none() && romanization.is_none() && synced.is_none() {
        return Err(SourceError::not_found("LX lyric is empty").with_source(source_id.to_string()));
    }

    Ok(LyricDocument {
        plain,
        synced,
        translation,
        romanization,
        source: Some(format!("lx:{platform}")),
    })
}

fn lx_worker(
    root: PathBuf,
    mut rx: tokio_mpsc::Receiver<LxCommand>,
    init_tx: mpsc::Sender<Result<(), String>>,
) {
    let mut manager = match LxSourceManager::open(&root) {
        Ok(manager) => {
            let _ = init_tx.send(Ok(()));
            manager
        }
        Err(error) => {
            let _ = init_tx.send(Err(error.to_string()));
            return;
        }
    };

    while let Some(command) = rx.blocking_recv() {
        match command {
            LxCommand::Resolve {
                platform,
                info,
                quality,
                reply,
            } => {
                let result = manager
                    .resolve_music_url(&platform, &info, &quality)
                    .map_err(|error| error.to_string());
                let _ = reply.send(result);
            }
            LxCommand::List { reply } => {
                let scripts = manager.list().iter().map(script_info).collect();
                let _ = reply.send(Ok(scripts));
            }
            LxCommand::Import { script, reply } => {
                let result = import_script(&mut manager, &script);
                let _ = reply.send(result);
            }
            LxCommand::Update {
                id,
                enabled,
                active,
                priority,
                reply,
            } => {
                let result = update_script(&mut manager, &id, enabled, active, priority);
                let _ = reply.send(result);
            }
            LxCommand::Remove { id, reply } => {
                let result = manager.remove(&id).map_err(|error| error.to_string());
                let _ = reply.send(result);
            }
            LxCommand::Lyric {
                platform,
                info,
                reply,
            } => {
                let result = manager
                    .resolve_lyric(&platform, &info)
                    .map_err(|error| error.to_string());
                let _ = reply.send(result);
            }
            LxCommand::Pic {
                platform,
                info,
                reply,
            } => {
                let result = manager
                    .resolve_pic(&platform, &info)
                    .map_err(|error| error.to_string());
                let _ = reply.send(result);
            }
        }
    }
}

fn import_script(manager: &mut LxSourceManager, script: &str) -> Result<LxScriptInfo, String> {
    let record = manager
        .import_script(script)
        .map_err(|error| error.to_string())?;
    manager
        .get(&record.id)
        .map(|entry| script_info(&entry))
        .ok_or_else(|| "imported LX script not found".to_string())
}

fn update_script(
    manager: &mut LxSourceManager,
    id: &str,
    enabled: Option<bool>,
    active: Option<bool>,
    priority: Option<i32>,
) -> Result<LxScriptInfo, String> {
    if let Some(enabled) = enabled {
        manager
            .set_enabled(id, enabled)
            .map_err(|error| error.to_string())?;
    }
    if let Some(active) = active {
        manager
            .set_active(id, active)
            .map_err(|error| error.to_string())?;
    }
    if let Some(priority) = priority {
        manager
            .set_priority(id, priority)
            .map_err(|error| error.to_string())?;
    }

    manager
        .get(id)
        .map(|entry| script_info(&entry))
        .ok_or_else(|| "LX script not found".to_string())
}

fn script_info(entry: &LxSourceEntry) -> LxScriptInfo {
    let record = &entry.record;
    let status = match &entry.status {
        LxSourceStatus::Uninitialized => "uninitialized".to_string(),
        LxSourceStatus::Initializing => "initializing".to_string(),
        LxSourceStatus::Ready => "ready".to_string(),
        LxSourceStatus::Failed(error) => format!("failed: {error}"),
    };
    let platforms = entry
        .declaration
        .as_ref()
        .map(|declaration| declaration.sources.keys().cloned().collect())
        .unwrap_or_default();

    LxScriptInfo {
        id: record.id.clone(),
        name: record.manifest.name.clone(),
        version: record.manifest.version.clone(),
        author: record.manifest.author.clone(),
        description: record.manifest.description.clone(),
        enabled: record.enabled,
        active: record.active,
        priority: record.priority,
        status,
        platforms,
    }
}

fn music_info(platform: &str, native_id: &str, metadata: &TrackMetadata) -> LxMusicInfo {
    let extra = metadata
        .extra
        .as_ref()
        .and_then(|value| value.as_object())
        .map(|object| {
            object
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();

    LxMusicInfo {
        source: platform.to_string(),
        id: native_id.to_string(),
        name: metadata.title.clone(),
        singer: metadata.artist.clone(),
        album: metadata.album.clone(),
        album_id: metadata.album_id.clone().unwrap_or_default(),
        interval: (metadata.duration_ms / 1000) as i64,
        img: metadata.cover_url.clone(),
        extra,
    }
}

fn quality_ladder(quality: Option<&str>) -> Vec<String> {
    let mut qualities = Vec::new();
    if let Some(value) = quality {
        let value = value.trim();
        if !value.is_empty() && value != "auto" {
            qualities.push(value.to_string());
        }
    }
    for fallback in ["320k", "128k"] {
        if !qualities.iter().any(|value| value == fallback) {
            qualities.push(fallback.to_string());
        }
    }
    qualities
}

fn container_from_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let extension = path.rsplit('.').next()?;
    if (2..=5).contains(&extension.len())
        && extension.chars().all(|value| value.is_ascii_alphanumeric())
    {
        Some(extension.to_ascii_lowercase())
    } else {
        None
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
        SourceCapabilities {
            search: false,
            stream: true,
            lyrics: false,
            playlists: false,
            favorites: false,
            recommendations: false,
            scrobble: false,
            login_qr: false,
            browsable_library: false,
            direct_playback: true,
        }
    }

    async fn status(&self) -> SourceStatus {
        if self.tx.is_closed() {
            SourceStatus::offline("LX worker has stopped")
        } else {
            SourceStatus {
                configured: true,
                authenticated: None,
                online: Some(true),
                message: Some("LX worker ready".to_string()),
            }
        }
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

    async fn resolve_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
        quality: Option<&str>,
    ) -> Result<ResolvedAudio, SourceError> {
        self.resolve_for_platform(
            platform,
            native_id,
            metadata,
            quality,
            PlaybackOrigin::LxFallback,
        )
        .await
    }

    async fn resolve(
        &self,
        native_id: &str,
        quality: Option<&str>,
    ) -> Result<ResolvedAudio, SourceError> {
        let (platform, id) = split_lx_native_id(native_id)?;
        self.resolve_for_platform(
            platform,
            id,
            &TrackMetadata::default(),
            quality,
            PlaybackOrigin::Native,
        )
        .await
    }

    async fn resolve_with_metadata(
        &self,
        native_id: &str,
        quality: Option<&str>,
        metadata: Option<&TrackMetadata>,
    ) -> Result<ResolvedAudio, SourceError> {
        let (platform, id) = split_lx_native_id(native_id)?;
        let metadata = metadata.cloned().unwrap_or_default();
        self.resolve_for_platform(platform, id, &metadata, quality, PlaybackOrigin::Native)
            .await
    }

    async fn cover_url_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
    ) -> Result<Option<String>, SourceError> {
        self.resolve_pic_fallback(platform, native_id, metadata)
            .await
    }

    async fn lyrics(&self, _native_id: &str) -> Result<LyricDocument, SourceError> {
        Err(SourceError::not_implemented(
            "LX native lyrics are not implemented; use lyrics_fallback",
        ))
    }

    async fn lyrics_fallback(
        &self,
        platform: &str,
        native_id: &str,
        metadata: &TrackMetadata,
    ) -> Result<LyricDocument, SourceError> {
        self.resolve_lyric_fallback(platform, native_id, metadata)
            .await
    }

    async fn track(&self, _native_id: &str) -> Result<TrackSummary, SourceError> {
        Err(SourceError::not_implemented(
            "LX track detail is not implemented",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use laetibeat_lx::LxSourceStore;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const SCRIPT: &str = r#"/**
 * @name Server LX Test
 * @description Test source for LC fallback worker
 * @version 1.0.0
 * @author laetibeat
 */
const { EVENT_NAMES, on, send } = globalThis.lx;
on(EVENT_NAMES.request, ({ source, action }) => {
  if (source !== 'wy') return Promise.reject(new Error('unexpected source'));
  if (action === 'musicUrl') return Promise.resolve('https://example.com/lx-test.mp3');
  if (action === 'lyric') return Promise.resolve({ lyric: '[00:00]hello', tlyric: '[00:00]你好' });
  if (action === 'pic') return Promise.resolve('https://example.com/lx-test.jpg');
  return Promise.reject(new Error('unsupported'));
});
send(EVENT_NAMES.inited, {
  sources: {
    wy: { type: 'music', actions: ['musicUrl', 'lyric', 'pic'], qualitys: ['320k', '128k'] }
  }
});
"#;

    fn temp_root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "laetibeat_server_lx_{}_{}",
            std::process::id(),
            nonce
        ))
    }

    #[tokio::test]
    async fn resolves_with_lx_script() {
        let root = temp_root();
        let mut store = LxSourceStore::open(&root).unwrap();
        let record = store.import_script(SCRIPT).unwrap();
        store.set_enabled(&record.id, true).unwrap();
        store.set_active(&record.id, true).unwrap();
        drop(store);

        let source = LxSource::new("lx-test", "LX Test", &root).unwrap();
        let metadata = TrackMetadata {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration_ms: 180_000,
            ..Default::default()
        };

        let audio = source
            .resolve_fallback("wy", "123", &metadata, Some("320k"))
            .await
            .unwrap();
        assert_eq!(audio.url, "https://example.com/lx-test.mp3");
        assert_eq!(audio.origin, PlaybackOrigin::LxFallback);
        assert!(!audio.is_preview);
        assert!(!audio.scrobble_eligible);
        assert_eq!(audio.container.as_deref(), Some("mp3"));

        let lyrics = source
            .resolve_lyric_fallback("wy", "123", &metadata)
            .await
            .unwrap();
        assert_eq!(lyrics.plain.as_deref(), Some("[00:00]hello"));
        assert_eq!(lyrics.translation.as_deref(), Some("[00:00]你好"));

        let pic = source
            .resolve_pic_fallback("wy", "123", &metadata)
            .await
            .unwrap();
        assert_eq!(pic.as_deref(), Some("https://example.com/lx-test.jpg"));

        let native_audio = source
            .resolve_with_metadata("wy:123", Some("320k"), Some(&metadata))
            .await
            .unwrap();
        assert_eq!(native_audio.url, "https://example.com/lx-test.mp3");
        assert_eq!(native_audio.origin, PlaybackOrigin::Native);
        assert_eq!(split_lx_native_id("wy:123").unwrap(), ("wy", "123"));
        assert!(split_lx_native_id("missing-separator").is_err());

        let scripts = source.list_scripts().await.unwrap();
        assert_eq!(scripts.len(), 1);
        assert!(scripts[0].platforms.contains(&"wy".to_string()));
        assert_eq!(scripts[0].status, "ready");

        let removed = source.remove_script(&scripts[0].id).await.unwrap();
        assert!(removed);
        assert!(source.list_scripts().await.unwrap().is_empty());
    }
}
