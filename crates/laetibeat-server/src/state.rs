use std::sync::Arc;

use laetibeat_service::{PlaybackService, SourceRegistry};

use crate::{auth::Auth, config::AppConfig};

#[derive(Clone)]
pub struct AppState {
    pub registry: Arc<SourceRegistry>,
    pub playback: Arc<PlaybackService>,
    pub auth: Auth,
    pub config: Arc<AppConfig>,
    pub http: reqwest::Client,
}
