use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use antigravity_chrome_bridge::config::{load_or_create_auth, write_hub_pid, VERSION};
use antigravity_chrome_bridge::hub::{start_hub, HubOptions};
use antigravity_chrome_bridge::mcp::serve_mcp_io;
use antigravity_chrome_bridge::protocol::{BridgeError, BridgeErrorCode, ExtToHub, HubToExt};
use antigravity_chrome_bridge::spawn::ensure_hub_running;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

const TEST_TOKEN: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

async fn start_test_hub() -> antigravity_chrome_bridge::hub::HubHandle {
    start_hub(HubOptions {
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        token: TEST_TOKEN.to_string(),
        idle_shutdown: None,
        state_dir: None,
    })
    .await
    .unwrap()
}

async fn send_rpc(
    writer: &mut tokio::io::DuplexStream,
    reader: &mut BufReader<tokio::io::DuplexStream>,
    req: Value,
) -> Value {
    let line = format!("{}\n", serde_json::to_string(&req).unwrap());
    writer.write_all(line.as_bytes()).await.unwrap();
    writer.flush().await.unwrap();
    let mut resp_line = String::new();
    tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut resp_line))
        .await
        .expect("timed out waiting for MCP response")
        .unwrap();
    serde_json::from_str(resp_line.trim()).expect("valid JSON-RPC response")
}

#[tokio::test]
async fn mcp_initialize_and_tools_list_exposes_all_16_tools() {
    let hub = start_test_hub().await;
    let (mut client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(64 * 1024);

    let srv = tokio::spawn(serve_mcp_io(
        BufReader::new(server_in),
        server_out,
        hub.addr.port(),
        TEST_TOKEN.to_string(),
    ));
    let mut reader = BufReader::new(client_out);

    let init = send_rpc(
        &mut client_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0" }
            }
        }),
    )
    .await;
    assert_eq!(init["result"]["serverInfo"]["name"], "antigravity-chrome-bridge");
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");

    // Notification should produce no response
    client_in
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
        .await
        .unwrap();
    client_in.flush().await.unwrap();

    let list = send_rpc(
        &mut client_in,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 18);
    let names: HashSet<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let expected: HashSet<&str> = [
        "chrome_status",
        "chrome_list_tabs",
        "chrome_open_tab",
        "chrome_activate_tab",
        "chrome_close_tab",
        "chrome_navigate",
        "chrome_get_page_state",
        "chrome_find",
        "chrome_batch",
        "chrome_screenshot",
        "chrome_click",
        "chrome_type",
        "chrome_press_key",
        "chrome_select_option",
        "chrome_scroll",
        "chrome_wait",
        "chrome_evaluate",
        "chrome_console_network",
    ]
    .into_iter()
    .collect();
    assert_eq!(names, expected);

    drop(client_in);
    let _ = srv.await;
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn mcp_chrome_status_works_when_extension_disconnected_and_other_tools_return_actionable_error() {
    let hub = start_test_hub().await;
    let (mut client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(64 * 1024);

    let srv = tokio::spawn(serve_mcp_io(
        BufReader::new(server_in),
        server_out,
        hub.addr.port(),
        TEST_TOKEN.to_string(),
    ));
    let mut reader = BufReader::new(client_out);

    let status = send_rpc(
        &mut client_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "chrome_status", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(status["result"]["isError"], false);
    let txt = status["result"]["content"][0]["text"].as_str().unwrap();
    let parsed: Value = serde_json::from_str(txt).unwrap();
    assert_eq!(parsed["extension"]["connected"], false);

    let list_tabs = send_rpc(
        &mut client_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "chrome_list_tabs", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(list_tabs["result"]["isError"], true);
    let err_txt = list_tabs["result"]["content"][0]["text"].as_str().unwrap();
    assert!(err_txt.contains("EXTENSION_DISCONNECTED"));

    drop(client_in);
    let _ = srv.await;
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn mcp_chrome_screenshot_returns_native_mcp_image_block() {
    let hub = start_test_hub().await;
    let mut req = format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN)
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        "Origin",
        HeaderValue::from_static("chrome-extension://testext"),
    );
    let (mut ext, _) = tokio_tungstenite::connect_async(req).await.unwrap();

    let ext_task = tokio::spawn(async move {
        if let Some(Ok(Message::Text(txt))) = ext.next().await {
            if let Ok(HubToExt::Command { request_id, tool, .. }) = serde_json::from_str(&txt) {
                assert_eq!(tool, "chrome_screenshot");
                let reply = ExtToHub::Result {
                    request_id,
                    ok: true,
                    data: Some(json!({
                        "base64": "iVBORw0KGgo=",
                        "mime_type": "image/jpeg",
                        "width": 1280,
                        "height": 720,
                        "tab_id": 7
                    })),
                    error: None,
                };
                ext.send(Message::Text(serde_json::to_string(&reply).unwrap().into()))
                    .await
                    .unwrap();
            }
        }
        ext
    });

    let (mut client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(64 * 1024);
    let srv = tokio::spawn(serve_mcp_io(
        BufReader::new(server_in),
        server_out,
        hub.addr.port(),
        TEST_TOKEN.to_string(),
    ));
    let mut reader = BufReader::new(client_out);

    let resp = send_rpc(
        &mut client_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": { "name": "chrome_screenshot", "arguments": { "format": "jpeg" } }
        }),
    )
    .await;

    assert_eq!(resp["result"]["isError"], false);
    let content = resp["result"]["content"].as_array().unwrap();
    assert!(content.iter().any(|c| {
        c["type"] == "image" && c["mimeType"] == "image/jpeg" && c["data"] == "iVBORw0KGgo="
    }));
    assert!(content.iter().any(|c| c["type"] == "text"));

    drop(client_in);
    let _ = srv.await;
    let _ = ext_task.await;
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn mcp_forwards_tool_calls_and_propagates_paused_and_blocked_errors() {
    let hub = start_test_hub().await;
    let mut req = format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN)
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        "Origin",
        HeaderValue::from_static("chrome-extension://testext"),
    );
    let (mut ext, _) = tokio_tungstenite::connect_async(req).await.unwrap();

    let ext_task = tokio::spawn(async move {
        // 1) Succeed on click
        if let Some(Ok(Message::Text(txt))) = ext.next().await {
            let HubToExt::Command { request_id, .. } = serde_json::from_str(&txt).unwrap() else {
                panic!("expected command");
            };
            let reply = ExtToHub::Result {
                request_id,
                ok: true,
                data: Some(json!({ "clicked": true })),
                error: None,
            };
            ext.send(Message::Text(serde_json::to_string(&reply).unwrap().into()))
                .await
                .unwrap();
        }
        // 2) Return BLOCKED_DOMAIN
        if let Some(Ok(Message::Text(txt))) = ext.next().await {
            let HubToExt::Command { request_id, .. } = serde_json::from_str(&txt).unwrap() else {
                panic!("expected command");
            };
            let reply = ExtToHub::Result {
                request_id,
                ok: false,
                data: None,
                error: Some(BridgeError::new(
                    BridgeErrorCode::BlockedDomain,
                    "Blocked domain",
                )),
            };
            ext.send(Message::Text(serde_json::to_string(&reply).unwrap().into()))
                .await
                .unwrap();
        }
        // 3) Flip paused -> true
        ext.send(Message::Text(
            serde_json::to_string(&ExtToHub::StateUpdate {
                paused: true,
                access_mode: "all".into(),
                cdp_mode: "hybrid".into(),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        ext
    });

    let (mut client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(64 * 1024);
    let srv = tokio::spawn(serve_mcp_io(
        BufReader::new(server_in),
        server_out,
        hub.addr.port(),
        TEST_TOKEN.to_string(),
    ));
    let mut reader = BufReader::new(client_out);

    let r1 = send_rpc(
        &mut client_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "tools/call",
            "params": { "name": "chrome_click", "arguments": { "ref": "e1" } }
        }),
    )
    .await;
    assert_eq!(r1["result"]["isError"], false);

    let r2 = send_rpc(
        &mut client_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 32,
            "method": "tools/call",
            "params": { "name": "chrome_navigate", "arguments": { "url": "https://my.bank.com" } }
        }),
    )
    .await;
    assert_eq!(r2["result"]["isError"], true);
    assert!(r2["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("BLOCKED_DOMAIN"));

    tokio::time::sleep(Duration::from_millis(60)).await;

    let r3 = send_rpc(
        &mut client_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 33,
            "method": "tools/call",
            "params": { "name": "chrome_list_tabs", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(r3["result"]["isError"], true);
    assert!(r3["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("PAUSED_BY_USER"));

    drop(client_in);
    let _ = srv.await;
    let _ = ext_task.await;
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn stale_hub_pid_recovers_by_spawning_fresh_hub() {
    let dir = tempfile::tempdir().unwrap();
    // Pick an ephemeral free port
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free_port = probe.local_addr().unwrap().port();
    drop(probe);

    let _ = load_or_create_auth(dir.path(), Some(free_port)).unwrap();
    write_hub_pid(dir.path(), 999_999, free_port, VERSION).unwrap();

    let exe = env!("CARGO_BIN_EXE_antigravity-chrome-bridge");
    let health = ensure_hub_running(dir.path(), free_port, std::path::Path::new(exe))
        .await
        .expect("ensure_hub_running should recover stale PID and start fresh hub");
    assert_eq!(health.status, "ok");

    // Cleanly stop spawned test hub process
    if let Some(pid_info) = antigravity_chrome_bridge::config::read_hub_pid(dir.path()) {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid_info.pid.to_string(), "/F"])
                .output();
        }
    }
}

#[tokio::test]
async fn mcp_respawns_hub_after_hub_crash_or_idle_exit() {
    let dir = tempfile::tempdir().unwrap();
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free_port = probe.local_addr().unwrap().port();
    drop(probe);

    let auth = load_or_create_auth(dir.path(), Some(free_port)).unwrap();
    let exe = std::path::PathBuf::from(env!("CARGO_BIN_EXE_antigravity-chrome-bridge"));

    // Start MCP server WITHOUT an already-running Hub (simulating idle-exit before first tool call)
    let (mut client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(64 * 1024);
    let srv = tokio::spawn(antigravity_chrome_bridge::mcp::serve_mcp_io_with_respawn(
        BufReader::new(server_in),
        server_out,
        free_port,
        auth.token.clone(),
        Some((dir.path().to_path_buf(), exe.clone())),
    ));
    let mut reader = BufReader::new(client_out);

    // 1. First chrome_status auto-spawns Hub and succeeds
    let s1 = send_rpc(
        &mut client_in,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 101, "method": "tools/call", "params": { "name": "chrome_status", "arguments": {} } }),
    )
    .await;
    assert_eq!(s1["result"]["isError"], false, "first chrome_status should auto-spawn hub");

    // 2. Kill the spawned Hub mid-session
    let pid1 = antigravity_chrome_bridge::config::read_hub_pid(dir.path())
        .expect("hub.pid should exist after auto-spawn")
        .pid;
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid1.to_string(), "/F"])
            .output();
    }
    tokio::time::sleep(Duration::from_millis(250)).await;

    // 3. Second chrome_status MUST detect dead hub, respawn it, and succeed!
    let s2 = send_rpc(
        &mut client_in,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 102, "method": "tools/call", "params": { "name": "chrome_status", "arguments": {} } }),
    )
    .await;
    assert_eq!(s2["result"]["isError"], false, "second chrome_status should respawn crashed hub");

    drop(client_in);
    let _ = srv.await;

    if let Some(pid_info) = antigravity_chrome_bridge::config::read_hub_pid(dir.path()) {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid_info.pid.to_string(), "/F"])
                .output();
        }
    }
}

#[test]
fn compact_page_state_formatter_renders_one_line_per_element() {
    let data = json!({
        "tab_id": 42,
        "title": "Wiki Page",
        "url": "https://wiki.example/page",
        "scroll": { "x": 0, "y": 100, "width": 1920, "height": 5000, "viewport_width": 1920, "viewport_height": 900 },
        "text": "Hello page body",
        "text_offset": 0,
        "total_text_chars": 15,
        "truncated": false,
        "elements": [
            { "ref": "e1", "frame_id": 0, "tag": "a", "text": "Редактирование", "label": "Редактировать Наберите e", "href": "https://wiki.example/edit", "rect": { "x": 884, "y": 85, "width": 147, "height": 30 } },
            { "ref": "e2", "frame_id": 0, "tag": "input", "type": "text", "placeholder": "Поиск", "value": "", "rect": { "x": 100, "y": 20, "width": 200, "height": 32 } }
        ]
    });
    let res = antigravity_chrome_bridge::tools::format_tool_result("chrome_get_page_state", data);
    let txt = res["content"][0]["text"].as_str().unwrap();
    assert!(txt.contains("[e1] a \"Редактирование\""), "missing compact e1 line: {}", txt);
    assert!(txt.contains("[e2] input[text] placeholder=\"Поиск\""), "missing compact e2 line: {}", txt);
    assert!(txt.contains("## Visible Text\nHello page body"), "missing visible text section: {}", txt);
    assert!(txt.lines().count() < 20, "compact format should be under 20 lines, got {}", txt.lines().count());
}

#[tokio::test]
async fn mcp_eagerly_connects_and_watchdog_respawns_killed_hub_while_idle() {
    let dir = tempfile::tempdir().unwrap();
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free_port = probe.local_addr().unwrap().port();
    drop(probe);

    let auth = load_or_create_auth(dir.path(), Some(free_port)).unwrap();
    let exe = std::path::PathBuf::from(env!("CARGO_BIN_EXE_antigravity-chrome-bridge"));

    let (_client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, _client_out) = tokio::io::duplex(64 * 1024);

    // Keep stdin open and completely idle (zero MCP requests sent)
    let srv = tokio::spawn(antigravity_chrome_bridge::mcp::serve_mcp_io_with_watchdog(
        BufReader::new(server_in),
        server_out,
        free_port,
        auth.token.clone(),
        Some((dir.path().to_path_buf(), exe.clone())),
        Some(Duration::from_millis(200)),
    ));

    // 1. Even with ZERO tool calls, mcp must eagerly start & connect to Hub (clients >= 1)
    let mut initial_health = None;
    for _ in 0..40 {
        if let Some(h) = antigravity_chrome_bridge::spawn::check_health(free_port).await {
            if h.clients >= 1 {
                initial_health = Some(h);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        initial_health.is_some(),
        "mcp must eagerly start Hub and hold an active /ws/client connection while idle"
    );

    let pid1 = antigravity_chrome_bridge::config::read_hub_pid(dir.path())
        .expect("hub.pid should exist")
        .pid;

    // 2. Kill the Hub externally while mcp remains completely idle
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid1.to_string(), "/F"])
            .output();
    }

    // 3. Watchdog must automatically respawn Hub and reconnect (clients >= 1, new PID)
    let mut recovered = false;
    for _ in 0..60 {
        if let Some(h) = antigravity_chrome_bridge::spawn::check_health(free_port).await {
            if let Some(info) = antigravity_chrome_bridge::config::read_hub_pid(dir.path()) {
                if info.pid != pid1 && h.clients >= 1 {
                    recovered = true;
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        recovered,
        "mcp watchdog must automatically respawn a killed Hub and reconnect even with zero MCP tool calls"
    );

    drop(_client_in);
    let _ = tokio::time::timeout(Duration::from_secs(2), srv).await;

    if let Some(pid_info) = antigravity_chrome_bridge::config::read_hub_pid(dir.path()) {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid_info.pid.to_string(), "/F"])
                .output();
        }
    }
}
