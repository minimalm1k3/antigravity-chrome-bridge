# Chrome Bridge Rules

When the user asks to browse live web pages, inspect or interact with their Google Chrome tabs, or work with sites that rely on their existing Chrome logins/sessions:

1. **Prefer Chrome Bridge when connected:** Call `chrome_status` (or use `chrome-bridge` MCP tools directly) to check whether the user's Chrome extension is connected. When `extension.connected` is `true` and `extension.paused` is `false`, use `chrome-bridge` tools (`chrome_list_tabs`, `chrome_find`, `chrome_get_page_state`, `chrome_click`, `chrome_type`, `chrome_batch`, `chrome_screenshot`, etc.) — or delegate complex multi-step Chrome workflows to the `chrome-browser` subagent — instead of the built-in browser.
2. **Fast, token-efficient interaction:**
   - Use `chrome_find(query=...)` when looking for a specific button/link/input instead of dumping the whole page.
   - `chrome_get_page_state` returns a compact 1-line-per-element format; `chrome_click` automatically detects navigation and returns the new URL/title; use `chrome_batch` for multi-step sequences in one call.
   - Use `chrome_screenshot(annotate=true)` (Set-of-Marks) when visual layout or unlabeled icons need visual inspection.
3. **Graceful disconnect handling:** If `chrome_status` reports `extension.connected: false` or a tool returns `EXTENSION_DISCONNECTED`, tell the user clearly that the Chrome Bridge extension is not connected (remind them to check the extension popup / auth token) and offer either to wait for them to connect or to use the built-in browser instead.
4. **Respect Pause & Safety Boundaries Immediately:**
   - If any tool returns `PAUSED_BY_USER`, stop acting immediately and wait for the user to click Resume in Chrome.
   - If any tool returns `BLOCKED_DOMAIN` or `NOT_ALLOWED`, report it plainly to the user. Never attempt workarounds, alternate URLs, or JS tricks to bypass blocked domains or access modes.
   - Never solve CAPTCHAs, complete MFA/login verification codes, or confirm payments on the user's behalf — pause and ask the user to complete those steps directly in Chrome.
