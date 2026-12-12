use std::collections::HashMap;
use std::sync::Arc;

use laetibeat_service::{PlaybackService, SourceRegistry};
use laetibeat_sources::LxSource;

use crate::{auth::Auth, config::AppConfig, host::HostManager};

#[derive(Clone)]
pub struct AppState {
    pub registry: Arc<SourceRegistry>,
    pub playback: Arc<PlaybackService>,
    pub auth: Auth,
    pub config: Arc<AppConfig>,
    pub http: reqwest::Client,
    pub hosts: HostManager,
    pub lx_sources: Arc<HashMap<String, Arc<LxSource>>>,
}
