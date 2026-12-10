use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use anyhow::Result;
use tokio::io::BufReader;
use tracing::warn;

use antigravity_chrome_bridge::config::{
    default_state_dir, load_or_create_auth, resolve_port_override,
};
use antigravity_chrome_bridge::hub::{run_hub_blocking, HubOptions, DEFAULT_IDLE_SHUTDOWN};
use antigravity_chrome_bridge::mcp::serve_mcp_io_with_respawn;
use antigravity_chrome_bridge::spawn::ensure_hub_running;

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .with_ansi(false)
        .try_init();
}

#[tokio::main]
async fn main() -> Result<()> {
    init_logging();

    let subcmd = std::env::args().nth(1).unwrap_or_else(|| "mcp".to_string());
    let state_dir = default_state_dir()?;
    let port_override = resolve_port_override();
    let auth = load_or_create_auth(&state_dir, port_override)?;

    match subcmd.as_str() {
        "hub" => {
            let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), auth.port);
            run_hub_blocking(HubOptions {
                bind_addr,
                token: auth.token,
                idle_shutdown: Some(DEFAULT_IDLE_SHUTDOWN),
                state_dir: Some(state_dir),
            })
            .await
        }
        "token" => {
            println!("port={}", auth.port);
            println!("token={}", auth.token);
            Ok(())
        }
        "mcp" => {
            let respawn_cfg = std::env::current_exe()
                .ok()
                .map(|exe| (state_dir.clone(), exe));
            if let Some((ref dir, ref exe)) = respawn_cfg {
                if let Err(e) = ensure_hub_running(dir, auth.port, exe).await {
                    warn!("Failed to auto-start Chrome Bridge Hub on startup: {}", e);
                }
            }
            let stdin = BufReader::new(tokio::io::stdin());
            let stdout = tokio::io::stdout();
            serve_mcp_io_with_respawn(stdin, stdout, auth.port, auth.token, respawn_cfg).await
        }
        "--help" | "-h" | "help" => {
            eprintln!("antigravity-chrome-bridge [mcp|hub|token]");
            eprintln!("  mcp   - Run MCP stdio server (default; auto-starts local hub)");
            eprintln!("  hub   - Run single-instance local WebSocket hub on 127.0.0.1");
            eprintln!("  token - Print auth token and hub port for Chrome extension pairing");
            Ok(())
        }
        other => {
            anyhow::bail!("Unknown subcommand '{}'. Use: mcp | hub | token", other);
        }
    }
}
