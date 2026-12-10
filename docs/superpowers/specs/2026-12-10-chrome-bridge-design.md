# Design Document: Antigravity Chrome Bridge

**Date:** 2026-12-10
**Status:** Ready for Approval
**Target Platform:** Windows (x86_64)
**Project Source Path:** `%USERPROFILE%\.gemini\antigravity\scratch\antigravity-chrome-bridge`
**Installed Plugin Path:** `%USERPROFILE%\.gemini\config\plugins\chrome-bridge`

---

## 1. Intent & Why

The user wants Antigravity to control their everyday Google Chrome browser the same way it uses its built-in browser — keeping all open tabs, cookies, profiles, and existing logins intact, without launching a separate clean browser or restarting Chrome with remote-debugging flags.

The solution consists of two coordinated parts:
1. **Antigravity Plugin (`chrome-bridge`)**: a compiled native Rust executable (`.exe`) providing an MCP server and local WebSocket hub, bundled with `plugin.json`, `mcp_config.json`, `rules/AGENTS.md`, `skills/chrome-bridge/SKILL.md`, and `assets/logo.svg`.
2. **Chrome Extension (Manifest V3)**: an unpacked extension loaded into the user's Chrome that connects to the local Rust hub, executes browser commands, and provides clear visual feedback and instant user safety controls.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- **Built-in-browser-like capability in real Chrome**: list/open/activate/close tabs; navigate/back/forward/reload; read structured page state (readable text + numbered interactive element refs `e1`, `e2`, ...); capture screenshots (viewport and optional full-page); click, type, press keys, select dropdowns, hover, scroll, wait for selectors/text, evaluate JS; inspect console logs and network requests on demand.
- **Full tab access with immediate user control (Option 1)**: by default Antigravity can view and operate on any non-blocked tab, while Chrome clearly shows when Antigravity is controlling a tab (viewport border + floating status pill with Pause/Stop) and offers a master Pause/Resume switch, an optional "Allowed Tabs Only" mode toggle, and a configurable blocked-domains list in the popup.
- **Multi-chat support**: multiple concurrent Antigravity conversations (multiple MCP stdio server processes) share a single Chrome connection cleanly without port conflicts.
- **Native Rust runtime**: single compiled Windows `.exe` with zero external runtime dependencies (no Python or Node.js required at runtime).
- **Zero-registry Chrome setup**: load unpacked extension in `chrome://extensions`, paste/confirm the auth token once, and connect.

### Non-Goals
- No Chrome side-panel chat UI for conversing with Antigravity inside Chrome.
- No Chrome Web Store publishing pipeline or Windows Registry Native Messaging host installation.
- No bypassing CAPTCHAs, anti-bot gates, payment flows, or Chrome's built-in protected pages (`chrome://`, `chrome-extension://`, Chrome Web Store).
- No macOS/Linux packaging in v1 (core Rust code remains platform-clean, with Windows process-detachment helpers guarded by `#[cfg(windows)]`).

### Anti-Goals (Failure Modes to Avoid)
- Showing Chrome's persistent yellow `"started debugging this browser"` infobar during ordinary browsing, reading, scrolling, or DOM interaction.
- Port collisions or dropped connections when a second Antigravity chat spawns another MCP process.
- Silent agent actions with no visual indicator or no instant way for the user to stop/pause control.
- Fragile MV3 service worker disconnects that require manually reloading the extension.
- Localhost security holes (e.g., allowing arbitrary web pages to connect to the local WebSocket hub via Cross-Site WebSocket Hijacking).

---

## 3. Constraints & Environment

- **OS & Shell**: Windows x86_64, Windows PowerShell 5.1.
- **Rust Toolchain**: Not currently installed on the machine (`winget` is available). Per user decision, Rust will be installed during setup via `rustup` using the lightweight `x86_64-pc-windows-gnu` toolchain (plus `MartinStorsjo.LLVM-MinGW.UCRT` via `winget` if an external linker is needed, avoiding multi-GB Visual Studio C++ Build Tools).
- **Crate Selection Constraint**: Use pure-Rust crates (`tokio`, `tokio-tungstenite`, `serde`, `serde_json`, `axum` or `hyper`, `rand`, `uuid`, `tracing`) without C/OpenSSL build dependencies (`ring`, `openssl-sys`) so compilation on `x86_64-pc-windows-gnu` is fast and trouble-free.
- **Antigravity Plugin Constraints**:
  - Plugin directory: `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\` (checked against installed plugins; no `name` collision).
  - `plugin.json` contains only supported top-level keys (`name`, `displayName`, `version`, `description`, `logo`, `suggestedPrompts`).
  - `mcp_config.json` uses Stdio transport and namespaces the server key as `"chrome-bridge"`.
  - No manual edits to `~/.gemini/config/config.json`; plugin discovery is live and managed via `customization://chrome-bridge`.

---

## 4. Approaches Considered

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **A. Local WebSocket Hub (Rust) + Hybrid MV3 Extension (DOM + on-demand CDP)** | Single Rust binary runs both `mcp` (stdio) and a shared `127.0.0.1` WebSocket `hub`. Extension uses standard `chrome.tabs`/`chrome.scripting` by default and attaches `chrome.debugger` (CDP) only when needed. | **Pros:** Zero Windows Registry setup; multi-chat safe; no constant Chrome debugger banner; single native `.exe`. **Cons:** Opens a localhost port (mitigated by token + `Origin` validation); needs MV3 WebSocket heartbeat/reconnect. | **Selected** (user chose Approach A in Rust) |
| **B. Chrome Native Messaging Host + Hybrid Extension** | Chrome spawns local host over Native Messaging stdin/stdout registered in `HKCU\Software\Google\Chrome\NativeMessagingHosts`. | **Pros:** No localhost TCP port; Chrome manages host lifecycle natively. **Cons:** Requires Windows Registry install script and pinned extension public key/ID; harder to relocate extension folder. | Rejected |
| **C. Local WebSocket Hub + Always-On `chrome.debugger` (Pure CDP)** | Always attaches CDP to every controlled tab for all actions and accessibility snapshots. | **Pros:** Maximum SPA/Shadow-DOM/Canvas fidelity and `isTrusted` events everywhere. **Cons:** Permanent Chrome debugging infobar on all sessions; detaches whenever user opens DevTools. | Rejected (kept as an optional popup toggle / per-call `trusted: true` escalation inside Approach A) |

---

## 5. System Architecture (User-Decided & Proposed Details)

### 5.1 High-Level Topology

```text
Antigravity Chat 1 ──(stdio MCP)──► antigravity-chrome-bridge.exe mcp ──┐
                                                                        ├──(WS 127.0.0.1:9224/ws/client, Bearer token)──►
Antigravity Chat N ──(stdio MCP)──► antigravity-chrome-bridge.exe mcp ──┘
                                                                        antigravity-chrome-bridge.exe hub
                                                                                      ▲
                                              (WS 127.0.0.1:9224/ws/extension?token=... + Origin: chrome-extension://...)
                                                                                      │
                                                                         Chrome MV3 Extension
                                                                  (Background SW + Content Scripts + On-Demand CDP)
```

### 5.2 Single Rust Binary (`antigravity-chrome-bridge.exe`)

One Cargo workspace/crate builds a single executable supporting subcommands:
- `antigravity-chrome-bridge mcp` *(default / invoked by `mcp_config.json`)*:
  - Speaks MCP JSON-RPC 2.0 over `stdin`/`stdout` (newline-delimited JSON; supports `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`).
  - Logging goes strictly to `stderr` or log file (never `stdout`, which is reserved for MCP JSON-RPC frames).
  - Ensures the local Hub is running: checks `GET http://127.0.0.1:<port>/health`; if unreachable, spawns `antigravity-chrome-bridge.exe hub` detached (`CREATE_NO_WINDOW | DETACHED_PROCESS` on Windows) and polls `/health` with short backoff (up to 3s).
  - Connects to `ws://127.0.0.1:<port>/ws/client` using the shared local auth token and forwards MCP tool calls to the Hub, returning formatted MCP tool results (text JSON + native MCP `image` content blocks for screenshots).
  - If the Chrome extension is not connected when a tool (other than `chrome_status`) is called, returns a clear, actionable `isError: true` message explaining that the Chrome extension is disconnected and how to reconnect (token/popup).
- `antigravity-chrome-bridge hub`:
  - Listens strictly on `127.0.0.1:<port>` (default `9224`, overrideable via `AGY_CHROME_BRIDGE_PORT`).
  - Uses a state directory at `%LOCALAPPDATA%\antigravity-chrome-bridge\` storing:
    - `auth.json`: `{ "token": "<64-hex-chars>", "port": 9224 }` (auto-created on first run with cryptographically random 32-byte token).
    - `hub.pid`: PID + version metadata for single-instance / stale-lock handling.
  - Endpoints:
    - `GET /health` — returns `{ "status": "ok", "version": "0.1.0", "extension_connected": bool, "paused": bool, "clients": usize }` (never exposes the token).
    - `GET /ws/extension` — WebSocket upgrade for Chrome extension. **Security checks:**
      1. Token must match `auth.json` (accepted via query `?token=...` or first auth message within 5s).
      2. HTTP `Origin` header must start with `chrome-extension://` (rejects any `http://` / `https://` origin to block Cross-Site WebSocket Hijacking).
      3. Only one active extension connection at a time; a newly authenticated extension connection cleanly replaces a stale one.
    - `GET /ws/client` — WebSocket upgrade for `mcp` processes. Requires `Authorization: Bearer <token>` and rejects browser `Origin` headers.
  - Request routing & serialization:
    - Assigns a unique `request_id` per tool invocation, routes it to the connected extension, enforces per-command timeout (default 30s, configurable up to 120s for `chrome_wait`), and correlates the response back to the originating MCP client.
    - Serializes mutating commands per-tab (or globally via a FIFO queue) so concurrent chats do not interleave clicks/typing mid-action.
  - Hub stays alive while Chrome extension or any MCP client is connected (and for an idle grace window, e.g., 5 minutes after both disconnect, so Chrome reconnects cleanly across Antigravity restarts without leaving orphaned processes forever). *(Builder call: exact idle timeout tuning.)*
- `antigravity-chrome-bridge token`:
  - Convenience CLI subcommand that ensures `auth.json` exists and prints the current auth token (and port) so the user can copy-paste it into the Chrome extension popup in one step.

### 5.3 Chrome Extension (Manifest V3)

**Manifest & Permissions:**
- `manifest_version: 3`
- Permissions: `tabs`, `scripting`, `storage`, `alarms`, `debugger`
- `host_permissions: ["<all_urls>"]`
- No external CDN scripts or eval in extension pages (strict MV3 CSP).

**Connection Keep-Alive (MV3 Service Worker):**
- Connects to `ws://127.0.0.1:<port>/ws/extension?token=<token>` using stored settings from `chrome.storage.local`.
- Sends WebSocket ping frame `{ "type": "ping" }` every 20 seconds while connected (Chrome 116+ resets the MV3 30s service worker idle timer on WebSocket activity).
- Registers a `chrome.alarms` watchdog (`periodInMinutes: 1`) that wakes the service worker and retries connection if disconnected.
- Reconnects with exponential backoff (`1s -> 2s -> 5s -> 10s`) when the hub restarts.

**Hybrid Page Automation Engine:**
1. **Standard Extension APIs (Default — Quiet Mode, no debugging banner):**
   - Tab management via `chrome.tabs` (`query`, `create`, `update`, `remove`, `goBack`, `goForward`, `reload`, `captureVisibleTab`).
   - On-demand script execution via `chrome.scripting.executeScript` (isolated world for DOM snapshots & interaction, using `allFrames: true` for top-level + embedded non-blocked frames).
   - **Interactive Element Refs (`e1`, `e2`, ...) — Top Frame, Open Shadow DOM & Non-Blocked Iframes** *(architect call)*:
     - `chrome_get_page_state` runs across `allFrames: true` (skipping any frame whose URL matches the blocked-domains list) and recursively traverses **open Shadow DOM** roots inside each frame.
     - The extension service worker aggregates frame results into a single unified sequential ref namespace (`e1`..`eN`) backed by a per-tab routing map `(tabId, snapshotId, ref) -> { frameId, localRef, viewportRect }` (translating iframe-local rects into top-viewport coordinates so `trusted: true` CDP coordinate clicks land accurately even inside iframes).
     - Scans visible interactive elements (`a`, `button`, `input`, `textarea`, `select`, `[role=button|link|textbox|checkbox|radio|combobox|tab|menuitem]`, `[contenteditable="true"]`, elements with click cursor/handlers) inside the viewport (plus an option `include_offscreen: true`).
     - Returns structured page summary: `url`, `title`, `scroll` (`x`, `y`, `width`, `height`, `viewport_width`, `viewport_height`), compact readable text (capped by `max_chars`, default 12,000, with `text_offset`), and the numbered interactive elements list (`ref`, `tag`, `role`, `text`/`label`, `value`, `disabled`, `frame_id`, `rect`).
   - **DOM Actions**:
     - `click`: routes to the ref's `frameId`, scrolls into view if needed, dispatches `pointerover`/`pointerenter`/`mousemove`/`pointerdown`/`mousedown`/`focus`/`pointerup`/`mouseup`/`click`.
     - `type`: focuses element, uses native `HTMLInputElement.prototype.value` / `HTMLTextAreaElement.prototype.value` setter (so React/Vue/Angular controlled inputs detect changes) or `execCommand`/`InputEvent` for `contenteditable`, dispatches `input` and `change` events, optional Enter submit.
     - `press_key`: dispatches `keydown`/`keypress`/`keyup` with modifiers (`Ctrl`, `Alt`, `Shift`, `Meta`).
     - `select_option`: selects `<option>` by value or label and fires `input`/`change`.
     - `scroll`: scrolls window or target ref container by direction/pixels or scrolls target ref into view.
     - `wait`: polls for selector, visible text, URL substring/regex, or bounded sleep; actively checks cancellation signal on every poll tick so Pause aborts immediately.
   - **Screenshots (`chrome_screenshot`)** *(architect call)*:
     - When `full_page` is `false` (default) and the target tab is the **active tab of a visible (non-minimized) window**, uses `chrome.tabs.captureVisibleTab` (Quiet Mode — no debugger banner).
     - When `full_page` is `true`, OR when the target `tab_id` is a **background (inactive) tab** (so we never steal focus from what the user is doing), escalates to on-demand CDP `Page.captureScreenshot` and auto-detaches after the idle timeout. If the tab is discarded/minimized and cannot be captured, returns a clear actionable error suggesting `chrome_activate_tab`.
2. **On-Demand CDP Escalation (`chrome.debugger`):**
   - Attaches `chrome.debugger.attach({ tabId }, "1.3")` **only** when:
     - `chrome_evaluate` is called *(architect call)*: uses CDP `Runtime.evaluate` (`awaitPromise: true`, `returnByValue: true`) rather than `executeScript` + `new Function`, so it works reliably on strict-CSP web apps (GitHub, Gmail, Google Workspace, Slack, Notion) without requiring `chrome.userScripts` manual flags.
     - The caller passes `trusted: true` on `chrome_click`, `chrome_type`, or `chrome_press_key` (uses CDP `Input.dispatchMouseEvent` / `Input.dispatchKeyEvent` / `Input.insertText` for Canvas, closed Shadow DOM, cross-origin iframes, or strict `isTrusted` handlers).
     - `chrome_screenshot` is called with `full_page: true` or targets a background tab.
     - `chrome_console_network` is called to start/read console logs (`Runtime.consoleAPICalled`, `Log.entryAdded`) and network events (`Network.requestWillBeSent`, `Network.responseReceived`, `Network.loadingFailed`) in a bounded ring buffer per tab.
     - Or the user toggles **Always CDP** mode in the popup.
   - **Scope of `Always CDP` toggle** *(architect call)*: keeps `chrome.debugger` attached to controlled tabs and routes input (`click`/`type`/`press_key`) and screenshots through CDP (`trusted: true`) by default, while reusing the same unified DOM/Shadow-DOM/iframe `chrome_get_page_state` engine (no separate `Accessibility.getFullAXTree` snapshotter in v1).
   - Auto-detaches `chrome.debugger` after 30 seconds of CDP inactivity (unless console/network capture is explicitly active or `Always CDP` is enabled) or immediately when the user clicks **Pause**, so Chrome's debugging infobar disappears cleanly.

**User Visibility & Safety Controls (Option 1 — Confirmed by User):**
- **Access & Safety Guardrails**:
  - **Single Unified Pause Control & Active Abort** *(architect call)*: both the popup toggle and the floating active-tab pill expose one unified **Pause / Resume** control (no confusing split between Pause and Stop). Clicking **Pause**:
    1. Immediately sets `paused = true` (persisted in `chrome.storage.local` and broadcast to the Hub so `chrome_status` reflects it).
    2. Immediately aborts any in-flight command (including long `chrome_wait` loops or queued commands in the Hub) via an internal `AbortController`/cancellation token, returning `{ error: "PAUSED_BY_USER" }` to the caller.
    3. Immediately detaches all active `chrome.debugger` sessions and removes all active-tab overlays.
    4. Rejects any new commands with `{ error: "PAUSED_BY_USER" }` until the user clicks **Resume** in the popup.
  - **Blocked URLs / Domains & Privacy Redaction** *(architect call)*:
    - Checked in the extension *before* executing any command on a tab, frame, or target URL. Built-in always-blocked schemes/hosts: `chrome://`, `chrome-extension://`, `edge://`, `about:`, `devtools://`, `view-source:`, `chromewebstore.google.com`. User can add/remove custom blocked domain patterns (e.g. `*.bank.com`, `passwords.google.com`) in the popup, persisted in `chrome.storage.local`.
    - **`chrome_list_tabs` privacy redaction**: tabs matching a blocked domain are returned with `blocked: true` and their `url` and `title` redacted to `"[blocked]"` (never leaking sensitive banking/password page titles or URLs into LLM context). When `Allowed Tabs Only` mode is active, non-allowed tabs are similarly redacted (`allowed: false`, `url: "[not allowed]"`, `title: "[not allowed]"`).
    - **Post-navigation redirect check**: after `chrome_open_tab` or `chrome_navigate` settles, the extension re-checks the final URL against the blocklist; if a redirect landed on a blocked domain (e.g. SSO/bank/payment), the tab is left untouched for the user, CDP is detached if attached, and the tool returns `{ error: "BLOCKED_DOMAIN", message: "Navigation redirected to a blocked domain." }`.
  - **Access Mode Toggle in Popup**:
    - `All Tabs` *(default, per Option 1)* — Antigravity can access any non-blocked tab.
    - `Allowed Tabs Only` *(optional toggle)* — Antigravity can only act on tabs it created itself or tabs the user explicitly allowed via a button in the popup.
- **Visual Feedback**:
  - **Toolbar Badge**: `ON` (green) when connected & idle, `ACT` (blue) while running a command, `PAUSE` (amber) when paused, `OFF` (red/gray) when disconnected.
  - **Active-Tab Overlay**: when Antigravity executes a command on a tab, injects a lightweight closed-Shadow-DOM overlay showing a subtle glowing viewport frame + floating corner pill: `Antigravity active · [Pause]`. Automatically hides during `captureVisibleTab` screenshot capture so the overlay does not pollute screenshots, then restores while active, and fades out after inactivity (e.g. 8s) or immediately on Pause.
- **Extension Popup UI (`popup.html` / `popup.js` / `popup.css`)**:
  - Connection status + Hub port (`9224`) + Auth Token field (masked, Save & Reconnect button).
  - Big **Pause / Resume** toggle button.
  - Access mode selector (`All Tabs` vs `Allowed Tabs Only` + "Allow this tab" button).
  - Automation mode selector (`Hybrid (Quiet)` vs `Always CDP`).
  - Blocked domains editor (add/remove/reset defaults).
  - Recent activity log (last 15 commands: timestamp, tool name, tab title/domain, status).

### 5.4 MCP Tool Surface

Exposed under MCP server `chrome-bridge`:

| Tool | Purpose | Key Parameters |
|---|---|---|
| `chrome_status` | Bridge & extension status | *(none)* |
| `chrome_list_tabs` | List open windows & tabs | `window_id?` |
| `chrome_open_tab` | Open new tab & wait for load | `url`, `active?` (default `true`), `wait_until?` |
| `chrome_activate_tab` | Focus a tab/window | `tab_id` |
| `chrome_close_tab` | Close a tab | `tab_id` |
| `chrome_navigate` | Navigate or history control | `tab_id?`, `url?`, `action?` (`goto`\|`back`\|`forward`\|`reload`), `wait_until?` |
| `chrome_get_page_state` | Page text + numbered interactive refs | `tab_id?`, `max_chars?`, `text_offset?`, `include_offscreen?` |
| `chrome_screenshot` | Capture tab image (MCP `image` block) | `tab_id?`, `full_page?`, `format?` (`jpeg`\|`png`), `quality?` (default 75) |
| `chrome_click` | Click ref, selector, or `(x,y)` | `tab_id?`, `ref?`, `selector?`, `x?`, `y?`, `button?`, `click_count?`, `trusted?` |
| `chrome_type` | Fill/type into ref or selector | `tab_id?`, `ref?`, `selector?`, `text`, `clear_first?`, `submit?`, `trusted?` |
| `chrome_press_key` | Press key / chord (`Enter`, `Control+A`) | `tab_id?`, `key`, `trusted?` |
| `chrome_select_option` | Choose `<select>` option | `tab_id?`, `ref?`, `selector?`, `value?`, `label?` |
| `chrome_scroll` | Scroll page or element | `tab_id?`, `ref?`, `direction?`, `amount?`, `to?` (`top`\|`bottom`) |
| `chrome_wait` | Wait for selector, text, URL, or ms | `tab_id?`, `selector?`, `text?`, `url_contains?`, `timeout_ms?` |
| `chrome_evaluate` | Execute JS expression via CDP `Runtime.evaluate` (works under strict CSP) | `tab_id?`, `expression` |
| `chrome_console_network` | Start/read/stop CDP console & network logs | `tab_id?`, `action` (`start`\|`read`\|`stop`\|`clear`), `limit?` |

*(If `tab_id` is omitted, defaults to the currently active tab in the last focused normal Chrome window.)*

### 5.5 Antigravity Plugin Bundle (`%USERPROFILE%\.gemini\config\plugins\chrome-bridge\`)

```text
%USERPROFILE%\.gemini\config\plugins\chrome-bridge\
├── plugin.json
├── mcp_config.json
├── assets/
│   └── logo.svg
├── bin/
│   └── antigravity-chrome-bridge.exe
├── rules/
│   └── AGENTS.md
└── skills/
    └── chrome-bridge/
        └── SKILL.md
```

- **`rules/AGENTS.md`** *(always-on while plugin is enabled)*:
  - Instructs Antigravity to prefer `chrome-bridge` MCP tools over the built-in browser whenever the user asks to work with Chrome, browse live websites, or interact with logged-in web apps — checking `chrome_status` first (or falling back cleanly and telling the user if the extension is not connected).
  - Enforces safety: immediately stop and report to the user on `PAUSED_BY_USER` or `BLOCKED_DOMAIN`; never attempt to bypass CAPTCHAs, login MFA, or payment confirmation pages (pause and ask the user to complete them directly in Chrome).
- **`skills/chrome-bridge/SKILL.md`**:
  - Teaches the fast, token-efficient interaction loop: `chrome_list_tabs` / `chrome_open_tab` -> `chrome_get_page_state` -> interact via `ref` (`e1`, `e2`) -> re-read state or take `chrome_screenshot` to verify.
  - Documents when to escalate to `trusted: true` (CDP) or `chrome_console_network`, and how to handle disconnects or token pairing.

---

## 6. What Is Left to the Builder

- Exact Rust crate versions and internal module layout inside the Cargo project.
- Exact visual styling (colors, typography, animations) of the Chrome extension popup, icons (16/32/48/128 PNG), and `assets/logo.svg`, plus the floating active-tab pill CSS.
- Internal WebSocket JSON envelope schema between `mcp` <-> `hub` <-> Chrome extension.
- Exact image downscaling / JPEG compression thresholds so screenshots stay crisp yet token-efficient.
- Exact idle-shutdown timer for the background Hub and CDP auto-detach duration (proposed defaults: 5m hub idle, 30s CDP idle).
- Build/install helper script (`scripts/install-plugin.ps1`) that compiles the release `.exe` and copies plugin files into `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\`, plus a clean README explaining how to load `extension/` into Chrome and paste the token.
