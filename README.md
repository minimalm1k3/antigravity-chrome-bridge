# Antigravity Chrome Bridge

Control your **real, everyday Google Chrome browser** directly from **Google Antigravity** — keeping all your open tabs, cookies, profiles, and existing logins intact, without launching a separate headless browser or changing Chrome startup flags.

Ships with a **prebuilt native Windows binary** (`bin/antigravity-chrome-bridge.exe` — **no Rust, Python, or Node.js required**) packaged as an Antigravity plugin (`chrome-bridge`) + lightweight **Manifest V3 Chrome Extension**.

---

## Quick Install (Windows — No Compilation Required)

### Prerequisites
- **Google Chrome** (116+)
- **Google Antigravity**

### Step 1 — Download & Run Installer

Download the latest release ZIP from **[Releases](https://github.com/minimalm1k3/antigravity-chrome-bridge/releases/latest)** (or click **Code → Download ZIP** / `git clone`), unpack it, and either:

- **Double-click `install.bat`**, or
- Run in PowerShell:
  ```powershell
  powershell -ExecutionPolicy Bypass -File scripts/install-plugin.ps1
  ```

This installs the prebuilt native binary and plugin bundle directly into `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\` and starts the local Hub automatically. Antigravity discovers the plugin live — no manual config edits needed.

### Step 2 — Load the Chrome Extension

1. Open `chrome://extensions` in Google Chrome.
2. Turn on **Developer mode** (top-right toggle).
3. Click **Load unpacked** and select the `extension/` folder.
4. Pin **Antigravity Chrome Bridge** in your Chrome toolbar.

Within ~1 second, the extension **automatically pairs** with the local Hub and its badge turns green (**`ON`**) — no manual token copy-paste needed.

> **Manual pairing fallback:** Click **Auto-Pair** in the extension popup anytime, or run `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\bin\antigravity-chrome-bridge.exe token` to view/paste the token manually.

---

## Быстрая установка (Windows — без установки Rust и сборки)

1. Скачайте архив из **[Releases](https://github.com/minimalm1k3/antigravity-chrome-bridge/releases/latest)** (или **Code → Download ZIP**) и распакуйте в удобную папку.
2. Запустите **`install.bat`** двойным кликом (или в PowerShell: `powershell -ExecutionPolicy Bypass -File scripts/install-plugin.ps1`).
   Готовый `.exe` и плагин `chrome-bridge` автоматически установятся в Antigravity и запустят локальный хаб.
3. В Google Chrome откройте `chrome://extensions`, включите **Режим разработчика**, нажмите **Загрузить распакованное расширение** и выберите папку `extension/`.
4. Готово — расширение **само получит токен** и загорится зелёным бейджем **`ON`**. Плагин подхватится в Antigravity автоматически.

---

## Features

- **Real Chrome, Real Sessions:** Works directly in your daily Chrome window with your existing tabs and logins.
- **Zero-Copy Auto-Pairing:** Automatically pairs with the local Rust Hub via Chrome's unspoofable `Origin: chrome-extension://` + `X-Antigravity-Bridge` header check (disable with `AGY_CHROME_BRIDGE_DISABLE_AUTOPAIR=1` if you want manual-only pairing).
- **Quiet Hybrid Engine:** Uses standard Chrome Extension APIs (`chrome.tabs`, `chrome.scripting`) by default — no persistent yellow debugging infobar. Escalates to on-demand `chrome.debugger` (CDP) only when needed (strict-CSP `chrome_evaluate`, `trusted: true` clicks/typing, full-page/background screenshots, console/network capture) and **auto-detaches in 1.5s** after finishing.
- **Built-in Browser-Agent Ergonomics:**
  - Compact 1-line-per-element `chrome_get_page_state` snapshots across top-level DOM, open Shadow DOM, and non-blocked iframes (with SVG/CSS noise filtered out).
  - `chrome_find` for instant element search without dumping the whole page.
  - `chrome_batch` for running up to 20 actions in a single MCP round-trip.
  - Smart `chrome_click` with animated visual cursor, click ripple, and automatic navigation/redirect detection.
  - **Set-of-Marks** screenshots (`chrome_screenshot(annotate=true)`) with numbered `e1`/`e2` badges.
  - Bundled **`chrome-browser` subagent** (`agents/chrome-browser.md`) so multi-step browsing stays out of your main chat context.
- **Multi-Chat Safe & Localhost-Hardened:** One auto-spawned local WebSocket Hub (`127.0.0.1:9224`) serves multiple concurrent Antigravity chats with FIFO command serialization, CSWSH `Origin` validation, and a 256-bit random auth token.
- **User Safety Controls:**
  - Instant **Pause / Resume** (in popup & floating active-tab pill) immediately aborts in-flight commands, detaches CDP, and clears overlays.
  - **All Tabs** (default) or **Allowed Tabs Only** mode toggle.
  - Configurable **Blocked Domains** list (built-in protection for `chrome://`, `chrome-extension://`, Chrome Web Store, `blob:`, `filesystem:`, automatic tab redaction, and post-redirect blocking).

---

## MCP Tools (18)

| Tool | Purpose |
|---|---|
| `chrome_status` | Bridge Hub & extension connection/pause/mode status |
| `chrome_list_tabs` | List open windows & tabs (blocked/unallowed tabs redacted) |
| `chrome_open_tab` | Open a URL in a new tab with redirect safety check |
| `chrome_activate_tab` | Focus/switch to a specific tab |
| `chrome_close_tab` | Close a tab |
| `chrome_navigate` | Navigate (`goto`, `back`, `forward`, `reload`) with redirect safety check |
| `chrome_get_page_state` | Compact 1-line-per-element DOM/Shadow-DOM/iframe snapshot + clean visible text |
| `chrome_find` | Fast element search by query/role/tag returning immediately clickable refs |
| `chrome_batch` | Execute up to 20 sequential actions in one round-trip |
| `chrome_screenshot` | Capture viewport or `full_page` image (supports `annotate=true` Set-of-Marks) |
| `chrome_click` | Click by ref, CSS selector, or `(x,y)` with visual cursor & auto navigation detection |
| `chrome_type` | Fill/type into controlled inputs & contenteditable (`trusted: true` CDP optional) |
| `chrome_press_key` | Press keys or shortcuts (`Enter`, `Escape`, `Control+A`, etc.) |
| `chrome_select_option` | Select `<select>` option by value or label |
| `chrome_scroll` | Scroll window or element (`up`/`down`/`top`/`bottom`/`into_view`) |
| `chrome_wait` | Wait for selector, text, URL substring, or delay (aborts on Pause & blocked redirects) |
| `chrome_evaluate` | Evaluate JS in page MAIN world via on-demand CDP `Runtime.evaluate` (strict-CSP safe) |
| `chrome_console_network` | Start/read/clear/stop on-demand CDP console & network capture |

---

## Architecture

```text
Antigravity Chat 1 ──(stdio MCP)──► antigravity-chrome-bridge.exe mcp ──┐
                                                                        ├──(WS 127.0.0.1:9224/ws/client, Bearer token)──►
Antigravity Chat N ──(stdio MCP)──► antigravity-chrome-bridge.exe mcp ──┘
                                                                        antigravity-chrome-bridge.exe hub
                                                                                      ▲
                                              (POST /pair + WS /ws/extension, Origin: chrome-extension://...)
                                                                                      │
                                                                         Chrome MV3 Extension
                                                                  (SW + Quiet DOM + On-Demand CDP 1.5s)
```

## Security Notes

- The Hub binds strictly to `127.0.0.1` (default port `9224`, configurable via `AGY_CHROME_BRIDGE_PORT`).
- `/ws/extension` and `/pair` enforce `Origin: chrome-extension://...` (browser-forbidden header that web pages cannot forge) and reject all web origins with `403 Forbidden`.
- `/ws/client` rejects any request containing an `Origin` header and requires `Authorization: Bearer <token>`.
- Set `AGY_CHROME_BRIDGE_DISABLE_AUTOPAIR=1` to disable `/pair` and enforce manual-only token pairing.

---

## Building From Source (For Developers Only)

Only needed if you modify the Rust source code:

```powershell
# Compile stripped release binary, update bin/, and reinstall plugin
powershell -ExecutionPolicy Bypass -File scripts/install-plugin.ps1 -BuildFromSource

# Run Rust unit, WebSocket hub integration, and MCP E2E tests
cargo test

# Run Chrome extension tests in headless Chrome
powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1
```

## License

MIT
