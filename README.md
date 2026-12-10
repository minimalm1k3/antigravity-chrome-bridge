# Antigravity Chrome Bridge

Control your **real, everyday Google Chrome browser** directly from **Google Antigravity** — keeping all your open tabs, cookies, profiles, and existing logins intact, without launching a separate headless browser or changing Chrome startup flags.

Built as a **single native Rust binary** (`antigravity-chrome-bridge.exe`) bundled inside an Antigravity plugin (`chrome-bridge`) paired with a lightweight **Manifest V3 Chrome Extension**.

---

## Features

- **Real Chrome, Real Sessions:** Works directly in your daily Chrome window with your existing tabs and logins.
- **Zero-Copy Auto-Pairing:** Load the extension in Chrome and it automatically pairs with the local Rust Hub (protected by Chrome's unspoofable `Origin: chrome-extension://` + custom header checks). Manual token fallback and `AGY_CHROME_BRIDGE_DISABLE_AUTOPAIR=1` are also supported.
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
  - Configurable **Blocked Domains** list (with built-in protection for `chrome://`, `chrome-extension://`, Chrome Web Store, `blob:`, `filesystem:`, and automatic tab title/URL redaction + post-redirect blocking).

---

## Installation (Windows)

### Prerequisites

- **Google Chrome** (116+)
- **Google Antigravity**
- **Rust toolchain** (only needed to compile from source):
  - Fastest lightweight setup without Visual Studio Build Tools:
    ```powershell
    winget install --id Rustlang.Rustup -e
    winget install --id MartinStorsjo.LLVM-MinGW.MSVCRT -e
    rustup toolchain install stable-x86_64-pc-windows-gnullvm --profile minimal
    rustup default stable-x86_64-pc-windows-gnullvm
    ```
  - *(Or standard MSVC Rust if you already have Visual Studio C++ Build Tools installed.)*

### Step 1 — Clone & Install the Antigravity Plugin

```powershell
git clone https://github.com/minimalm1k3/antigravity-chrome-bridge.git
cd antigravity-chrome-bridge
powershell -ExecutionPolicy Bypass -File scripts/install-plugin.ps1
```

This script:
1. Compiles the release binary (`target/release/antigravity-chrome-bridge.exe`).
2. Installs the complete plugin bundle (`plugin.json`, `mcp_config.json`, `agents/chrome-browser.md`, `rules/AGENTS.md`, `skills/chrome-bridge/SKILL.md`, `assets/logo.svg`, and `bin/antigravity-chrome-bridge.exe`) into `%USERPROFILE%\.gemini\config\plugins\chrome-bridge\`.
3. Initializes your local 256-bit auth token (`%LOCALAPPDATA%\antigravity-chrome-bridge\auth.json`) and starts the background Hub so Chrome can Auto-Pair immediately.

Antigravity discovers the plugin automatically (no manual config edits required).

### Step 2 — Load the Chrome Extension

1. Open `chrome://extensions` in Google Chrome.
2. Enable **Developer mode** (top-right toggle).
3. Click **Load unpacked** and select the `extension/` folder inside this repository.
4. Pin **Antigravity Chrome Bridge** in your Chrome toolbar.

Within ~1 second, the extension **automatically pairs** with the local Hub and its badge turns green (**`ON`**).

> **Manual pairing fallback:** If Auto-Pair didn't run (for example, if you set `AGY_CHROME_BRIDGE_DISABLE_AUTOPAIR=1` or changed the port), click **Auto-Pair** in the extension popup, or run:
> ```powershell
> %USERPROFILE%\.gemini\config\plugins\chrome-bridge\bin\antigravity-chrome-bridge.exe token
> ```
> and paste the printed token into the extension popup.

---

## Установка (кратко на русском)

1. Установите Rust (если ещё не установлен):
   ```powershell
   winget install --id Rustlang.Rustup -e
   winget install --id MartinStorsjo.LLVM-MinGW.MSVCRT -e
   rustup toolchain install stable-x86_64-pc-windows-gnullvm --profile minimal
   rustup default stable-x86_64-pc-windows-gnullvm
   ```
2. Клонируйте репозиторий и запустите установщик плагина:
   ```powershell
   git clone https://github.com/minimalm1k3/antigravity-chrome-bridge.git
   cd antigravity-chrome-bridge
   powershell -ExecutionPolicy Bypass -File scripts/install-plugin.ps1
   ```
3. В Google Chrome откройте `chrome://extensions`, включите **Режим разработчика**, нажмите **Загрузить распакованное расширение** и выберите папку `extension/`.
4. Готово — расширение **само получит токен у локального хаба** и загорится зелёным бейджем **`ON`**. Плагин подхватится в Antigravity автоматически.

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

## Running Tests

```powershell
# Rust unit, WebSocket hub integration, and MCP E2E tests
cargo test

# Chrome extension logic, Shadow DOM, Set-of-Marks, Auto-Pair, and popup CSP tests (headless Chrome)
powershell -ExecutionPolicy Bypass -File extension/tests/run_headless_tests.ps1
```

## License

MIT
