use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::TrackRef;

/// 客户端请求的播放投递偏好。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    #[default]
    Auto,
    Direct,
    Proxy,
}

/// 服务端最终选择的投递方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    Direct,
    Proxy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackOrigin {
    #[default]
    Native,
    LxFallback,
    Cache,
}

/// 直连播放信息。客户端需要自行处理 headers、HTTPS 升级和 URL 过期。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectPlayback {
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    pub seekable: bool,
    /// 上游是 HTTP 或需要 HTTP -> HTTPS 时，客户端应经过本机代理。
    pub enforce_https: bool,
    /// 客户端需要运行本地代理/设置 headers 才能直连。
    pub requires_local_proxy: bool,
}

/// 服务端代理播放信息。`url` 是相对于 Laetibeat Server 的路径。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyPlayback {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolutionStep {
    /// native / native_preview / lx_fallback
    pub stage: String,
    pub source_id: String,
    pub elapsed_ms: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackPlan {
    pub track_ref: TrackRef,
    /// 服务端建议优先尝试的方式。
    pub preferred: DeliveryMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct: Option<DirectPlayback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxyPlayback>,
    /// 按顺序尝试；direct 失败后应回退到 proxy。
    pub fallback: Vec<DeliveryMode>,
    pub origin: PlaybackOrigin,
    pub is_preview: bool,
    pub scrobble_eligible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    pub seekable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolution_trace: Vec<ResolutionStep>,
}

/// 音源适配器解析出的原始播放信息，尚未加入服务端 proxy。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResolvedAudio {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u32>,
    pub is_preview: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// 适配器判断该 URL 是否适合客户端直连。
    pub direct_safe: bool,
    /// 直连时是否必须把 HTTP 升级为 HTTPS。
    ///
    /// 在线平台通常需要；局域网 HTTP Navidrome 不能升级，否则直连会失败。
    #[serde(default)]
    pub enforce_https: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    pub seekable: bool,
    pub origin: PlaybackOrigin,
    pub scrobble_eligible: bool,
}
