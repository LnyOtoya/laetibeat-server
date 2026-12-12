mod auth;
mod config;
mod error;
mod host;
mod routes;
mod state;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use laetibeat_service::{PlaybackService, SourceRegistry, StreamTokenStore};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use crate::auth::Auth;
use crate::config::AppConfig;
use crate::state::AppState;

#[derive(Debug, Parser)]
#[command(
    name = "laetibeat-server",
    about = "Remote-first Laetibeat music service"
)]
struct Args {
    /// TOML 配置文件路径。
    #[arg(long, default_value = "config.toml")]
    config: PathBuf,

    /// embedded | nas。第一版主要用 embedded。
    #[arg(long)]
    profile: Option<String>,

    /// 覆盖监听地址，例如 127.0.0.1:8080。
    #[arg(long)]
    listen: Option<String>,

    /// 覆盖客户端 Bearer token。
    #[arg(long)]
    token: Option<String>,

    /// 覆盖数据目录（当前用于日志/后续缓存）。
    #[arg(long = "data-dir")]
    data_dir: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "laetibeat_server=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let args = Args::parse();
    let mut config = AppConfig::load(&args.config)?;

    if let Some(profile) = args.profile {
        config.server.profile = profile;
    }
    if let Some(listen) = args.listen {
        config.server.listen = listen;
    }
    if let Some(token) = args.token {
        config.server.token = Some(token);
    }
    if let Some(data_dir) = args.data_dir {
        config.server.data_dir = data_dir;
    }

    std::fs::create_dir_all(&config.server.data_dir)
        .with_context(|| format!("cannot create data dir {}", config.server.data_dir))?;

    let token = resolve_token(&config)?;
    let http = reqwest::Client::builder()
        .user_agent("Laetibeat/0.1")
        .build()
        .context("cannot build HTTP client")?;

    let built = config.build_sources(&http).await?;
    let hosts = built.hosts.clone();
    let lx_sources = Arc::new(built.lx_sources);
    tracing::info!(
        profile = %config.server.profile,
        data_dir = %config.server.data_dir,
        sources = built.sources.len(),
        managed_hosts = hosts.len(),
        "starting laetibeat-server"
    );

    let registry = Arc::new(SourceRegistry::new(built.sources));
    let playback = Arc::new(PlaybackService::new(
        StreamTokenStore::new(),
        config.server.default_quality.clone(),
    ));

    let state = AppState {
        registry,
        playback,
        auth: Auth::new(token.clone()),
        config: Arc::new(config.clone()),
        http,
        hosts: hosts.clone(),
        lx_sources,
    };
    let app = routes::router(state);

    let addr: SocketAddr = config
        .server
        .listen
        .parse()
        .with_context(|| format!("invalid listen address {}", config.server.listen))?;
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("cannot bind {addr}"))?;
    let local = listener.local_addr()?;

    // 客户端（Embedded profile）通过这两行拿到地址和 token。
    println!("LAETIBEAT_SERVER_LISTEN={local}");
    if let Some(token) = &token {
        println!("LAETIBEAT_SERVER_TOKEN={token}");
    }

    spawn_parent_watchdog();

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("server failed")?;

    hosts.shutdown().await;

    Ok(())
}

fn resolve_token(config: &AppConfig) -> anyhow::Result<Option<String>> {
    if let Ok(value) = std::env::var("LAETIBEAT_SERVER_TOKEN") {
        let value = value.trim().to_string();
        if !value.is_empty() {
            return Ok(Some(value));
        }
    }

    if let Some(value) = config
        .server
        .token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok(Some(value.to_string()));
    }

    if config.server.profile == "embedded" {
        return Ok(Some(uuid::Uuid::new_v4().simple().to_string()));
    }

    anyhow::bail!(
        "NAS profile requires a token; set server.token, LAETIBEAT_SERVER_TOKEN, or --token"
    )
}

fn spawn_parent_watchdog() {
    let Ok(raw) = std::env::var("LAETIBEAT_SERVER_PARENT_PID") else {
        return;
    };
    let Ok(pid) = raw.parse::<u32>() else {
        tracing::warn!(value = %raw, "invalid LAETIBEAT_SERVER_PARENT_PID");
        return;
    };
    if !std::path::Path::new("/proc").exists() {
        tracing::warn!("parent watchdog is only supported on /proc systems");
        return;
    }

    tokio::spawn(async move {
        let path = format!("/proc/{pid}");
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if !std::path::Path::new(&path).exists() {
                tracing::info!(parent_pid = pid, "parent process exited; shutting down");
                std::process::exit(0);
            }
        }
    });
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!(%error, "failed to listen for ctrl-c");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(%error, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
