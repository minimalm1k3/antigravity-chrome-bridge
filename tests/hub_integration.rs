use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use antigravity_chrome_bridge::hub::{start_hub, HubOptions};
use antigravity_chrome_bridge::protocol::{
    BridgeErrorCode, ClientToHub, ExtToHub, HubToClient, HubToExt,
};
use antigravity_chrome_bridge::spawn::check_health;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn spawn_test_hub() -> antigravity_chrome_bridge::hub::HubHandle {
    start_hub(HubOptions {
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        token: TEST_TOKEN.to_string(),
        idle_shutdown: None,
        state_dir: None,
    })
    .await
    .expect("hub should start")
}

async fn connect_ws(
    url: &str,
    origin: Option<&str>,
    bearer: Option<&str>,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    tokio_tungstenite::tungstenite::Error,
> {
    let mut req = url.into_client_request().unwrap();
    if let Some(orig) = origin {
        req.headers_mut()
            .insert("Origin", HeaderValue::from_str(orig).unwrap());
    }
    if let Some(tok) = bearer {
        req.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {}", tok)).unwrap(),
        );
    }
    let (stream, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(stream)
}

#[tokio::test]
async fn health_endpoint_reports_state_without_leaking_token() {
    let hub = spawn_test_hub().await;
    let health = check_health(hub.addr.port()).await.expect("health should respond");
    assert_eq!(health.status, "ok");
    assert!(!health.extension_connected);
    let raw = serde_json::to_string(&health).unwrap();
    assert!(!raw.contains(TEST_TOKEN));
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn extension_ws_rejects_bad_token_and_non_extension_origin() {
    let hub = spawn_test_hub().await;
    let base = format!("ws://{}/ws/extension", hub.addr);

    // CSWSH: webpage origin with valid token MUST be rejected
    let evil = connect_ws(
        &format!("{}?token={}", base, TEST_TOKEN),
        Some("https://evil.example"),
        None,
    )
    .await;
    assert!(evil.is_err(), "non-extension origin must be rejected");

    // Missing origin MUST be rejected
    let no_origin = connect_ws(&format!("{}?token={}", base, TEST_TOKEN), None, None).await;
    assert!(no_origin.is_err(), "missing origin must be rejected");

    // Wrong token with chrome-extension origin MUST be rejected
    let bad_tok = connect_ws(
        &format!("{}?token=wrong", base),
        Some("chrome-extension://abcdefghijklmnop"),
        None,
    )
    .await;
    assert!(bad_tok.is_err(), "wrong token must be rejected");

    // Valid chrome-extension origin + valid token MUST succeed
    let mut ext = connect_ws(
        &format!("{}?token={}", base, TEST_TOKEN),
        Some("chrome-extension://abcdefghijklmnop"),
        None,
    )
    .await
    .expect("valid extension should connect");

    ext.send(Message::Text(
        serde_json::to_string(&ExtToHub::Hello {
            extension_version: "0.1.0".into(),
            paused: false,
            access_mode: "all".into(),
            cdp_mode: "hybrid".into(),
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(40)).await;
    let health = check_health(hub.addr.port()).await.unwrap();
    assert!(health.extension_connected);
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn client_ws_rejects_browser_origin_and_missing_bearer() {
    let hub = spawn_test_hub().await;
    let url = format!("ws://{}/ws/client", hub.addr);

    // Browser Origin header even with valid Bearer MUST be rejected (anti-CSWSH)
    let evil = connect_ws(&url, Some("https://evil.example"), Some(TEST_TOKEN)).await;
    assert!(evil.is_err(), "client ws must reject browser Origin");

    // Missing Bearer MUST be rejected
    let no_auth = connect_ws(&url, None, None).await;
    assert!(no_auth.is_err(), "client ws must require Bearer");

    // Valid Bearer without Origin succeeds
    let client = connect_ws(&url, None, Some(TEST_TOKEN)).await;
    assert!(client.is_ok(), "valid client should connect");
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn concurrent_clients_serialize_commands_fifo_and_correlate_responses() {
    let hub = spawn_test_hub().await;
    let mut ext = connect_ws(
        &format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN),
        Some("chrome-extension://testext"),
        None,
    )
    .await
    .unwrap();

    let mut c1 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();
    let mut c2 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();

    // Send cmd 1 from c1, then shortly after cmd 2 from c2
    c1.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "r1".into(),
            tool: "chrome_click".into(),
            params: serde_json::json!({ "ref": "e1" }),
            timeout_ms: 5_000,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    // Extension receives r1 first
    let first_msg = ext.next().await.unwrap().unwrap();
    let first_env: HubToExt = serde_json::from_str(first_msg.to_text().unwrap()).unwrap();
    assert!(matches!(first_env, HubToExt::Command { ref request_id, .. } if request_id == "r1"));

    // Now send r2 from c2 while r1 is still in flight
    c2.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "r2".into(),
            tool: "chrome_click".into(),
            params: serde_json::json!({ "ref": "e2" }),
            timeout_ms: 5_000,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    // Extension MUST NOT receive r2 until r1 completes
    let premature = tokio::time::timeout(Duration::from_millis(80), ext.next()).await;
    assert!(premature.is_err(), "r2 must wait in FIFO queue while r1 is in flight");

    // Complete r1
    ext.send(Message::Text(
        serde_json::to_string(&ExtToHub::Result {
            request_id: "r1".into(),
            ok: true,
            data: Some(serde_json::json!({ "clicked": "e1" })),
            error: None,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    // Now extension receives r2
    let second_msg = ext.next().await.unwrap().unwrap();
    let second_env: HubToExt = serde_json::from_str(second_msg.to_text().unwrap()).unwrap();
    assert!(matches!(second_env, HubToExt::Command { ref request_id, .. } if request_id == "r2"));

    ext.send(Message::Text(
        serde_json::to_string(&ExtToHub::Result {
            request_id: "r2".into(),
            ok: true,
            data: Some(serde_json::json!({ "clicked": "e2" })),
            error: None,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    // Verify each client receives its correlated response
    let r1_resp: HubToClient =
        serde_json::from_str(c1.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    let r2_resp: HubToClient =
        serde_json::from_str(c2.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(r1_resp, HubToClient::Result { ref request_id, ok: true, .. } if request_id == "r1"));
    assert!(matches!(r2_resp, HubToClient::Result { ref request_id, ok: true, .. } if request_id == "r2"));

    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn pause_state_update_immediately_aborts_inflight_and_queued_commands() {
    let hub = spawn_test_hub().await;
    let mut ext = connect_ws(
        &format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN),
        Some("chrome-extension://testext"),
        None,
    )
    .await
    .unwrap();
    let mut c1 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();
    let mut c2 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();

    c1.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "wait-1".into(),
            tool: "chrome_wait".into(),
            params: serde_json::json!({ "timeout_ms": 60000 }),
            timeout_ms: 60_000,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    let _ = ext.next().await.unwrap().unwrap(); // wait-1 dispatched

    c2.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "click-2".into(),
            tool: "chrome_click".into(),
            params: serde_json::json!({ "ref": "e3" }),
            timeout_ms: 5_000,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    // User clicks Pause -> extension notifies hub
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

    // Extension receives Cancel for in-flight wait-1
    let cancel_msg = tokio::time::timeout(Duration::from_secs(1), ext.next())
        .await
        .expect("should receive cancel")
        .unwrap()
        .unwrap();
    let cancel_env: HubToExt = serde_json::from_str(cancel_msg.to_text().unwrap()).unwrap();
    assert_eq!(
        cancel_env,
        HubToExt::Cancel {
            request_id: "wait-1".into()
        }
    );

    // BOTH c1 (in-flight) and c2 (queued) get PAUSED_BY_USER immediately
    let r1: HubToClient = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(1), c1.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap(),
    )
    .unwrap();
    let r2: HubToClient = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(1), c2.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap(),
    )
    .unwrap();

    assert!(matches!(
        r1,
        HubToClient::Result { ok: false, error: Some(ref e), .. }
        if e.code == BridgeErrorCode::PausedByUser
    ));
    assert!(matches!(
        r2,
        HubToClient::Result { ok: false, error: Some(ref e), .. }
        if e.code == BridgeErrorCode::PausedByUser
    ));

    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn command_timeout_returns_timeout_error_and_sends_cancel() {
    let hub = spawn_test_hub().await;
    let mut ext = connect_ws(
        &format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN),
        Some("chrome-extension://testext"),
        None,
    )
    .await
    .unwrap();
    let mut c1 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();

    c1.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "slow-1".into(),
            tool: "chrome_click".into(),
            params: serde_json::json!({}),
            timeout_ms: 150,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    let _ = ext.next().await.unwrap().unwrap(); // ignore command so it times out

    let resp: HubToClient = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(2), c1.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        resp,
        HubToClient::Result { ok: false, error: Some(ref e), .. }
        if e.code == BridgeErrorCode::Timeout
    ));

    let cancel_msg = tokio::time::timeout(Duration::from_secs(1), ext.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let cancel_env: HubToExt = serde_json::from_str(cancel_msg.to_text().unwrap()).unwrap();
    assert_eq!(
        cancel_env,
        HubToExt::Cancel {
            request_id: "slow-1".into()
        }
    );

    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn new_extension_connection_replaces_stale_one() {
    let hub = spawn_test_hub().await;
    let mut ext1 = connect_ws(
        &format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN),
        Some("chrome-extension://testext"),
        None,
    )
    .await
    .unwrap();

    let mut ext2 = connect_ws(
        &format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN),
        Some("chrome-extension://testext"),
        None,
    )
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut c1 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();
    c1.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "after-replace".into(),
            tool: "chrome_list_tabs".into(),
            params: serde_json::json!({}),
            timeout_ms: 2_000,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    // ext2 receives the command, not ext1
    let msg = tokio::time::timeout(Duration::from_secs(1), ext2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let env: HubToExt = serde_json::from_str(msg.to_text().unwrap()).unwrap();
    assert!(matches!(env, HubToExt::Command { ref request_id, .. } if request_id == "after-replace"));
    let _ = ext1.close(None).await;
    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn replacing_stale_extension_mid_command_aborts_stale_active_and_unblocks_queue() {
    let hub = spawn_test_hub().await;
    let mut ext1 = connect_ws(
        &format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN),
        Some("chrome-extension://testext"),
        None,
    )
    .await
    .unwrap();
    let mut c1 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();
    let mut c2 = connect_ws(&format!("ws://{}/ws/client", hub.addr), None, Some(TEST_TOKEN))
        .await
        .unwrap();

    // c1 starts a long command on ext1; c2 queues behind it
    c1.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "stale-in-flight".into(),
            tool: "chrome_wait".into(),
            params: serde_json::json!({ "timeout_ms": 30000 }),
            timeout_ms: 30_000,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    let _ = ext1.next().await.unwrap().unwrap();

    c2.send(Message::Text(
        serde_json::to_string(&ClientToHub::Invoke {
            request_id: "queued-for-ext2".into(),
            tool: "chrome_list_tabs".into(),
            params: serde_json::json!({}),
            timeout_ms: 5_000,
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    // ext2 connects and replaces ext1 while stale-in-flight is still active
    let mut ext2 = connect_ws(
        &format!("ws://{}/ws/extension?token={}", hub.addr, TEST_TOKEN),
        Some("chrome-extension://testext"),
        None,
    )
    .await
    .unwrap();

    // c1 MUST immediately receive ExtensionDisconnected (not wait 30s!)
    let c1_resp: HubToClient = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(1), c1.next())
            .await
            .expect("stale in-flight command must abort immediately on extension replacement")
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        c1_resp,
        HubToClient::Result { ok: false, error: Some(ref e), .. }
        if e.code == BridgeErrorCode::ExtensionDisconnected
    ));

    // ext2 MUST immediately receive the queued command from c2
    let ext2_msg = tokio::time::timeout(Duration::from_secs(1), ext2.next())
        .await
        .expect("ext2 must immediately receive queued command")
        .unwrap()
        .unwrap();
    let env: HubToExt = serde_json::from_str(ext2_msg.to_text().unwrap()).unwrap();
    assert!(matches!(env, HubToExt::Command { ref request_id, .. } if request_id == "queued-for-ext2"));

    let _ = ext1.close(None).await;
    let _ = hub.shutdown_tx.send(());
}

async fn raw_http_post(port: u16, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(format!("127.0.0.1:{}", port))
        .await
        .unwrap();
    let mut req = format!("POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n", path, port);
    for (k, v) in headers {
        req.push_str(&format!("{}: {}\r\n", k, v));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let raw = String::from_utf8_lossy(&buf).to_string();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    (status, body.to_string())
}

#[tokio::test]
async fn pair_endpoint_rejects_web_origin_and_missing_header_and_returns_token_for_extension() {
    let hub = spawn_test_hub().await;
    let port = hub.addr.port();

    // Webpage origin MUST be rejected with 403 and NEVER leak token
    let (s_evil, b_evil) = raw_http_post(
        port,
        "/pair",
        &[
            ("Origin", "https://evil.example"),
            ("X-Antigravity-Bridge", "chrome-extension"),
        ],
    )
    .await;
    assert_eq!(s_evil, 403);
    assert!(!b_evil.contains(TEST_TOKEN));

    // Missing custom header MUST be rejected with 403
    let (s_no_hdr, b_no_hdr) =
        raw_http_post(port, "/pair", &[("Origin", "chrome-extension://abcdef")]).await;
    assert_eq!(s_no_hdr, 403);
    assert!(!b_no_hdr.contains(TEST_TOKEN));

    // Valid chrome-extension Origin + custom header MUST succeed and return token + port
    let (s_ok, b_ok) = raw_http_post(
        port,
        "/pair",
        &[
            ("Origin", "chrome-extension://abcdef"),
            ("X-Antigravity-Bridge", "chrome-extension"),
        ],
    )
    .await;
    assert_eq!(s_ok, 200);
    let parsed: serde_json::Value = serde_json::from_str(b_ok.trim()).unwrap();
    assert_eq!(parsed["token"], TEST_TOKEN);
    assert_eq!(parsed["port"], port);

    let _ = hub.shutdown_tx.send(());
}

#[tokio::test]
async fn extension_ws_authenticates_via_first_frame_auth_message_without_query_token() {
    let hub = spawn_test_hub().await;
    let url = format!("ws://{}/ws/extension", hub.addr);
    let mut ext = connect_ws(&url, Some("chrome-extension://abcdefghijklmnop"), None)
        .await
        .expect("upgrade without query token should await first Auth frame");

    ext.send(Message::Text(
        serde_json::to_string(&ExtToHub::Auth {
            token: TEST_TOKEN.to_string(),
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    ext.send(Message::Text(
        serde_json::to_string(&ExtToHub::Hello {
            extension_version: "0.2.1".into(),
            paused: false,
            access_mode: "all".into(),
            cdp_mode: "hybrid".into(),
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(50)).await;
    let health = check_health(hub.addr.port()).await.unwrap();
    assert!(health.extension_connected, "first-frame Auth + Hello must mark extension connected");

    let _ = hub.shutdown_tx.send(());
}
