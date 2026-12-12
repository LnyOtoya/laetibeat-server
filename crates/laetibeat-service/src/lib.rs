//! 用例层：音源注册表、聚合搜索、播放解析、流 token。

pub mod cover;
pub mod lyrics;
pub mod playback;
pub mod registry;

pub use cover::CoverService;
pub use lyrics::LyricsService;
pub use playback::{PlaybackService, StreamTarget, StreamTokenStore};
pub use registry::SourceRegistry;
