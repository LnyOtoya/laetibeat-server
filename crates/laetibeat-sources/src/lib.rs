//! 远程音源适配器。
//!
//! 当前包含：
//! - `subsonic`：Navidrome / OpenSubsonic 客户端
//! - `online`：通过 Laetibeat host 访问网易云 / QQ
//! - `lx`：洛雪音源宿主占位，后续接入
//!
//! `local` 不在本服务范围内；本地歌曲由客户端自行实现。

pub mod lx;
pub mod online;
pub mod qq;
pub mod subsonic;

pub use lx::{LxScriptInfo, LxSearchResponse, LxSource};
pub use online::{NeteaseSource, OnlineSource};
pub use qq::QqSource;
pub use subsonic::SubsonicSource;
