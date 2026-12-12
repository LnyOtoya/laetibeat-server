//! QQ 音乐适配器占位。
//!
//! 现状：
//! - 已有的 `laetibeat_qq_host` 覆盖搜索、播放 URL、歌词、扫码登录、歌单读取、
//!   推荐和榜单。
//! - 收藏、首页 feed、最近播放、scrobble 等尚未补全。
//!
//! 因此这里先把 QQ 接入点保留为 `OnlineSource` 的类型别名，等 host 能力补齐后
//! 再替换成独立的 `QqSource` 实现，而不需要改 service / HTTP 层。

pub type QqSource = crate::online::OnlineSource;

pub const PLATFORM: &str = "qq";
