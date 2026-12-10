use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::config::{remove_hub_pid, write_hub_pid, VERSION};
use crate::protocol::{
    BridgeError, BridgeErrorCode, ClientToHub, ExtToHub, ExtensionState, HubToClient, HubToExt,
};

pub const DEFAULT_IDLE_SHUTDOWN: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
pub struct HubOptions {
    pub bind_addr: SocketAddr,
    pub token: String,
    pub idle_shutdown: Option<Duration>,
    pub state_dir: Option<PathBuf>,
}

pub struct HubHandle {
    pub addr: SocketAddr,
    pub shutdown_tx: oneshot::Sender<()>,
    pub join: JoinHandle<Result<()>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub extension_connected: bool,
    pub paused: bool,
    pub clients: usize,
}

#[derive(Debug, Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

struct ActiveCommand {
    request_id: String,
    reply_tx: oneshot::Sender<HubToClient>,
}

struct QueuedCommand {
    request_id: String,
    tool: String,
    params: Value,
    timeout_ms: u64,
    reply_tx: oneshot::Sender<HubToClient>,
}

struct ActiveExtension {
    id: u64,
    tx: mpsc::UnboundedSender<HubToExt>,
}

struct HubInner {
    next_ext_id: u64,
    extension: Option<ActiveExtension>,
    ext_state: ExtensionState,
    clients: usize,
    active: Option<ActiveCommand>,
    queue: VecDeque<QueuedCommand>,
    last_activity: Instant,
}

#[derive(Clone)]
struct HubAppState {
    token: Arc<String>,
    port: u16,
    inner: Arc<Mutex<HubInner>>,
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn make_error_result(request_id: String, code: BridgeErrorCode, msg: impl Into<String>) -> HubToClient {
    HubToClient::Result {
        request_id,
        ok: false,
        data: None,
        error: Some(BridgeError::new(code, msg)),
    }
}

fn abort_all_pending(inner: &mut HubInner, code: BridgeErrorCode, msg: &str, send_cancel: bool) {
    if let Some(active) = inner.active.take() {
        if send_cancel {
            if let Some(ext) = &inner.extension {
                let _ = ext.tx.send(HubToExt::Cancel {
                    request_id: active.request_id.clone(),
                });
            }
        }
        let _ = active
            .reply_tx
            .send(make_error_result(active.request_id, code, msg));
    }
    while let Some(queued) = inner.queue.pop_front() {
        let _ = queued
            .reply_tx
            .send(make_error_result(queued.request_id, code, msg));
    }
}

fn dispatch_next_locked(state: &HubAppState, inner: &mut HubInner) {
    if inner.active.is_some() {
        return;
    }
    while let Some(next) = inner.queue.pop_front() {
        if !inner.ext_state.connected || inner.extension.is_none() {
            let _ = next.reply_tx.send(make_error_result(
                next.request_id,
                BridgeErrorCode::ExtensionDisconnected,
                "Chrome extension is not connected to the local bridge hub.",
            ));
            continue;
        }
        if inner.ext_state.paused {
            let _ = next.reply_tx.send(make_error_result(
                next.request_id,
                BridgeErrorCode::PausedByUser,
                "Chrome Bridge is paused by the user.",
            ));
            continue;
        }
        let Some(ext) = &inner.extension else {
            continue;
        };
        let req_id = next.request_id.clone();
        let timeout_ms = next.timeout_ms.clamp(50, 120_000);
        if ext
            .tx
            .send(HubToExt::Command {
                request_id: req_id.clone(),
                tool: next.tool,
                params: next.params,
                timeout_ms,
            })
            .is_err()
        {
            let _ = next.reply_tx.send(make_error_result(
                next.request_id,
                BridgeErrorCode::ExtensionDisconnected,
                "Chrome extension channel closed while dispatching command.",
            ));
            continue;
        }
        inner.active = Some(ActiveCommand {
            request_id: req_id.clone(),
            reply_tx: next.reply_tx,
        });
        inner.last_activity = Instant::now();

        let state_clone = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(timeout_ms)).await;
            let mut guard = state_clone.inner.lock().await;
            let is_match = guard
                .active
                .as_ref()
                .map(|a| a.request_id == req_id)
                .unwrap_or(false);
            if is_match {
                if let Some(act) = guard.active.take() {
                    if let Some(ext) = &guard.extension {
                        let _ = ext.tx.send(HubToExt::Cancel {
                            request_id: act.request_id.clone(),
                        });
                    }
                    let _ = act.reply_tx.send(make_error_result(
                        act.request_id,
                        BridgeErrorCode::Timeout,
                        format!("Command timed out after {}ms.", timeout_ms),
                    ));
                }
                dispatch_next_locked(&state_clone, &mut guard);
            }
        });
        return;
    }
}

async fn health_handler(State(state): State<HubAppState>) -> Json<HealthResponse> {
    let inner = state.inner.lock().await;
    Json(HealthResponse {
        status: "ok".to_string(),
        version: VERSION.to_string(),
        extension_connected: inner.ext_state.connected,
        paused: inner.ext_state.paused,
        clients: inner.clients,
    })
}

async fn pair_handler(headers: HeaderMap, State(state): State<HubAppState>) -> Response {
    let disabled = std::env::var("AGY_CHROME_BRIDGE_DISABLE_AUTOPAIR")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    if disabled {
        return (StatusCode::FORBIDDEN, "Auto-pairing is disabled").into_response();
    }

    let origin = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !origin.starts_with("chrome-extension://") {
        warn!("Rejected /pair request with missing or non-extension Origin");
        return (StatusCode::FORBIDDEN, "Invalid Origin").into_response();
    }

    let custom_hdr_ok = headers
        .get("x-antigravity-bridge")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "chrome-extension")
        .unwrap_or(false);
    if !custom_hdr_ok {
        warn!("Rejected /pair request missing X-Antigravity-Bridge header");
        return (StatusCode::FORBIDDEN, "Missing required bridge header").into_response();
    }

    let body = serde_json::json!({
        "token": state.token.as_str(),
        "port": state.port,
    });
    let mut resp = (StatusCode::OK, Json(body)).into_response();
    if let Ok(val) = HeaderValue::from_str(origin) {
        resp.headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Origin"));
    resp
}

async fn extension_ws_handler(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<HubAppState>,
) -> Response {
    // Strict CSWSH defense: require chrome-extension:// Origin header.
    let origin_ok = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(|o| o.starts_with("chrome-extension://"))
        .unwrap_or(false);
    if !origin_ok {
        warn!("Rejected /ws/extension connection with missing or non-extension Origin");
        return (StatusCode::FORBIDDEN, "Invalid Origin").into_response();
    }

    let pre_authed = match query.token.as_deref() {
        Some(t) => {
            if !ct_eq(t, &state.token) {
                warn!("Rejected /ws/extension connection with invalid query token");
                return (StatusCode::UNAUTHORIZED, "Invalid token").into_response();
            }
            true
        }
        None => false,
    };

    ws.on_upgrade(move |socket| handle_extension_socket(socket, state, pre_authed))
}

async fn handle_extension_socket(mut socket: WebSocket, state: HubAppState, pre_authed: bool) {
    if !pre_authed {
        // Require ExtToHub::Auth within 5 seconds
        let auth_res = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
        match auth_res {
            Ok(Some(Ok(Message::Text(txt)))) => match serde_json::from_str::<ExtToHub>(&txt) {
                Ok(ExtToHub::Auth { token }) if ct_eq(&token, &state.token) => {}
                _ => {
                    let _ = socket.close().await;
                    return;
                }
            },
            _ => {
                let _ = socket.close().await;
                return;
            }
        }
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<HubToExt>();
    let ext_id = {
        let mut inner = state.inner.lock().await;
        inner.next_ext_id += 1;
        let id = inner.next_ext_id;
        let replaced_prev = inner.extension.replace(ActiveExtension { id, tx }).is_some();
        inner.ext_state.connected = true;
        inner.last_activity = Instant::now();
        if replaced_prev {
            if let Some(stale_act) = inner.active.take() {
                let _ = stale_act.reply_tx.send(make_error_result(
                    stale_act.request_id,
                    BridgeErrorCode::ExtensionDisconnected,
                    "Chrome extension reconnected while command was in flight.",
                ));
            }
            if !inner.ext_state.paused {
                dispatch_next_locked(&state, &mut inner);
            }
        }
        info!(ext_id = id, replaced_prev, "Chrome extension connected");
        id
    };

    let (mut ws_sink, mut ws_stream) = socket.split();

    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            match serde_json::to_string(&msg) {
                Ok(text) => {
                    if ws_sink.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    warn!("Failed to serialize HubToExt: {}", e);
                }
            }
        }
        let _ = ws_sink.close().await;
    });

    while let Some(incoming) = ws_stream.next().await {
        let Ok(msg) = incoming else {
            break;
        };
        match msg {
            Message::Text(txt) => {
                let parsed = serde_json::from_str::<ExtToHub>(&txt);
                match parsed {
                    Ok(ExtToHub::Ping) => {
                        let inner = state.inner.lock().await;
                        if let Some(ext) = &inner.extension {
                            if ext.id == ext_id {
                                let _ = ext.tx.send(HubToExt::Pong);
                            }
                        }
                    }
                    Ok(ExtToHub::Hello {
                        extension_version,
                        paused,
                        access_mode,
                        cdp_mode,
                    }) => {
                        let mut inner = state.inner.lock().await;
                        if inner.extension.as_ref().map(|e| e.id) == Some(ext_id) {
                            inner.ext_state.extension_version = Some(extension_version);
                            inner.ext_state.paused = paused;
                            inner.ext_state.access_mode = access_mode;
                            inner.ext_state.cdp_mode = cdp_mode;
                            inner.last_activity = Instant::now();
                            if paused {
                                abort_all_pending(
                                    &mut inner,
                                    BridgeErrorCode::PausedByUser,
                                    "Chrome Bridge is paused by the user.",
                                    true,
                                );
                            }
                        }
                    }
                    Ok(ExtToHub::StateUpdate {
                        paused,
                        access_mode,
                        cdp_mode,
                    }) => {
                        let mut inner = state.inner.lock().await;
                        if inner.extension.as_ref().map(|e| e.id) == Some(ext_id) {
                            inner.ext_state.paused = paused;
                            inner.ext_state.access_mode = access_mode;
                            inner.ext_state.cdp_mode = cdp_mode;
                            inner.last_activity = Instant::now();
                            if paused {
                                abort_all_pending(
                                    &mut inner,
                                    BridgeErrorCode::PausedByUser,
                                    "Chrome Bridge was paused by the user.",
                                    true,
                                );
                            }
                        }
                    }
                    Ok(ExtToHub::Result {
                        request_id,
                        ok,
                        data,
                        error,
                    }) => {
                        let mut inner = state.inner.lock().await;
                        inner.last_activity = Instant::now();
                        let matches = inner
                            .active
                            .as_ref()
                            .map(|a| a.request_id == request_id)
                            .unwrap_or(false);
                        if matches {
                            if let Some(act) = inner.active.take() {
                                let _ = act.reply_tx.send(HubToClient::Result {
                                    request_id,
                                    ok,
                                    data,
                                    error,
                                });
                            }
                            dispatch_next_locked(&state, &mut inner);
                        } else {
                            debug!(%request_id, "Ignoring stale or late extension result");
                        }
                    }
                    Ok(ExtToHub::Auth { .. }) => {}
                    Err(e) => {
                        warn!("Invalid JSON from extension: {}", e);
                    }
                }
            }
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
        }
    }

    writer.abort();
    let mut inner = state.inner.lock().await;
    if inner.extension.as_ref().map(|e| e.id) == Some(ext_id) {
        info!(ext_id, "Chrome extension disconnected");
        inner.extension = None;
        inner.ext_state.connected = false;
        inner.last_activity = Instant::now();
        abort_all_pending(
            &mut inner,
            BridgeErrorCode::ExtensionDisconnected,
            "Chrome extension disconnected while executing command.",
            false,
        );
    }
}

async fn client_ws_handler(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    State(state): State<HubAppState>,
) -> Response {
    // Reject any browser Origin header on MCP client endpoint (anti-CSWSH).
    if headers.contains_key("origin") {
        warn!("Rejected /ws/client connection containing an Origin header");
        return (StatusCode::FORBIDDEN, "Origin header not allowed").into_response();
    }

    let authed = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(|tok| ct_eq(tok, &state.token))
        .unwrap_or(false);
    if !authed {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }

    ws.on_upgrade(move |socket| handle_client_socket(socket, state))
}

async fn handle_client_socket(socket: WebSocket, state: HubAppState) {
    {
        let mut inner = state.inner.lock().await;
        inner.clients += 1;
        inner.last_activity = Instant::now();
    }

    let (mut ws_sink, mut ws_stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<HubToClient>();

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if let Ok(text) = serde_json::to_string(&msg) {
                if ws_sink.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        }
        let _ = ws_sink.close().await;
    });

    while let Some(incoming) = ws_stream.next().await {
        let Ok(msg) = incoming else {
            break;
        };
        match msg {
            Message::Text(txt) => match serde_json::from_str::<ClientToHub>(&txt) {
                Ok(ClientToHub::Status { request_id }) => {
                    let inner = state.inner.lock().await;
                    let _ = out_tx.send(HubToClient::StatusResult {
                        request_id,
                        version: VERSION.to_string(),
                        extension: inner.ext_state.clone(),
                        clients: inner.clients,
                    });
                }
                Ok(ClientToHub::Invoke {
                    request_id,
                    tool,
                    params,
                    timeout_ms,
                }) => {
                    let (reply_tx, reply_rx) = oneshot::channel();
                    {
                        let mut inner = state.inner.lock().await;
                        inner.last_activity = Instant::now();
                        if !inner.ext_state.connected || inner.extension.is_none() {
                            let _ = reply_tx.send(make_error_result(
                                request_id,
                                BridgeErrorCode::ExtensionDisconnected,
                                "Chrome extension is not connected. Load the extension in Chrome and connect with your auth token.",
                            ));
                        } else if inner.ext_state.paused {
                            let _ = reply_tx.send(make_error_result(
                                request_id,
                                BridgeErrorCode::PausedByUser,
                                "Chrome Bridge is paused by the user. Click Resume in the Chrome extension popup to continue.",
                            ));
                        } else {
                            inner.queue.push_back(QueuedCommand {
                                request_id,
                                tool,
                                params,
                                timeout_ms,
                                reply_tx,
                            });
                            dispatch_next_locked(&state, &mut inner);
                        }
                    }

                    let out_tx_clone = out_tx.clone();
                    tokio::spawn(async move {
                        if let Ok(resp) = reply_rx.await {
                            let _ = out_tx_clone.send(resp);
                        }
                    });
                }
                Err(e) => {
                    warn!("Invalid ClientToHub JSON: {}", e);
                }
            },
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
        }
    }

    writer.abort();
    let mut inner = state.inner.lock().await;
    inner.clients = inner.clients.saturating_sub(1);
    inner.last_activity = Instant::now();
}

pub async fn start_hub(opts: HubOptions) -> Result<HubHandle> {
    let listener = TcpListener::bind(opts.bind_addr)
        .await
        .with_context(|| format!("failed to bind hub on {}", opts.bind_addr))?;
    let addr = listener.local_addr()?;

    if let Some(dir) = &opts.state_dir {
        let _ = write_hub_pid(dir, std::process::id(), addr.port(), VERSION);
    }

    let app_state = HubAppState {
        token: Arc::new(opts.token),
        port: addr.port(),
        inner: Arc::new(Mutex::new(HubInner {
            next_ext_id: 0,
            extension: None,
            ext_state: ExtensionState::default(),
            clients: 0,
            active: None,
            queue: VecDeque::new(),
            last_activity: Instant::now(),
        })),
    };

    let router = Router::new()
        .route("/health", get(health_handler))
        .route("/pair", post(pair_handler))
        .route("/ws/extension", get(extension_ws_handler))
        .route("/ws/client", get(client_ws_handler))
        .with_state(app_state.clone());

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let idle_rx = if let Some(idle_dur) = opts.idle_shutdown {
        let (idle_tx, idle_rx) = oneshot::channel::<()>();
        let watch_state = app_state.clone();
        tokio::spawn(async move {
            let check_interval =
                (idle_dur / 4).clamp(Duration::from_millis(25), Duration::from_secs(10));
            let mut ticker = tokio::time::interval(check_interval);
            loop {
                ticker.tick().await;
                let inner = watch_state.inner.lock().await;
                if !inner.ext_state.connected
                    && inner.clients == 0
                    && inner.last_activity.elapsed() >= idle_dur
                {
                    info!("Hub idle timeout elapsed; shutting down");
                    let _ = idle_tx.send(());
                    break;
                }
            }
        });
        Some(idle_rx)
    } else {
        None
    };

    let state_dir_cleanup = opts.state_dir.clone();
    let join = tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            match idle_rx {
                Some(rx) => {
                    tokio::select! {
                        _ = shutdown_rx => {}
                        _ = rx => {}
                    }
                }
                None => {
                    let _ = shutdown_rx.await;
                }
            }
        });
        let res = server.await.map_err(anyhow::Error::from);
        if let Some(dir) = &state_dir_cleanup {
            remove_hub_pid(dir);
        }
        res
    });

    Ok(HubHandle {
        addr,
        shutdown_tx,
        join,
    })
}

pub async fn run_hub_blocking(opts: HubOptions) -> Result<()> {
    let handle = start_hub(opts).await?;
    info!(addr = %handle.addr, "Antigravity Chrome Bridge Hub listening");
    handle.join.await?
}
