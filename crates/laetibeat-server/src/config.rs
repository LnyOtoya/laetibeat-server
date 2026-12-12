use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use laetibeat_domain::{MusicSource, SourceKind};
use laetibeat_remote::{SubsonicAuthMode, SubsonicConfig};
use laetibeat_sources::{LxSource, OnlineSource, SubsonicSource};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub sources: Vec<SourceConfig>,
}

impl AppConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config file {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("cannot parse {}", path.display()))
    }

    pub fn build_sources(&self) -> anyhow::Result<Vec<Arc<dyn MusicSource>>> {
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
                } => {
                    let token = resolve_optional_secret(token, token_env);
                    sources.push(Arc::new(OnlineSource::new(
                        id.clone(),
                        display_name(name, id),
                        SourceKind::Netease,
                        base_url.clone(),
                        token,
                    )));
                }
                SourceConfig::Qq {
                    id,
                    name,
                    base_url,
                    token,
                    token_env,
                } => {
                    let token = resolve_optional_secret(token, token_env);
                    sources.push(Arc::new(OnlineSource::new(
                        id.clone(),
                        display_name(name, id),
                        SourceKind::Qq,
                        base_url.clone(),
                        token,
                    )));
                }
                SourceConfig::Lx { id, name, .. } => {
                    sources.push(Arc::new(LxSource::new(id.clone(), display_name(name, id))));
                }
            }
        }

        Ok(sources)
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
        base_url: String,
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        token_env: Option<String>,
    },
    Qq {
        id: String,
        #[serde(default)]
        name: Option<String>,
        base_url: String,
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        token_env: Option<String>,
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
            base_url: "http://127.0.0.1:1".to_string(),
            token: None,
            token_env: None,
        }
    }

    fn config_with(sources: Vec<SourceConfig>) -> AppConfig {
        AppConfig {
            server: ServerConfig::default(),
            sources,
        }
    }

    #[test]
    fn rejects_duplicate_source_ids() {
        let config = config_with(vec![netease("same"), netease("same")]);
        assert!(config.build_sources().is_err());
    }

    #[test]
    fn rejects_empty_source_id() {
        let config = config_with(vec![netease("   ")]);
        assert!(config.build_sources().is_err());
    }

    #[test]
    fn rejects_nul_in_source_id() {
        let config = config_with(vec![netease("bad\0id")]);
        assert!(config.build_sources().is_err());
    }

    #[test]
    fn accepts_unique_source_ids() {
        let config = config_with(vec![netease("a"), netease("b")]);
        assert_eq!(config.build_sources().unwrap().len(), 2);
    }
}
