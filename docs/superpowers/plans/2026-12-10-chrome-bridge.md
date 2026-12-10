# Antigravity Chrome Bridge Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a native Rust Antigravity plugin (`chrome-bridge`) and Manifest V3 Chrome extension so Antigravity can control the user's real everyday Chrome browser with open tabs, logins, quiet DOM automation, on-demand CDP escalation, and instant visual/pause safety controls.

**Architecture:** One Rust executable (`antigravity-chrome-bridge.exe`) packaged inside `~/.gemini/config/plugins/chrome-bridge/bin/` acts as both the stdio MCP server (`mcp`) and an auto-spawned single-instance local WebSocket hub (`hub` on `127.0.0.1:9224`) so multiple Antigravity chats share one Chrome connection without port collisions. A Manifest V3 Chrome extension keeps a persistent WebSocket connection to the hub, executes standard DOM/Shadow-DOM/iframe actions quietly via `chrome.tabs`/`chrome.scripting`, escalates to `chrome.debugger` (CDP) only when needed (strict-CSP `chrome_evaluate`, `trusted: true` input, background/full-page screenshots, console/network logs, or `Always CDP` mode), and enforces Option 1 safety controls (active-tab visual pill, instant Pause/abort, and blocked-domain redaction).

**Tech Stack:** Rust 2021 (`x86_64-pc-windows-gnu`), `tokio`, `axum` (with `ws`), `tokio-tungstenite`, `serde`/`serde_json`, `rand`, `uuid`, `tracing`; Chrome Extension Manifest V3 (vanilla ES modules, strict MV3 CSP); Windows PowerShell 5.1 install script; headless Chrome (`chrome.exe --headless=new`) for extension JS verification.

**Spec:** `%USERPROFILE%\.gemini\antigravity\scratch\antigravity-chrome-bridge\docs\superpowers\specs\2026-12-10-chrome-bridge-design.md`

## Global Constraints

- Target platform: Windows x86_64, Windows PowerShell 5.1 (no `&&`/`||` chaining or POSIX utilities in scripts/commands).
- Rust toolchain: install via `rustup` with `x86_64-pc-windows-gnu` (plus `MartinStorsjo.LLVM-MinGW.UCRT` via `winget` only if linker is missing); pure-Rust crates only (no OpenSSL/`ring`/MSVC build dependencies).
- Project repository root: `%USERPROFILE%\.gemini\antigravity\scratch\antigravity-chrome-bridge`.
- Installed plugin path: `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\`.
- Plugin manifest `plugin.json`: strictly supported top-level keys only (`name`, `displayName`, `version`, `description`, `logo`, `suggestedPrompts`); `name` must be `"chrome-bridge"`.
- MCP server key in `mcp_config.json`: `"chrome-bridge"` (stdio transport pointing to installed `bin/antigravity-chrome-bridge.exe` with `["mcp"]`).
- Never write logs to `stdout` in `mcp` mode (`stdout` is exclusively MCP JSON-RPC 2.0 frames).
- Never edit `~/.gemini/config/config.json` manually; verify plugin registration via `GetAllPlugins` RPC.
- Strict MV3 CSP in Chrome extension: zero inline scripts, zero `eval`/`new Function` in extension pages.
- Exact error codes across Rust + Extension: `PAUSED_BY_USER`, `BLOCKED_DOMAIN`, `NOT_ALLOWED`, `EXTENSION_DISCONNECTED`, `TIMEOUT`, `INVALID_PARAMS`, `EXECUTION_ERROR`.

## Review Focus

1. **Cross-Site WebSocket Hijacking (CSWSH) from web pages**: A webpage at `https://evil.example` connects to `ws://127.0.0.1:9224/ws/extension` or `/ws/client` even with a leaked token -> Hub MUST reject any `/ws/extension` handshake whose `Origin` does not start with `chrome-extension://`, and reject any `/ws/client` handshake that carries an `Origin` header at all. *(Pinned in Task 2.)*
2. **Stale `hub.pid` / crashed Hub recovery**: `hub.pid` exists from a dead process or `/health` refuses connections -> `mcp` MUST clean up/ignore the stale PID, spawn a fresh detached Hub, and succeed within 3s without failing. *(Pinned in Task 2 & Task 3.)*
3. **Post-navigation redirect onto a blocked domain**: `chrome_navigate`/`chrome_open_tab` starts on an allowed URL that HTTP-redirects to a blocked domain (e.g., `*.bank.com`) -> extension MUST re-check the final URL, leave the user's tab open, detach CDP if attached, and return `BLOCKED_DOMAIN`. *(Pinned in Task 4 & Task 5.)*
4. **Pause clicked mid-flight while another chat is queued**: User clicks Pause during a long `chrome_wait` while a second MCP client has a queued click -> Hub & extension MUST immediately abort the in-flight wait with `PAUSED_BY_USER`, reject the queued click with `PAUSED_BY_USER`, detach CDP, and remove overlays. *(Pinned in Task 2 & Task 4.)*
5. **Strict-CSP `chrome_evaluate` & React/Vue controlled inputs**: `chrome_evaluate` MUST execute through CDP `Runtime.evaluate` (never `executeScript` + `new Function`) so strict CSP sites succeed; `chrome_type` MUST use native HTMLInputElement/HTMLTextAreaElement value setters + `InputEvent`/`change` so framework controlled inputs retain typed values. *(Pinned in Task 5.)*

---

## File Structure

- `Cargo.toml`, `src/lib.rs`, `src/main.rs` — single binary crate `antigravity-chrome-bridge` (`mcp`, `hub`, `token` subcommands).
- `src/config.rs` — state directory resolution (`%LOCALAPPDATA%\antigravity-chrome-bridge`), `auth.json` token generation/loading, port resolution (`AGY_CHROME_BRIDGE_PORT`, default `9224`), `hub.pid` read/write.
- `src/protocol.rs` — shared JSON wire envelopes (`HubToExt`, `ExtToHub`, `ClientToHub`, `HubToClient`), `BridgeErrorCode`, `ExtensionStatus`.
- `src/hub.rs` — Axum HTTP/WS Hub (`/health`, `/ws/extension`, `/ws/client`), token + `Origin` auth, FIFO command queue, request correlation, timeout, pause/cancel propagation, idle shutdown.
- `src/spawn.rs` — detached background `hub` process launcher (`CREATE_NO_WINDOW | DETACHED_PROCESS` on Windows) + `/health` readiness polling.
- `src/tools.rs` — all 16 MCP tool definitions (JSON Schemas) and MCP result formatters (JSON text + `image` content block).
- `src/mcp.rs` — newline-delimited JSON-RPC 2.0 stdio MCP loop, auto-Hub startup, WS client bridge.
- `tests/hub_integration.rs`, `tests/mcp_e2e.rs` — Rust integration & end-to-end tests.
- `extension/manifest.json`, `extension/icons/*.png` — Chrome MV3 manifest & icons.
- `extension/shared/blocklist.js` — pure URL/domain blocklist matcher & tab/frame redaction helpers.
- `extension/shared/state.js` — `chrome.storage.local` schema defaults, settings persistence, 15-item activity log ring buffer.
- `extension/background/service_worker.js` — MV3 WS client, 20s ping heartbeat, `chrome.alarms` 1m watchdog, exponential reconnect, command router, Pause/Abort handling, toolbar badge.
- `extension/background/cdp.js` — on-demand `chrome.debugger` lifecycle (30s idle auto-detach), `Runtime.evaluate`, `Input.*`, `Page.captureScreenshot`, console/network ring buffers.
- `extension/background/dom_actions.js` — tab lifecycle, post-redirect blocklist check, `allFrames: true` snapshot aggregation, ref routing & iframe coordinate translation, hybrid screenshot dispatch.
- `extension/background/content_injected.js` — pure self-contained functions injected via `chrome.scripting.executeScript` (open Shadow DOM scanner, ref registry, controlled-input DOM actions, closed-Shadow-DOM active-tab overlay pill).
- `extension/popup/popup.html`, `extension/popup/popup.css`, `extension/popup/popup.js` — extension popup control center.
- `extension/tests/run_tests.html`, `extension/tests/run_headless_tests.ps1` — automated headless Chrome JS test harness.
- `plugin/plugin.json`, `plugin/mcp_config.json.template`, `plugin/assets/logo.svg`, `plugin/rules/AGENTS.md`, `plugin/skills/chrome-bridge/SKILL.md` — Antigravity plugin bundle source.
- `scripts/install-plugin.ps1`, `README.md` — build/install automation and user documentation.

---

### Task 1: Rust Toolchain Setup, Project Scaffold, Config & Wire Protocol

**Files:**
- Create: `Cargo.toml`
- Create: `src/lib.rs`
- Create: `src/config.rs`
- Create: `src/protocol.rs`
- Create: `docs/superpowers/specs/2026-12-10-chrome-bridge-design.md` *(already copied)*

**Interfaces:**
- Consumes: none.
- Produces:
  - `config::DEFAULT_PORT: u16 = 9224`
  - `config::VERSION: &str = env!("CARGO_PKG_VERSION")`
  - `config::AuthConfig { pub token: String, pub port: u16 }`
  - `config::default_state_dir() -> anyhow::Result<PathBuf>`
  - `config::load_or_create_auth(state_dir: &Path, port_override: Option<u16>) -> anyhow::Result<AuthConfig>`
  - `config::write_hub_pid(state_dir: &Path, pid: u32, port: u16, version: &str) -> anyhow::Result<()>`
  - `config::read_hub_pid(state_dir: &Path) -> Option<HubPidInfo>`
  - `protocol::BridgeErrorCode` (`PausedByUser`, `BlockedDomain`, `NotAllowed`, `ExtensionDisconnected`, `Timeout`, `InvalidParams`, `ExecutionError` — serialized as `SCREAMING_SNAKE_CASE`)
  - `protocol::BridgeError { pub code: BridgeErrorCode, pub message: String }`
  - `protocol::ExtensionState { pub connected: bool, pub paused: bool, pub access_mode: String, pub cdp_mode: String }`
  - `protocol::ClientToHub` (`Invoke { request_id, tool, params, timeout_ms }`, `Status { request_id }`)
  - `protocol::HubToClient` (`Result { request_id, ok, data, error }`, `StatusResult { request_id, version, extension: ExtensionState, clients: usize }`)
  - `protocol::HubToExt` (`Command { request_id, tool, params, timeout_ms }`, `Cancel { request_id }`, `Pong`)
  - `protocol::ExtToHub` (`Auth { token }`, `Hello { extension_version, paused, access_mode, cdp_mode }`, `StateUpdate { paused, access_mode, cdp_mode }`, `Result { request_id, ok, data, error }`, `Ping`)

- [ ] **Step 1: Install Rust (`rustup` + `x86_64-pc-windows-gnu` toolchain) and verify compilation works**

Run:
```powershell
winget install --id Rustlang.Rustup -e --accept-package-agreements --accept-source-agreements
$env:PATH = "$env:USERPROFILE\.cargo\bin;" + $env:PATH
rustup-init -y --default-host x86_64-pc-windows-gnu --default-toolchain stable --profile minimal
rustc --version; cargo --version
```
*(If `x86_64-pc-windows-gnu` linking needs an external MinGW toolchain on this host, install `winget install --id MartinStorsjo.LLVM-MinGW.UCRT -e --accept-package-agreements --accept-source-agreements` and confirm a dummy `cargo check` links cleanly.)*
Expected: `rustc` and `cargo` print stable `x86_64-pc-windows-gnu` version info.

- [ ] **Step 2: Initialize Git repo and create `Cargo.toml` with pure-Rust dependencies**

Initialize git in `%USERPROFILE%\.gemini\antigravity\scratch\antigravity-chrome-bridge` with `.gitignore` (`/target`, `*.log`).
`Cargo.toml` defines package `antigravity-chrome-bridge` (`version = "0.1.0"`, `edition = "2021"`) with dependencies: `tokio` (`full`), `axum` (`ws`), `tokio-tungstenite`, `futures-util`, `serde` (`derive`), `serde_json`, `rand`, `uuid` (`v4`), `anyhow`, `tracing`, `tracing-subscriber` (`env-filter`), and dev-dependency `tempfile`. No OpenSSL or `ring`.

- [ ] **Step 3: Write failing unit tests for `config` and `protocol` in `src/config.rs` and `src/protocol.rs`**

```rust
// src/config.rs #[cfg(test)]
#[test]
fn load_or_create_auth_generates_64_hex_token_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let first = load_or_create_auth(dir.path(), None).unwrap();
    assert_eq!(first.token.len(), 64);
    assert!(first.token.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(first.port, DEFAULT_PORT);
    let second = load_or_create_auth(dir.path(), None).unwrap();
    assert_eq!(first.token, second.token);
}

#[test]
fn port_override_beats_stored_port_without_overwriting_token() {
    let dir = tempfile::tempdir().unwrap();
    let first = load_or_create_auth(dir.path(), None).unwrap();
    let overridden = load_or_create_auth(dir.path(), Some(19224)).unwrap();
    assert_eq!(overridden.port, 19224);
    assert_eq!(overridden.token, first.token);
}

// src/protocol.rs #[cfg(test)]
#[test]
fn bridge_error_code_serializes_screaming_snake_case() {
    assert_eq!(serde_json::to_string(&BridgeErrorCode::PausedByUser).unwrap(), "\"PAUSED_BY_USER\"");
    assert_eq!(serde_json::to_string(&BridgeErrorCode::BlockedDomain).unwrap(), "\"BLOCKED_DOMAIN\"");
    assert_eq!(serde_json::to_string(&BridgeErrorCode::ExtensionDisconnected).unwrap(), "\"EXTENSION_DISCONNECTED\"");
}

#[test]
fn hub_and_ext_envelopes_round_trip_tagged_by_type() {
    let cmd = HubToExt::Command {
        request_id: "req-1".into(),
        tool: "chrome_click".into(),
        params: serde_json::json!({ "ref": "e1" }),
        timeout_ms: 30_000,
    };
    let json = serde_json::to_value(&cmd).unwrap();
    assert_eq!(json["type"], "command");
    assert_eq!(json["request_id"], "req-1");
    let decoded: HubToExt = serde_json::from_value(json).unwrap();
    assert_eq!(decoded, cmd);
}
```

- [ ] **Step 4: Run tests to verify they fail**

Run: `cargo test --lib`
Expected: FAIL (missing `config` / `protocol` implementations).

- [ ] **Step 5: Implement `src/lib.rs`, `src/config.rs`, and `src/protocol.rs`**

- `src/config.rs`: use `rand::RngCore` (`OsRng` / `rng()`) for 32 random bytes -> 64 lowercase hex chars; atomic temp-file-then-rename write for `auth.json` and `hub.pid`; read `AGY_CHROME_BRIDGE_PORT` helper `resolve_port_override() -> Option<u16>`.
- `src/protocol.rs`: `#[serde(tag = "type", rename_all = "snake_case")]` for all 4 envelope enums; `PartialEq` + `Debug` + `Clone` derives for testing.

- [ ] **Step 6: Run tests to verify they pass**

Run: `cargo test --lib`
Expected: PASS (all unit tests green).

- [ ] **Step 7: Commit**

```powershell
git add .gitignore Cargo.toml docs/ src/lib.rs src/config.rs src/protocol.rs
git commit -m "feat: scaffold Rust crate with config and wire protocol"
```

---

### Task 2: Local WebSocket Hub & Windows Detached Spawner (`src/hub.rs`, `src/spawn.rs`)

**Files:**
- Create: `src/hub.rs`
- Create: `src/spawn.rs`
- Modify: `src/lib.rs`
- Test: `tests/hub_integration.rs`

**Interfaces:**
- Consumes: `config::{AuthConfig, write_hub_pid, read_hub_pid, VERSION}`, `protocol::{BridgeError, BridgeErrorCode, ClientToHub, ExtToHub, ExtensionState, HubToClient, HubToExt}`.
- Produces:
  - `hub::HubOptions { pub bind_addr: SocketAddr, pub token: String, pub idle_shutdown: Option<Duration>, pub state_dir: Option<PathBuf> }`
  - `hub::HubHandle { pub addr: SocketAddr, pub shutdown_tx: oneshot::Sender<()>, pub join: JoinHandle<anyhow::Result<()>> }`
  - `hub::start_hub(opts: HubOptions) -> anyhow::Result<HubHandle>`
  - `hub::run_hub_blocking(opts: HubOptions) -> anyhow::Result<()>`
  - `spawn::check_health(port: u16) -> Option<HealthResponse>`
  - `spawn::ensure_hub_running(state_dir: &Path, port: u16, exe_path: &Path) -> anyhow::Result<HealthResponse>`

- [ ] **Step 1: Write failing integration tests in `tests/hub_integration.rs`**

Tests must assert:
1. `health_endpoint_reports_state_without_leaking_token` — `GET /health` returns HTTP 200 JSON with `status == "ok"`, `extension_connected == false`, and response body does NOT contain the token string.
2. `extension_ws_rejects_bad_token_and_non_extension_origin` — connecting to `/ws/extension` with `Origin: https://evil.example` (even with the valid token) fails HTTP 403; connecting with `Origin: chrome-extension://abcdef` and wrong token fails HTTP 401/403; connecting with `Origin: chrome-extension://abcdef` and valid token succeeds and flips `/health` `extension_connected` to `true`.
3. `client_ws_rejects_browser_origin_and_missing_bearer` — `/ws/client` with `Origin: https://evil.example` + valid `Authorization: Bearer <token>` fails HTTP 403; missing Bearer fails 401; valid Bearer without `Origin` succeeds.
4. `concurrent_clients_serialize_commands_fifo_and_correlate_responses` — two MCP clients send commands concurrently; mock extension verifies command #2 is not dispatched until command #1 resolves, and each client receives its own correlated `request_id` response.
5. `pause_state_update_immediately_aborts_inflight_and_queued_commands` — Client 1 sends a slow command (`chrome_wait`), Client 2 queues `chrome_click`; mock extension sends `ExtToHub::StateUpdate { paused: true, ... }`; Hub sends `HubToExt::Cancel` for the in-flight request AND immediately returns `BridgeErrorCode::PausedByUser` to BOTH Client 1 and Client 2.
6. `command_timeout_returns_timeout_error_and_sends_cancel` — command with `timeout_ms: 150` against unresponsive mock extension returns `BridgeErrorCode::Timeout` and sends `HubToExt::Cancel` to extension.
7. `new_extension_connection_replaces_stale_one` — second authenticated extension WS cleanly replaces first and receives subsequent commands.

- [ ] **Step 2: Run integration tests to verify they fail**

Run: `cargo test --test hub_integration`
Expected: FAIL (missing `hub` module).

- [ ] **Step 3: Implement `src/hub.rs` and `src/spawn.rs`**

- `src/hub.rs`:
  - Axum router with `GET /health`, `GET /ws/extension`, `GET /ws/client`.
  - `/ws/extension` validates `Origin` header begins with `"chrome-extension://"` (strictly required) AND validates token (from `?token=` query param, or via first `ExtToHub::Auth { token }` message within 5s before upgrading session to authenticated).
  - `/ws/client` rejects any request carrying an `Origin` header (anti-CSWSH) and requires `Authorization: Bearer <token>` matching constant-time byte comparison.
  - Shared `HubState` protected by `tokio::sync::Mutex`: active extension sender (`ext_id`, `mpsc::UnboundedSender<HubToExt>`), `ExtensionState`, FIFO queue (`tokio::sync::Mutex<()>` command gate + pending map for cancellation), active client count.
  - On `ExtToHub::StateUpdate { paused: true, .. }`: broadcast `Cancel` to active command, drain/abort all pending & queued waiters with `BridgeErrorCode::PausedByUser`.
  - When extension disconnects mid-command: abort active & queued commands with `BridgeErrorCode::ExtensionDisconnected`.
  - Idle shutdown watchdog task (when `idle_shutdown` is `Some(d)`): if `extension_connected == false && clients == 0` continuously for `d`, trigger graceful shutdown.
- `src/spawn.rs`:
  - `check_health(port)`: plain `tokio::net::TcpStream` HTTP/1.1 `GET /health` parser (zero extra HTTP client crate needed!).
  - `ensure_hub_running(state_dir, port, exe_path)`: checks `check_health(port)`; if `None`, cleans stale `hub.pid` if present, spawns `exe_path` with arg `"hub"` and `#[cfg(windows)] CommandExt::creation_flags(0x08000000 | 0x00000008)` (`CREATE_NO_WINDOW | DETACHED_PROCESS`), stdio redirected to null, then polls `check_health(port)` every 50ms up to 3s.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test hub_integration`
Expected: PASS (all 7 integration tests green).

- [ ] **Step 5: Commit**

```powershell
git add src/lib.rs src/hub.rs src/spawn.rs tests/hub_integration.rs
git commit -m "feat: implement WebSocket hub with CSWSH auth, FIFO queue, and pause abort"
```

---

### Task 3: MCP Tool Registry, Stdio Server & CLI (`src/tools.rs`, `src/mcp.rs`, `src/main.rs`)

**Files:**
- Create: `src/tools.rs`
- Create: `src/mcp.rs`
- Create: `src/main.rs`
- Modify: `src/lib.rs`
- Test: `tests/mcp_e2e.rs`

**Interfaces:**
- Consumes: `config::*`, `protocol::*`, `hub::*`, `spawn::*`.
- Produces:
  - `tools::tool_definitions() -> Vec<serde_json::Value>` (exact 16 tools from spec Section 5.4: `chrome_status`, `chrome_list_tabs`, `chrome_open_tab`, `chrome_activate_tab`, `chrome_close_tab`, `chrome_navigate`, `chrome_get_page_state`, `chrome_screenshot`, `chrome_click`, `chrome_type`, `chrome_press_key`, `chrome_select_option`, `chrome_scroll`, `chrome_wait`, `chrome_evaluate`, `chrome_console_network`)
  - `tools::format_tool_result(tool: &str, data: serde_json::Value) -> serde_json::Value` (returns MCP `content` array; for `chrome_screenshot`, emits `{ "type": "image", "data": base64, "mimeType": mime }` + metadata text block)
  - `tools::format_tool_error(err: &BridgeError) -> serde_json::Value` (`isError: true` with structured text + actionable hint on `EXTENSION_DISCONNECTED` / `PAUSED_BY_USER`)
  - `mcp::serve_mcp_io<R, W>(reader: R, writer: W, hub_port: u16, token: String) -> anyhow::Result<()>`
  - CLI binary `antigravity-chrome-bridge.exe` supporting:
    - `mcp` *(default when invoked with no args or `mcp`)*
    - `hub`
    - `token` *(prints token + port to stdout)*

- [ ] **Step 1: Write failing end-to-end tests in `tests/mcp_e2e.rs`**

Tests must assert:
1. `mcp_initialize_and_tools_list_exposes_all_16_tools` — sends JSON-RPC `initialize`, `notifications/initialized`, `tools/list`; verifies `protocolVersion`, `serverInfo.name == "antigravity-chrome-bridge"`, and exact set of 16 tool names.
2. `mcp_chrome_status_works_when_extension_disconnected_and_other_tools_return_actionable_error` — calls `chrome_status` (succeeds with `extension.connected == false`) and `chrome_list_tabs` (returns `isError: true` mentioning `EXTENSION_DISCONNECTED`).
3. `mcp_chrome_screenshot_returns_native_mcp_image_block` — mock extension returns `{ base64: "iVBORw0...", mime_type: "image/jpeg", width: 1280, height: 720, tab_id: 7 }`; verifies MCP result has `isError: false`, an element with `type == "image"` and `mimeType == "image/jpeg"`, plus text metadata.
4. `mcp_forwards_tool_calls_and_propagates_paused_and_blocked_errors` — verifies `chrome_click` round-trip success and `PAUSED_BY_USER` / `BLOCKED_DOMAIN` error formatting.
5. `stale_hub_pid_recovers_by_spawning_fresh_hub` — writes a bogus dead PID to `hub.pid` in a temp state dir, verifies `ensure_hub_running` cleanly starts a live Hub binary (or test binary) and `/health` succeeds within 3s.

- [ ] **Step 2: Run E2E tests to verify they fail**

Run: `cargo test --test mcp_e2e`
Expected: FAIL (missing `tools` and `mcp` modules).

- [ ] **Step 3: Implement `src/tools.rs`, `src/mcp.rs`, and `src/main.rs`**

- `src/tools.rs`: exact JSON Schemas for all 16 tools matching Section 5.4 parameter names/types (`tab_id`, `ref`, `selector`, `trusted`, `full_page`, `format`, `quality`, etc.); `chrome_wait` timeout clamped to `120_000` ms, default `30_000` ms.
- `src/mcp.rs`:
  - Reads newline-delimited JSON-RPC 2.0 requests from `AsyncBufRead` (`stdin`), writes newline-delimited JSON-RPC 2.0 responses to `AsyncWrite` (`stdout`) + flush after every line.
  - Supports `initialize` (echoing compatible protocol version `2024-11-05` / `2025-03-26`), `notifications/initialized` (no response), `ping`, `tools/list`, `tools/call`.
  - Connects lazily (and reconnects automatically if the Hub restarted) to `ws://127.0.0.1:<port>/ws/client` with `Authorization: Bearer <token>`.
  - `chrome_status` queries `ClientToHub::Status`; all other known tools send `ClientToHub::Invoke`. Unknown tool returns JSON-RPC `-32602` / `isError: true`.
- `src/main.rs`: parses first CLI arg (`mcp` default, `hub`, `token`, `--help`); initializes `tracing_subscriber` writing strictly to `std::io::stderr`; in `mcp` mode calls `spawn::ensure_hub_running` before `mcp::serve_mcp_io`.

- [ ] **Step 4: Run full Rust test suite**

Run: `cargo test`
Expected: PASS (unit + hub integration + mcp E2E tests all green).

- [ ] **Step 5: Commit**

```powershell
git add src/lib.rs src/tools.rs src/mcp.rs src/main.rs tests/mcp_e2e.rs
git commit -m "feat: add 16 MCP tools, stdio JSON-RPC server, and CLI subcommands"
```

---

### Task 4: Chrome Extension Core — Manifest, Icons, Blocklist, State & WebSocket Service Worker

**Files:**
- Create: `extension/manifest.json`
- Create: `extension/icons/icon16.png`, `icon32.png`, `icon48.png`, `icon128.png`
- Create: `extension/shared/blocklist.js`
- Create: `extension/shared/state.js`
- Create: `extension/background/service_worker.js`
- Test: `extension/tests/run_tests.html`
- Test: `extension/tests/run_headless_tests.ps1`

**Interfaces:**
- Consumes: Hub WebSocket wire protocol (`HubToExt`, `ExtToHub` from Task 1/2).
- Produces:
  - `blocklist.js`:
    - `BUILTIN_BLOCKED_PATTERNS: string[]` (`chrome://*`, `chrome-extension://*`, `edge://*`, `about:*`, `devtools://*`, `view-source:*`, `chromewebstore.google.com`)
    - `isUrlBlocked(url: string, userPatterns: string[]) -> boolean`
    - `redactTabForAgent(tab: ChromeTab, opts: { userBlocked: string[], accessMode: 'all'|'allowed_only', allowedTabIds: Set<number> }) -> TabSummary`
  - `state.js`:
    - `DEFAULT_SETTINGS` (`{ port: 9224, token: '', paused: false, accessMode: 'all', cdpMode: 'hybrid', blockedDomains: [] }`)
    - `loadSettings()`, `saveSettings(patch)`, `appendActivity(entry)` (capped at 15 entries), `getActivityLog()`
  - `service_worker.js`:
    - Manages WS connection (`ws://127.0.0.1:<port>/ws/extension?token=...`), 20s ping timer, `chrome.alarms` 1-min reconnect watchdog, exponential backoff (`1s->2s->5s->10s`), unified `setPaused(bool)` that aborts in-flight `AbortController` + detaches CDP + removes overlays + notifies Hub (`state_update`), toolbar badge updates (`ON`/`ACT`/`PAUSE`/`OFF`), and popup runtime messaging (`get_status`, `update_settings`, `toggle_pause`, `allow_tab`, `revoke_tab`, `reconnect`).

- [ ] **Step 1: Create `extension/tests/run_headless_tests.ps1` and failing tests in `extension/tests/run_tests.html`**

`run_headless_tests.ps1` runs `C:\Program Files\Google\Chrome\Application\chrome.exe --headless=new --disable-gpu --allow-file-access-from-files --dump-dom <url>` (served over a one-shot local Python `http.server` on an ephemeral port so ES modules load cleanly with zero CORS issues!) and fails non-zero unless `#test-results[data-status="PASS"]`.

Tests in `extension/tests/run_tests.html` assert:
1. `isUrlBlocked` returns `true` for `chrome://settings`, `chrome-extension://xyz/popup.html`, `about:blank`, `devtools://devtools/bundled`, `https://chromewebstore.google.com/detail/abc`, and user wildcard `*.bank.com` matching `https://my.bank.com/login` AND `https://bank.com/`.
2. `isUrlBlocked` returns `false` for `https://github.com/org/repo`, `https://mybank.com` (must not falsely match `*.bank.com`), and `http://localhost:3000`.
3. `redactTabForAgent` redacts `url` and `title` to `"[blocked]"` with `blocked: true` for blocked URLs; in `allowed_only` mode redacts non-allowed tabs to `"[not allowed]"` with `allowed: false`; preserves full `url`/`title` for allowed non-blocked tabs.
4. Activity ring buffer keeps exactly the newest 15 entries in reverse-chronological order.
5. `extension/manifest.json` validates required MV3 fields (`manifest_version === 3`, permissions include `tabs`, `scripting`, `storage`, `alarms`, `debugger`, background `type: "module"`, zero unsafe CSP).

- [ ] **Step 2: Run headless test harness to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1`
Expected: FAIL (missing `blocklist.js`, `state.js`, `manifest.json`).

- [ ] **Step 3: Implement manifest, icons, `blocklist.js`, `state.js`, and `service_worker.js`**

- Generate crisp PNG icons (`16`, `32`, `48`, `128`) via a tiny build helper (Python stdlib `zlib`/`struct` PNG writer or SVG rasterization — committed as real binary PNG assets in `extension/icons/`).
- `extension/shared/blocklist.js`: pure ES module with safe `new URL()` parsing, scheme prefix checks, and proper wildcard-domain matching (`*.example.com` matches `example.com` and `a.b.example.com`, NOT `evil-example.com`).
- `extension/shared/state.js`: wraps `chrome.storage.local` with safe fallback when tested outside Chrome extension context.
- `extension/background/service_worker.js`: imports `blocklist.js`, `state.js`, and stubs/hooks for `dom_actions.js` and `cdp.js`; maintains `currentAbortController` so `setPaused(true)` immediately aborts any active command, sends `{ type: "state_update", paused: true, ... }` to Hub, detaches CDP, removes active overlays, and flips badge to `PAUSE`. Also tracks `createdByAgentTabIds` and `userAllowedTabIds` for `Allowed Tabs Only` mode.

- [ ] **Step 4: Run headless test harness to verify tests pass**

Run: `powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1`
Expected: PASS (all Task 4 assertions green).

- [ ] **Step 5: Commit**

```powershell
git add extension/manifest.json extension/icons/ extension/shared/ extension/background/service_worker.js extension/tests/
git commit -m "feat: add MV3 extension core, blocklist redaction, state, and WS service worker"
```

---

### Task 5: Chrome Extension Automation Engine — Hybrid DOM/Shadow-DOM/Iframes, On-Demand CDP & Overlay

**Files:**
- Create: `extension/background/content_injected.js`
- Create: `extension/background/cdp.js`
- Create: `extension/background/dom_actions.js`
- Modify: `extension/background/service_worker.js` *(wire `dispatchCommand` to `dom_actions.js` + `cdp.js`)*
- Modify: `extension/tests/run_tests.html` *(add DOM scanner, Shadow DOM, controlled input, iframe rect translation, and overlay isolation tests)*

**Interfaces:**
- Consumes: `blocklist.js`, `state.js`, `AbortSignal` from `service_worker.js`.
- Produces:
  - `cdp.js`:
    - `attachIfNeeded(tabId, reason)` (attaches `chrome.debugger` v1.3, tracks per-tab 30s idle timer, listens to `onDetach`/`onEvent`)
    - `detachTab(tabId)`, `detachAll()`
    - `evaluateJs(tabId, expression)` (`Runtime.evaluate` with `awaitPromise: true, returnByValue: true`)
    - `dispatchTrustedClick(tabId, x, y, button, clickCount)`
    - `dispatchTrustedType(tabId, text)` (`Input.insertText` + optional Enter `Input.dispatchKeyEvent`)
    - `dispatchTrustedKey(tabId, keySpec)`
    - `captureScreenshotCdp(tabId, { fullPage, format, quality })`
    - `handleConsoleNetwork(tabId, { action, limit })` (`start`|`read`|`stop`|`clear`, 200-entry bounded ring buffer per tab)
  - `content_injected.js`:
    - `scanFrameState(options)` (recursive open Shadow DOM + interactive elements + clean text extraction + page-scoped `Map` ref registry)
    - `performFrameAction(actionPayload)` (`click`, `type` via native `HTMLInputElement`/`HTMLTextAreaElement` value setters + `InputEvent`/`change`, `press_key`, `select_option`, `scroll`, `check_wait_condition`)
    - `showControlOverlay()`, `hideControlOverlay()`, `setOverlayVisibilityForScreenshot(hidden)` (closed Shadow DOM host `#__agy_chrome_bridge_overlay__`, glowing border + `Antigravity active · [Pause]` pill messaging `chrome.runtime.sendMessage({ type: 'toggle_pause', paused: true })`)
  - `dom_actions.js`:
    - `executeTool(tool, params, ctx)` implementing all 15 browser tools (all tools except Hub-handled `chrome_status`), with:
      - Pre-check blocklist + `Allowed Tabs Only` gating on target tab & URLs.
      - Post-navigation redirect blocklist check (`chrome_open_tab`, `chrome_navigate`) returning `BLOCKED_DOMAIN` while leaving user's tab open.
      - `allFrames: true` aggregation for `chrome_get_page_state` (skipping blocked frames), unified sequential refs `e1..eN`, per-tab routing map `(tabId, snapshotId, ref) -> { frameId, localRef, topRect }` with iframe offset translation `translateFrameRect(rect, frameOffset)`.
      - `chrome_screenshot`: hides overlay briefly, uses `captureVisibleTab` for active tab in visible window when `!full_page && cdpMode !== 'always'`, otherwise escalates to `cdp.captureScreenshotCdp`.
      - `chrome_wait`: polling loop checking `ctx.signal.aborted` every 150ms so Pause aborts immediately.

- [ ] **Step 1: Add failing DOM/Shadow-DOM/overlay/iframe-translation tests to `extension/tests/run_tests.html`**

Tests assert:
1. `scanFrameState` discovers interactive elements inside nested **open Shadow DOM** roots alongside light DOM elements, skips hidden/`display:none` elements, ignores the bridge's own overlay host, and assigns sequential local refs.
2. `performFrameAction({ kind: 'type', ... })` on an `<input>` whose native value descriptor is spied on invokes the prototype setter and fires both `input` and `change` events (proving React/Vue controlled-input compatibility).
3. `translateFrameRect({ x: 10, y: 20, width: 100, height: 30 }, { x: 50, y: 80 })` produces `{ x: 60, y: 100, width: 100, height: 30 }`.
4. `showControlOverlay()` mounts a **closed** Shadow DOM (`el.shadowRoot === null`) that is excluded from `scanFrameState` text & element results, and `hideControlOverlay()` removes it cleanly.
5. `checkRedirectPolicy(finalUrl, blockedDomains)` flags redirects onto blocked domains with `BLOCKED_DOMAIN`.

- [ ] **Step 2: Run headless test harness to verify new tests fail**

Run: `powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1`
Expected: FAIL (missing `content_injected.js` / `dom_actions.js` helpers).

- [ ] **Step 3: Implement `content_injected.js`, `cdp.js`, `dom_actions.js`, and wire into `service_worker.js`**

- Keep `content_injected.js` functions strictly self-contained (zero outer closures) so `chrome.scripting.executeScript({ func, args })` serializes them cleanly AND they can be imported as ES module functions in tests!
- In `cdp.js`: handle `chrome.debugger.onDetach` cleanly (clear session state without throwing), honor `Always CDP` mode (skip 30s auto-detach), and auto-detach after 30s idle in Hybrid mode unless console/network capture is active.
- In `dom_actions.js`: enforce `ctx.signal.aborted` before and during async waits; record every command in `appendActivity()`; manage overlay auto-fade timer (8s after last command on that tab).

- [ ] **Step 4: Run headless test harness to verify all tests pass**

Run: `powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1`
Expected: PASS (all Task 4 + Task 5 assertions green).

- [ ] **Step 5: Commit**

```powershell
git add extension/background/ extension/tests/
git commit -m "feat: add hybrid DOM/Shadow-DOM/iframe automation engine, on-demand CDP, and active overlay"
```

---

### Task 6: Chrome Extension Popup Control Center UI (`extension/popup/`)

**Files:**
- Create: `extension/popup/popup.html`
- Create: `extension/popup/popup.css`
- Create: `extension/popup/popup.js`
- Modify: `extension/tests/run_tests.html` *(add popup rendering, CSP, and control-wiring tests)*

**Interfaces:**
- Consumes: `service_worker.js` runtime messages (`get_status`, `update_settings`, `toggle_pause`, `allow_tab`, `revoke_tab`, `reconnect`), `blocklist.js::BUILTIN_BLOCKED_PATTERNS`.
- Produces: complete MV3 popup UI registered in `manifest.json` (`action.default_popup: "popup/popup.html"`).

- [ ] **Step 1: Add failing popup UI & CSP tests to `extension/tests/run_tests.html`**

Tests assert:
1. `popup.html` contains zero inline `<script>` bodies and zero inline `on*=` attributes (strict MV3 CSP compliance).
2. All required control elements exist: `#status-badge`, `#pause-btn`, `#port-input`, `#token-input`, `#save-connect-btn`, `#access-mode-select`, `#allow-tab-btn`, `#cdp-mode-select`, `#blocked-domains-input`, `#save-blocklist-btn`, `#activity-list`.
3. `parseBlockedDomainsInput("  *.bank.com \n\n passwords.google.com  ")` returns `["*.bank.com", "passwords.google.com"]`.

- [ ] **Step 2: Run headless test harness to verify new tests fail**

Run: `powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1`
Expected: FAIL (missing `popup.html` / `popup.js`).

- [ ] **Step 3: Implement `popup.html`, `popup.css`, and `popup.js`**

- Clean, compact 360px dark/light-adaptive control panel:
  - Header with connection indicator (`Connected` / `Disconnected` / `Paused`) + prominent **Pause / Resume** button.
  - Connection card: Hub port (`9224`) + masked Auth Token input (show/hide toggle) + `Save & Reconnect` button.
  - Safety & Mode card: Access Mode (`All Tabs` default vs `Allowed Tabs Only`, showing `Allow / Revoke current tab` button when `Allowed Tabs Only` is active) + Automation Mode (`Hybrid (Quiet)` default vs `Always CDP`).
  - Blocked Domains card: newline-separated custom domains editor + `Save` + `Clear custom` (shows note that built-in `chrome://`, `chrome-extension://`, Web Store are always blocked).
  - Recent Activity card: last 15 actions with timestamp, tool name, tab domain, and status badge (`OK` / `PAUSED` / `BLOCKED` / `ERR`).

- [ ] **Step 4: Run headless test harness to verify all tests pass**

Run: `powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1`
Expected: PASS (all extension tests green).

- [ ] **Step 5: Commit**

```powershell
git add extension/popup/ extension/tests/
git commit -m "feat: add Chrome extension popup control center UI"
```

---

### Task 7: Antigravity Plugin Bundle, Install Script, Release Build & End-to-End Verification

**Files:**
- Create: `plugin/plugin.json`
- Create: `plugin/mcp_config.json.template`
- Create: `plugin/assets/logo.svg`
- Create: `plugin/rules/AGENTS.md`
- Create: `plugin/skills/chrome-bridge/SKILL.md`
- Create: `scripts/install-plugin.ps1`
- Create: `README.md`
- Install target: `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\*`

**Interfaces:**
- Consumes: compiled `target/release/antigravity-chrome-bridge.exe` from Tasks 1–3, `extension/` from Tasks 4–6.
- Produces:
  - Installed Antigravity plugin `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\` containing `plugin.json`, `mcp_config.json` (with absolute `bin/antigravity-chrome-bridge.exe` path), `assets/logo.svg`, `bin/antigravity-chrome-bridge.exe`, `rules/AGENTS.md`, `skills/chrome-bridge/SKILL.md`.
  - Ready-to-load unpacked Chrome extension at `%USERPROFILE%\.gemini\antigravity\scratch\antigravity-chrome-bridge\extension\`.

- [ ] **Step 1: Author plugin bundle files (`plugin/*`) and `README.md`**

- `plugin/plugin.json`: strictly documented top-level fields (`name: "chrome-bridge"`, `displayName: "Chrome Bridge"`, `version: "0.1.0"`, `description`, `logo: "assets/logo.svg"`, 3 `suggestedPrompts`).
- `plugin/assets/logo.svg`: 128x128 square SVG with transparent background, high-contrast dual-theme vector emblem, ~10% margin.
- `plugin/rules/AGENTS.md`: concise always-on rules (prefer `chrome-bridge` MCP tools when connected and user asks to use Chrome / live websites / logged-in apps; check `chrome_status` first; respect `PAUSED_BY_USER` and `BLOCKED_DOMAIN` immediately without workarounds; never bypass CAPTCHAs/MFA/payments — ask user to complete directly in Chrome).
- `plugin/skills/chrome-bridge/SKILL.md`: detailed snapshot-first workflow (`chrome_list_tabs`/`chrome_open_tab` -> `chrome_get_page_state` -> `chrome_click`/`chrome_type` by ref -> verify via state/screenshot), when to pass `trusted: true` or use `chrome_console_network`, troubleshooting disconnected/paused extension.
- `plugin/mcp_config.json.template`: `{ "mcpServers": { "chrome-bridge": { "command": "__EXE_PATH__", "args": ["mcp"] } } }`.
- `scripts/install-plugin.ps1`: builds `cargo build --release`, stops any existing `antigravity-chrome-bridge` hub cleanly if binary is locked before overwriting, copies plugin bundle + release `.exe` to `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\`, resolves `__EXE_PATH__` with JSON-escaped absolute path, runs `antigravity-chrome-bridge.exe token` to initialize/display the auth token, and prints clear next steps for loading `extension/` in Chrome.
- `README.md`: architecture overview, 3-step Chrome setup (`chrome://extensions` -> Developer mode -> Load unpacked `extension/` -> paste token from `antigravity-chrome-bridge.exe token`), safety features, rebuilding instructions.

- [ ] **Step 2: Build release binary and run `scripts/install-plugin.ps1`**

Run: `powershell -ExecutionPolicy Bypass -File scripts/install-plugin.ps1`
Expected: Release build succeeds, plugin files + `.exe` installed at `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\`, auth token printed.

- [ ] **Step 3: Verify installed `.exe` live (MCP stdio handshake + Hub `/health`) and all test suites**

Run:
1. `cargo test` -> all Rust unit, hub integration, and MCP E2E tests PASS.
2. `powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1` -> all Chrome extension headless tests PASS.
3. Pipe `initialize` + `tools/list` + `chrome_status` JSON-RPC lines directly into `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\bin\antigravity-chrome-bridge.exe mcp` -> confirm valid JSON-RPC responses on stdout, 16 tools returned, Hub auto-spawned, `GET http://127.0.0.1:9224/health` returns `status: "ok"`.

- [ ] **Step 4: Verify Antigravity live plugin discovery (`GetAllPlugins`)**

Run Step 0 PowerShell `GetAllPlugins` filtered query and confirm:
- `name: "chrome-bridge"`, `dir: "chrome-bridge"`, `disabled: False`, `skills: ["chrome-bridge"]`, `mcp: ["chrome-bridge"]`, `rules` includes `AGENTS.md`.

- [ ] **Step 5: Commit final changes**

```powershell
git add plugin/ scripts/ README.md docs/
git commit -m "feat: add Antigravity chrome-bridge plugin bundle, installer, and docs"
```
