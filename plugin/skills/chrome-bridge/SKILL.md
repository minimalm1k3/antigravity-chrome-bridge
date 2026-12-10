---
name: chrome-bridge
description: Control the user's real Google Chrome browser (open tabs, logins, compact DOM/Shadow DOM/iframe snapshots, element search, multi-step batch actions, visual cursor & Set-of-Marks screenshots, on-demand CDP) through the local Rust Antigravity Chrome Bridge plugin and MV3 extension.
---

# Chrome Bridge Workflow

Use the `chrome-bridge` MCP tools (or delegate multi-step flows to the bundled `chrome-browser` subagent) to operate the user's real Google Chrome browser cleanly and rapidly.

## Fast Interaction Loop

1. **Check status or discover tabs:**
   - Call `chrome_status` if unsure whether the Chrome extension is connected or paused.
   - Call `chrome_list_tabs` to see open windows and tabs (`blocked` and non-allowed tabs are redacted automatically).
   - Call `chrome_open_tab(url)` to open a new tab or `chrome_activate_tab(tab_id)` / `chrome_navigate(tab_id, url)` to switch or navigate.
2. **Find controls fast (`chrome_find`) or read compact state (`chrome_get_page_state`):**
   - Prefer `chrome_find(tab_id?, query="Редактировать")` when you know the button/link/field name — it returns immediately clickable refs (`e1`, `e2`, ...) without dumping the full page.
   - Call `chrome_get_page_state(tab_id?)` for the compact 1-line-per-element snapshot + clean visible text (with CSS/SVG noise stripped).
3. **Act with smart navigation detection & batching:**
   - `chrome_click(ref="e63")` animates a visual cursor + ripple in Chrome, auto-detects triggered navigation, and returns `{ navigated: true, url, title }` automatically.
   - Use `chrome_batch(tab_id?, steps=[{ tool: "type", params: {...} }, { tool: "click", params: {...} }], return_state=true)` for multi-step sequences in one round-trip.
4. **Visual verification & Set-of-Marks:**
   - Call `chrome_screenshot(tab_id?, annotate=true)` to overlay numbered `e1`/`e2` Set-of-Marks badges onto the screenshot for unlabeled icons or complex visual UIs (badges are cleared immediately after capture).

## Escalating to On-Demand CDP

Normal DOM actions run quietly without Chrome's debugging infobar. Escalate only when needed:
- **Canvas, closed Shadow DOM, cross-origin embeds, or strict `isTrusted` handlers:** pass `trusted: true` to `chrome_click`, `chrome_type`, or `chrome_press_key`.
- **JavaScript evaluation on strict-CSP sites (GitHub, Gmail, Notion, etc.):** call `chrome_evaluate(expression)` — uses on-demand CDP `Runtime.evaluate` with promise awaiting and detaches after 30s idle.
- **Debugging frontend errors or API calls:** call `chrome_console_network(action="start")`, reproduce, `action="read"`, then `action="stop"`.

## Handling Errors

- `EXTENSION_DISCONNECTED`: Tell the user the Chrome extension is disconnected; they can check the Chrome Bridge popup or run `antigravity-chrome-bridge.exe token` for the pairing token.
- `PAUSED_BY_USER`: Stop immediately and inform the user that Chrome Bridge is paused.
- `BLOCKED_DOMAIN` / `NOT_ALLOWED`: Report the restriction directly; do not try to circumvent it.
