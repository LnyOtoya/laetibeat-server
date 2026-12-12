use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use laetibeat_domain::{MusicSource, SourceKind};
use laetibeat_remote::{SubsonicAuthMode, SubsonicConfig};
use laetibeat_sources::{LxSource, OnlineSource, SubsonicSource};
use serde::Deserialize;

use crate::host::{start_managed_host, HostManager};

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub sources: Vec<SourceConfig>,
}

pub struct BuiltSources {
    pub sources: Vec<Arc<dyn MusicSource>>,
    pub hosts: HostManager,
    pub lx_sources: HashMap<String, Arc<LxSource>>,
}

impl AppConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config file {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("cannot parse {}", path.display()))
    }

    pub async fn build_sources(&self, http: &reqwest::Client) -> anyhow::Result<BuiltSources> {
        let mut seen = HashSet::new();
        for source in &self.sources {
            let id = source.id();
            if id.trim().is_empty() {
                anyhow::bail!("source id cannot be empty");
            }
            if id.contains('\0') {
                anyhow::bail!("source id cannot contain NUL: {id:?}");
            }
            if !seen.insert(id.to_string()) {
                anyhow::bail!("duplicate source id: {id}");
            }
        }

        let mut sources: Vec<Arc<dyn MusicSource>> = Vec::new();
        let mut lx_sources: HashMap<String, Arc<LxSource>> = HashMap::new();
        let hosts = HostManager::new();

        for source in &self.sources {
            match source {
                SourceConfig::Subsonic {
                    id,
                    name,
                    base_url,
                    auth,
                    username,
                    secret,
                    secret_env,
                } => {
                    let secret = match resolve_secret(secret, secret_env) {
                        Ok(secret) => secret,
                        Err(error) => {
                            tracing::warn!(source = %id, %error, "skipping subsonic source");
                            continue;
                        }
                    };
                    let config = SubsonicConfig {
                        source_id: id.clone(),
                        base_url: base_url.clone(),
                        auth_mode: match auth {
                            SubsonicAuth::ApiKey => SubsonicAuthMode::ApiKey,
                            SubsonicAuth::Token => SubsonicAuthMode::Token,
                        },
                        username: username.clone(),
                        secret,
                        client_name: Some("Laetibeat Server".to_string()),
                    };
                    match SubsonicSource::new(id.clone(), display_name(name, id), config) {
                        Ok(source) => sources.push(Arc::new(source)),
                        Err(error) => {
                            tracing::warn!(source = %id, %error, "failed to initialize subsonic source");
                        }
                    }
                }
                SourceConfig::Netease {
                    id,
                    name,
                    base_url,
                    token,
                    token_env,
                    binary,
                    data_dir,
                    lx_fallback,
                } => {
                    if let Some(binary) = binary {
                        let data_dir = data_dir
                            .clone()
                            .unwrap_or_else(|| format!("{}/hosts/{id}", self.server.data_dir));
                        match start_managed_host(
                            id,
                            Path::new(binary),
                            Path::new(&data_dir),
                            "LAETIBEAT_NETEASE_ADDR",
                            "LAETIBEAT_NETEASE_TOKEN",
                            "LAETIBEAT_NETEASE_DATA_DIR",
                            http,
                        )
                        .await
                        {
                            Ok(host) => {
                                let base_url = host.base_url.clone();
                                let token = host.token.clone();
                                hosts.adopt(host);
                                tracing::info!(source = %id, %base_url, "managed NetEase host attached");
                                sources.push(Arc::new(OnlineSource::new(
                                    id.clone(),
                                    display_name(name, id),
                                    SourceKind::Netease,
                                    base_url,
                                    Some(token),
                                    *lx_fallback,
                                )));
                            }
                            Err(error) => {
                                tracing::warn!(
                                    source = %id,
                                    %error,
                                    "failed to start managed NetEase host"
                                );
                            }
                        }
                    } else if let Some(base_url) =
                        base_url.as_deref().filter(|value| !value.trim().is_empty())
                    {
                        let token = resolve_optional_secret(token, token_env);
                        sources.push(Arc::new(OnlineSource::new(
                            id.clone(),
                            display_name(name, id),
                            SourceKind::Netease,
                            base_url,
                            token,
                            *lx_fallback,
                        )));
                    } else {
                        tracing::warn!(
                            source = %id,
                            "NetEase source needs binary (managed) or base_url (external)"
                        );
                    }
                }
                SourceConfig::Qq {
                    id,
                    name,
                    base_url,
                    token,
                    token_env,
                    binary,
                    data_dir,
                    lx_fallback,
                } => {
                    if let Some(binary) = binary {
                        let data_dir = data_dir
                            .clone()
                            .unwrap_or_else(|| format!("{}/hosts/{id}", self.server.data_dir));
                        match start_managed_host(
                            id,
                            Path::new(binary),
                            Path::new(&data_dir),
                            "LAETIBEAT_QQ_ADDR",
                            "LAETIBEAT_QQ_TOKEN",
                            "LAETIBEAT_QQ_DATA_DIR",
                            http,
                        )
                        .await
                        {
                            Ok(host) => {
                                let base_url = host.base_url.clone();
                                let token = host.token.clone();
                                hosts.adopt(host);
                                tracing::info!(source = %id, %base_url, "managed QQ host attached");
                                sources.push(Arc::new(OnlineSource::new(
                                    id.clone(),
                                    display_name(name, id),
                                    SourceKind::Qq,
                                    base_url,
                                    Some(token),
                                    *lx_fallback,
                                )));
                            }
                            Err(error) => {
                                tracing::warn!(
                                    source = %id,
                                    %error,
                                    "failed to start managed QQ host"
                                );
                            }
                        }
                    } else if let Some(base_url) =
                        base_url.as_deref().filter(|value| !value.trim().is_empty())
                    {
                        let token = resolve_optional_secret(token, token_env);
                        sources.push(Arc::new(OnlineSource::new(
                            id.clone(),
                            display_name(name, id),
                            SourceKind::Qq,
                            base_url,
                            token,
                            *lx_fallback,
                        )));
                    } else {
                        tracing::warn!(
                            source = %id,
                            "QQ source needs binary (managed) or base_url (external)"
                        );
                    }
                }
                SourceConfig::Lx { id, name, data_dir } => {
                    let root = data_dir
                        .clone()
                        .unwrap_or_else(|| format!("{}/lx", self.server.data_dir));
                    match LxSource::new(id.clone(), display_name(name, id), &root) {
                        Ok(lx) => {
                            let lx = Arc::new(lx);
                            lx_sources.insert(id.clone(), Arc::clone(&lx));
                            sources.push(lx);
                        }
                        Err(error) => {
                            tracing::warn!(source = %id, %error, "failed to initialize LX source");
                        }
                    }
                }
            }
        }

        Ok(BuiltSources {
            sources,
            hosts,
            lx_sources,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_profile")]
    pub profile: String,
    #[serde(default = "default_listen")]
    pub listen: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default = "default_data_dir")]
    pub data_dir: String,
    #[serde(default = "default_quality")]
    pub default_quality: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            profile: default_profile(),
            listen: default_listen(),
            token: None,
            data_dir: default_data_dir(),
            default_quality: default_quality(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceConfig {
    Subsonic {
        id: String,
        #[serde(default)]
        name: Option<String>,
        base_url: String,
        #[serde(default)]
        auth: SubsonicAuth,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        secret: Option<String>,
        #[serde(default)]
        secret_env: Option<String>,
    },
    Netease {
        id: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        token_env: Option<String>,
        /// managed 模式：server 拉起的 host 二进制。
        #[serde(default)]
        binary: Option<String>,
        /// managed 模式的数据目录；默认 `{server.data_dir}/hosts/{id}`。
        #[serde(default)]
        data_dir: Option<String>,
        /// 原生失败/试听时是否尝试 LX 同平台 fallback。
        #[serde(default = "default_lx_fallback")]
        lx_fallback: bool,
    },
    Qq {
        id: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        token_env: Option<String>,
        #[serde(default)]
        binary: Option<String>,
        #[serde(default)]
        data_dir: Option<String>,
        #[serde(default = "default_lx_fallback")]
        lx_fallback: bool,
    },
    Lx {
        id: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        #[allow(dead_code)]
        data_dir: Option<String>,
    },
}

impl SourceConfig {
    pub fn id(&self) -> &str {
        match self {
            Self::Subsonic { id, .. }
            | Self::Netease { id, .. }
            | Self::Qq { id, .. }
            | Self::Lx { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubsonicAuth {
    #[default]
    ApiKey,
    Token,
}

fn default_profile() -> String {
    "embedded".to_string()
}

fn default_listen() -> String {
    "127.0.0.1:0".to_string()
}

fn default_data_dir() -> String {
    "./data".to_string()
}

fn default_quality() -> String {
    "320k".to_string()
}

fn default_lx_fallback() -> bool {
    true
}

fn display_name(name: &Option<String>, id: &str) -> String {
    name.clone().unwrap_or_else(|| id.to_string())
}

fn resolve_secret(secret: &Option<String>, secret_env: &Option<String>) -> anyhow::Result<String> {
    if let Some(env_name) = secret_env {
        let value = std::env::var(env_name).with_context(|| format!("missing env {env_name}"))?;
        if !value.trim().is_empty() {
            return Ok(value);
        }
    }
    if let Some(value) = secret {
        if !value.trim().is_empty() {
            return Ok(value.clone());
        }
    }
    anyhow::bail!("source secret is not configured; set secret or secret_env")
}

fn resolve_optional_secret(secret: &Option<String>, secret_env: &Option<String>) -> Option<String> {
    if let Some(env_name) = secret_env {
        if let Ok(value) = std::env::var(env_name) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    secret.clone().filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn netease(id: &str) -> SourceConfig {
        SourceConfig::Netease {
            id: id.to_string(),
            name: None,
            base_url: Some("http://127.0.0.1:1".to_string()),
            token: None,
            token_env: None,
            binary: None,
            data_dir: None,
            lx_fallback: true,
        }
    }

    fn config_with(sources: Vec<SourceConfig>) -> AppConfig {
        AppConfig {
            server: ServerConfig::default(),
            sources,
        }
    }

    #[tokio::test]
    async fn rejects_duplicate_source_ids() {
        let config = config_with(vec![netease("same"), netease("same")]);
        assert!(config.build_sources(&reqwest::Client::new()).await.is_err());
    }

    #[tokio::test]
    async fn rejects_empty_source_id() {
        let config = config_with(vec![netease("   ")]);
        assert!(config.build_sources(&reqwest::Client::new()).await.is_err());
    }

    #[tokio::test]
    async fn rejects_nul_in_source_id() {
        let config = config_with(vec![netease("bad\0id")]);
        assert!(config.build_sources(&reqwest::Client::new()).await.is_err());
    }

    #[tokio::test]
    async fn accepts_unique_source_ids() {
        let config = config_with(vec![netease("a"), netease("b")]);
        let built = config.build_sources(&reqwest::Client::new()).await.unwrap();
        assert_eq!(built.sources.len(), 2);
        assert_eq!(built.hosts.len(), 0);
    }

    #[tokio::test]
    async fn skips_missing_managed_host_binary() {
        let config = config_with(vec![SourceConfig::Netease {
            id: "managed".to_string(),
            name: None,
            base_url: None,
            token: None,
            token_env: None,
            binary: Some("/definitely/missing/laetibeat_netease_host".to_string()),
            data_dir: Some("/tmp/laetibeat-test-managed-host".to_string()),
            lx_fallback: true,
        }]);

        let built = config.build_sources(&reqwest::Client::new()).await.unwrap();
        assert!(built.sources.is_empty());
        assert_eq!(built.hosts.len(), 0);
    }
}
