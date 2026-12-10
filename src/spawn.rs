use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::config::remove_hub_pid;
use crate::hub::HealthResponse;

pub async fn check_health(port: u16) -> Option<HealthResponse> {
    let addr = format!("127.0.0.1:{}", port);
    let mut stream = tokio::time::timeout(Duration::from_millis(350), TcpStream::connect(&addr))
        .await
        .ok()?
        .ok()?;
    let req = format!(
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        port
    );
    stream.write_all(req.as_bytes()).await.ok()?;
    let mut buf = Vec::with_capacity(512);
    let _ = tokio::time::timeout(Duration::from_millis(500), stream.read_to_end(&mut buf))
        .await
        .ok()?;
    let raw = String::from_utf8_lossy(&buf);
    let (head, body) = raw.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return None;
    }
    serde_json::from_str::<HealthResponse>(body.trim()).ok()
}

pub async fn ensure_hub_running(
    state_dir: &Path,
    port: u16,
    exe_path: &Path,
) -> Result<HealthResponse> {
    if let Some(health) = check_health(port).await {
        return Ok(health);
    }

    // Clear stale PID file if previous hub crashed or rebooted.
    remove_hub_pid(state_dir);

    let mut cmd = Command::new(exe_path);
    cmd.arg("hub")
        .env("AGY_CHROME_BRIDGE_PORT", port.to_string())
        .env("AGY_CHROME_BRIDGE_STATE_DIR", state_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    cmd.spawn()
        .with_context(|| format!("failed to spawn detached hub {}", exe_path.display()))?;

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(health) = check_health(port).await {
            return Ok(health);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    bail!(
        "Timed out waiting for Chrome Bridge Hub to start on 127.0.0.1:{}",
        port
    )
}
