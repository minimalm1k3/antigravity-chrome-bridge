use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::config::VERSION;
use crate::protocol::{BridgeError, BridgeErrorCode, ClientToHub, HubToClient};
use crate::spawn::{check_health, ensure_hub_running};
use crate::tools::{compute_tool_timeout_ms, format_tool_error, format_tool_result, is_known_tool, tool_definitions};

pub const DEFAULT_HUB_WATCHDOG_INTERVAL: Duration = Duration::from_secs(5);

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct HubClient {
    port: u16,
    token: String,
    respawn_cfg: Option<(PathBuf, PathBuf)>,
    stream: Option<WsStream>,
}

impl HubClient {
    fn new(port: u16, token: String, respawn_cfg: Option<(PathBuf, PathBuf)>) -> Self {
        Self {
            port,
            token,
            respawn_cfg,
            stream: None,
        }
    }

    async fn connect_ws(&self) -> Result<WsStream> {
        let url = format!("ws://127.0.0.1:{}/ws/client", self.port);
        let mut req = url.into_client_request()?;
        req.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {}", self.token))?,
        );
        let (ws, _) = tokio_tungstenite::connect_async(req)
            .await
            .with_context(|| format!("failed to connect to Chrome Bridge Hub on 127.0.0.1:{}", self.port))?;
        Ok(ws)
    }

    async fn ensure_connected(&mut self) -> Result<&mut WsStream> {
        if self.stream.is_none() {
            match self.connect_ws().await {
                Ok(ws) => self.stream = Some(ws),
                Err(first_err) => {
                    if let Some((state_dir, exe_path)) = &self.respawn_cfg {
                        warn!("Hub connection failed ({}); attempting to respawn hub", first_err);
                        ensure_hub_running(state_dir, self.port, exe_path).await?;
                        let ws = self.connect_ws().await?;
                        self.stream = Some(ws);
                    } else {
                        return Err(first_err);
                    }
                }
            }
        }
        Ok(self.stream.as_mut().unwrap())
    }

    async fn check_and_keep_alive(&mut self) {
        if let Some(ws) = self.stream.as_mut() {
            let ping_ok = ws.send(Message::Ping(Vec::new().into())).await.is_ok();
            let health_ok = ping_ok && check_health(self.port).await.is_some();
            if health_ok {
                return;
            }
            warn!("Hub watchdog detected dead or unreachable Hub; reconnecting");
            self.stream = None;
        }
        if let Err(e) = self.ensure_connected().await {
            debug!("Hub watchdog reconnect attempt failed: {}", e);
        }
    }

    async fn send_and_recv(&mut self, msg: ClientToHub) -> Result<HubToClient> {
        let expected_id = match &msg {
            ClientToHub::Invoke { request_id, .. } => request_id.clone(),
            ClientToHub::Status { request_id } => request_id.clone(),
        };
        let is_idempotent = matches!(msg, ClientToHub::Status { .. });
        let payload = serde_json::to_string(&msg)?;

        for attempt in 0..2 {
            let had_cached_stream = self.stream.is_some();
            let ws = self.ensure_connected().await?;
            if ws.send(Message::Text(payload.clone().into())).await.is_err() {
                self.stream = None;
                if attempt == 0 && had_cached_stream {
                    // Cached socket was dead before write; reconnect (respawning Hub if needed).
                    continue;
                }
                anyhow::bail!("Hub WebSocket send failed");
            }
            loop {
                match ws.next().await {
                    Some(Ok(Message::Text(txt))) => {
                        let resp: HubToClient = serde_json::from_str(&txt)?;
                        let resp_id = match &resp {
                            HubToClient::Result { request_id, .. } => request_id,
                            HubToClient::StatusResult { request_id, .. } => request_id,
                        };
                        if resp_id != &expected_id {
                            debug!(expected = %expected_id, got = %resp_id, "Skipping mismatched Hub reply");
                            continue;
                        }
                        return Ok(resp);
                    }
                    Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => continue,
                    _ => {
                        self.stream = None;
                        // Only retry after a socket drop if the request is idempotent (e.g. Status)
                        // or if it failed on a stale cached socket before Hub could process it.
                        if attempt == 0 && is_idempotent {
                            break;
                        }
                        anyhow::bail!("Hub WebSocket closed before response");
                    }
                }
            }
        }
        anyhow::bail!("Failed to communicate with Chrome Bridge Hub")
    }
}

async fn write_json_line<W: AsyncWrite + Unpin>(writer: &mut W, value: &Value) -> Result<()> {
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn serve_mcp_io<R, W>(
    reader: R,
    writer: W,
    hub_port: u16,
    token: String,
) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    serve_mcp_io_with_respawn(reader, writer, hub_port, token, None).await
}

pub async fn serve_mcp_io_with_respawn<R, W>(
    reader: R,
    writer: W,
    hub_port: u16,
    token: String,
    respawn_cfg: Option<(PathBuf, PathBuf)>,
) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let watchdog = respawn_cfg
        .as_ref()
        .map(|_| DEFAULT_HUB_WATCHDOG_INTERVAL);
    serve_mcp_io_with_watchdog(reader, writer, hub_port, token, respawn_cfg, watchdog).await
}

pub async fn serve_mcp_io_with_watchdog<R, W>(
    reader: R,
    mut writer: W,
    hub_port: u16,
    token: String,
    respawn_cfg: Option<(PathBuf, PathBuf)>,
    watchdog_interval: Option<Duration>,
) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut hub = HubClient::new(hub_port, token, respawn_cfg);
    // Eagerly connect so the Hub registers clients >= 1 immediately and never idle-exits
    // while Antigravity is running.
    if watchdog_interval.is_some() {
        let _ = hub.ensure_connected().await;
    }

    let mut lines = reader.lines();
    let mut ticker = watchdog_interval.map(|d| {
        let mut t = tokio::time::interval(d);
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        t
    });

    loop {
        let next_line = match ticker.as_mut() {
            Some(t) => {
                tokio::select! {
                    res = lines.next_line() => res?,
                    _ = t.tick() => {
                        hub.check_and_keep_alive().await;
                        continue;
                    }
                }
            }
            None => lines.next_line().await?,
        };

        let Some(line) = next_line else {
            debug!("MCP stdin EOF; exiting");
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                warn!("Invalid JSON-RPC input: {}", e);
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                write_json_line(&mut writer, &resp).await?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications carry no `id` and must not receive a JSON-RPC response.
        if id.is_none() {
            debug!(method, "Received MCP notification");
            continue;
        }
        let id = id.unwrap();

        let response = match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2024-11-05");
                let negotiated = match requested {
                    "2025-03-26" | "2024-11-05" => requested,
                    _ => "2024-11-05",
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "antigravity-chrome-bridge",
                            "version": VERSION
                        }
                    }
                })
            }
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": tool_definitions()
                }
            }),
            "tools/call" => {
                let tool_name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                let tool_result = if !is_known_tool(tool_name) {
                    format_tool_error(&BridgeError::new(
                        BridgeErrorCode::InvalidParams,
                        format!("Unknown tool '{}'", tool_name),
                    ))
                } else if tool_name == "chrome_status" {
                    let req_id = Uuid::new_v4().to_string();
                    match hub.send_and_recv(ClientToHub::Status { request_id: req_id }).await {
                        Ok(HubToClient::StatusResult {
                            version,
                            extension,
                            clients,
                            ..
                        }) => format_tool_result(
                            tool_name,
                            json!({
                                "hub_connected": true,
                                "hub_version": version,
                                "hub_port": hub.port,
                                "clients": clients,
                                "extension": extension
                            }),
                        ),
                        Ok(other) => format_tool_error(&BridgeError::new(
                            BridgeErrorCode::ExecutionError,
                            format!("Unexpected status reply: {:?}", other),
                        )),
                        Err(e) => format_tool_error(&BridgeError::new(
                            BridgeErrorCode::ExtensionDisconnected,
                            format!("Could not reach Chrome Bridge Hub: {}", e),
                        )),
                    }
                } else {
                    let req_id = Uuid::new_v4().to_string();
                    let timeout_ms = compute_tool_timeout_ms(tool_name, &args);
                    match hub
                        .send_and_recv(ClientToHub::Invoke {
                            request_id: req_id,
                            tool: tool_name.to_string(),
                            params: args,
                            timeout_ms,
                        })
                        .await
                    {
                        Ok(HubToClient::Result {
                            ok: true, data, ..
                        }) => format_tool_result(tool_name, data.unwrap_or_else(|| json!({}))),
                        Ok(HubToClient::Result {
                            ok: false, error, ..
                        }) => {
                            let err = error.unwrap_or_else(|| {
                                BridgeError::new(
                                    BridgeErrorCode::ExecutionError,
                                    "Unknown Chrome extension error",
                                )
                            });
                            format_tool_error(&err)
                        }
                        Ok(other) => format_tool_error(&BridgeError::new(
                            BridgeErrorCode::ExecutionError,
                            format!("Unexpected hub reply: {:?}", other),
                        )),
                        Err(e) => format_tool_error(&BridgeError::new(
                            BridgeErrorCode::ExtensionDisconnected,
                            format!("Could not reach Chrome Bridge Hub: {}", e),
                        )),
                    }
                };

                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": tool_result
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {}", method)
                }
            }),
        };

        write_json_line(&mut writer, &response).await?;
    }

    Ok(())
}
