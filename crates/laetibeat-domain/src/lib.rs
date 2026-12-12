//! Laetibeat Server 的纯领域类型。
//!
//! 这里不包含任何网络、文件、数据库或平台协议逻辑。所有音源适配器都把
//! 平台响应映射成这些类型，HTTP 层再把它们序列化给客户端。

pub mod error;
pub mod ids;
pub mod model;
pub mod playback;
pub mod source;

pub use error::{ErrorCode, SourceError};
pub use ids::{decode_pair, encode_pair, IdError, TrackRef};
pub use model::{
    AlbumSummary, ArtistSummary, LyricDocument, PlaylistSummary, SearchGroup, SearchGroupStatus,
    SearchResponse, SearchResult, SourceCapabilities, SourceInfo, SourceKind, SourceStatus,
    TrackMetadata, TrackSummary,
};
pub use playback::{
    Delivery, DeliveryMode, DirectPlayback, PlaybackOrigin, PlaybackPlan, ProxyPlayback,
    ResolutionStep, ResolvedAudio,
};
pub use source::MusicSource;
