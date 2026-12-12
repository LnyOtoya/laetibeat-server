use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use uuid::Uuid;

const LISTEN_PREFIX: &str = "LAETIBEAT_MUSICAPI_LISTEN=";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const HEALTH_ATTEMPTS: usize = 20;
const HEALTH_INTERVAL: Duration = Duration::from_millis(150);

/// 由 Laetibeat Server 拉起的 host 子进程。
pub struct ManagedHost {
    pub label: String,
    pub child: Child,
    pub base_url: String,
    pub token: String,
}

/// 管理所有 managed host，保证 server 退出时回收。
#[derive(Clone, Default)]
pub struct HostManager {
    inner: Arc<Mutex<Vec<ManagedHost>>>,
}

impl HostManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn adopt(&self, host: ManagedHost) {
        let mut guard = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        guard.push(host);
    }

    pub fn len(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        guard.len()
    }

    /// 停止所有 host。`Child` 设置了 `kill_on_drop`，这里尽量先 kill 再 wait 回收。
    pub async fn shutdown(&self) {
        let hosts = {
            let mut guard = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            std::mem::take(&mut *guard)
        };

        for mut host in hosts {
            tracing::info!(
                label = %host.label,
                pid = ?host.child.id(),
                "stopping managed host"
            );
            let _ = host.child.start_kill();
            let _ = host.child.wait().await;
        }
    }
}

/// 启动一个 host 子进程，读取 listen 行，等待健康检查通过。
#[allow(clippy::too_many_arguments)]
pub async fn start_managed_host(
    label: &str,
    binary: &Path,
    data_dir: &Path,
    addr_env: &'static str,
    token_env: &'static str,
    data_env: &'static str,
    http: &reqwest::Client,
) -> anyhow::Result<ManagedHost> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("cannot create host data dir {}", data_dir.display()))?;

    let token = Uuid::new_v4().simple().to_string();
    let mut command = Command::new(binary);
    command
        .env(addr_env, "127.0.0.1:0")
        .env(token_env, &token)
        .env(data_env, data_dir.as_os_str())
        .env(
            "LAETIBEAT_MUSICAPI_PARENT_PID",
            std::process::id().to_string(),
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);

    let mut child = command
        .spawn()
        .with_context(|| format!("cannot spawn managed host {}", binary.display()))?;

    let stdout = child
        .stdout
        .take()
        .context("managed host stdout is not piped")?;
    let mut lines = BufReader::new(stdout).lines();

    let listen = tokio::time::timeout(STARTUP_TIMEOUT, async {
        while let Some(line) = lines
            .next_line()
            .await
            .context("cannot read managed host stdout")?
        {
            if let Some(value) = line.strip_prefix(LISTEN_PREFIX) {
                let value = value.trim();
                if !value.is_empty() {
                    return Ok::<String, anyhow::Error>(value.to_string());
                }
            }
        }
        anyhow::bail!("managed host exited before printing {LISTEN_PREFIX}")
    })
    .await
    .context("timed out waiting for managed host listen address")??;

    let base_url = format!("http://{listen}");
    let mut last_error = String::new();

    for _ in 0..HEALTH_ATTEMPTS {
        match http
            .get(format!("{base_url}/laetibeat/health"))
            .bearer_auth(&token)
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                tracing::info!(
                    label,
                    pid = ?child.id(),
                    %base_url,
                    "managed host ready"
                );

                // 继续消费 stdout，避免子进程写满 pipe 后阻塞。
                let drain_label = label.to_string();
                let host_label = label.to_string();
                tokio::spawn(async move {
                    loop {
                        match lines.next_line().await {
                            Ok(Some(line)) => {
                                tracing::debug!(
                                    target: "managed_host",
                                    label = %drain_label,
                                    line = %line,
                                    "managed host stdout"
                                );
                            }
                            Ok(None) => break,
                            Err(error) => {
                                tracing::debug!(
                                    target: "managed_host",
                                    label = %drain_label,
                                    %error,
                                    "managed host stdout closed"
                                );
                                break;
                            }
                        }
                    }
                });

                return Ok(ManagedHost {
                    label: host_label,
                    child,
                    base_url,
                    token,
                });
            }
            Ok(response) => {
                last_error = format!("health returned {}", response.status());
            }
            Err(error) => {
                last_error = error.to_string();
            }
        }

        tokio::time::sleep(HEALTH_INTERVAL).await;
    }

    let _ = child.start_kill();
    anyhow::bail!("managed host health check failed: {last_error}")
}
