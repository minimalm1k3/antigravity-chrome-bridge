use serde_json::{json, Value};

use crate::protocol::{BridgeError, BridgeErrorCode};

pub const DEFAULT_TOOL_TIMEOUT_MS: u64 = 30_000;
pub const MAX_TOOL_TIMEOUT_MS: u64 = 120_000;

pub fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        "chrome_status"
            | "chrome_list_tabs"
            | "chrome_open_tab"
            | "chrome_activate_tab"
            | "chrome_close_tab"
            | "chrome_navigate"
            | "chrome_get_page_state"
            | "chrome_find"
            | "chrome_batch"
            | "chrome_screenshot"
            | "chrome_click"
            | "chrome_type"
            | "chrome_press_key"
            | "chrome_select_option"
            | "chrome_scroll"
            | "chrome_wait"
            | "chrome_evaluate"
            | "chrome_console_network"
    )
}

pub fn compute_tool_timeout_ms(tool: &str, args: &Value) -> u64 {
    if tool == "chrome_wait" {
        let requested = args
            .get("timeout_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(10_000);
        requested
            .saturating_add(5_000)
            .clamp(1_000, MAX_TOOL_TIMEOUT_MS)
    } else if tool == "chrome_batch" {
        args.get("timeout_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(90_000)
            .clamp(5_000, MAX_TOOL_TIMEOUT_MS)
    } else if let Some(t) = args.get("timeout_ms").and_then(|v| v.as_u64()) {
        t.clamp(500, MAX_TOOL_TIMEOUT_MS)
    } else {
        DEFAULT_TOOL_TIMEOUT_MS
    }
}

pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "chrome_status",
            "description": "Check Antigravity Chrome Bridge hub status, whether the Chrome extension is connected, pause state, access mode, and CDP mode.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "chrome_list_tabs",
            "description": "List open Google Chrome windows and tabs. Blocked or non-allowed tabs have their URL and title redacted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "window_id": { "type": "integer", "description": "Optional Chrome window ID to filter by." }
                }
            }
        }),
        json!({
            "name": "chrome_open_tab",
            "description": "Open a URL in a new Chrome tab and wait for initial load.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP(S) URL to open." },
                    "active": { "type": "boolean", "description": "Focus the new tab (default true)." },
                    "wait_until": { "type": "string", "enum": ["commit", "complete"], "description": "Wait until navigation commits or finishes loading (default complete)." }
                },
                "required": ["url"]
            }
        }),
        json!({
            "name": "chrome_activate_tab",
            "description": "Focus and activate a specific Chrome tab and its window.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "description": "Target Chrome tab ID." }
                },
                "required": ["tab_id"]
            }
        }),
        json!({
            "name": "chrome_close_tab",
            "description": "Close a Chrome tab by ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "description": "Target Chrome tab ID." }
                },
                "required": ["tab_id"]
            }
        }),
        json!({
            "name": "chrome_navigate",
            "description": "Navigate a Chrome tab to a URL or trigger back, forward, or reload.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "description": "Optional target tab ID (defaults to active tab)." },
                    "url": { "type": "string", "description": "Destination URL when action is 'goto' (default)." },
                    "action": { "type": "string", "enum": ["goto", "back", "forward", "reload"], "description": "Navigation action (default 'goto')." },
                    "wait_until": { "type": "string", "enum": ["commit", "complete"], "description": "Wait policy (default 'complete')." }
                }
            }
        }),
        json!({
            "name": "chrome_get_page_state",
            "description": "Read a compact structured snapshot of a Chrome tab: URL, title, scroll/viewport info, 1-line-per-element numbered refs (e1, e2, ...) across the page, open Shadow DOM, and non-blocked iframes, plus clean readable text.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "description": "Optional target tab ID (defaults to active tab)." },
                    "max_chars": { "type": "integer", "description": "Max readable text characters to return (default 8000)." },
                    "text_offset": { "type": "integer", "description": "Character offset for paginating readable text (default 0)." },
                    "include_offscreen": { "type": "boolean", "description": "Include interactive elements outside current viewport (default false)." },
                    "raw_json": { "type": "boolean", "description": "Return verbose JSON instead of compact text format (default false)." }
                }
            }
        }),
        json!({
            "name": "chrome_find",
            "description": "Quickly find interactive elements on a page by text/label/placeholder/href, role, or HTML tag without dumping the whole page. Returned refs (e1, e2, ...) are immediately usable in chrome_click/chrome_type.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "query": { "type": "string", "description": "Case-insensitive substring to match against text, label, placeholder, href, or value." },
                    "role": { "type": "string", "description": "Optional ARIA role filter (e.g. 'button', 'link', 'textbox')." },
                    "tag": { "type": "string", "description": "Optional HTML tag filter (e.g. 'button', 'a', 'input')." },
                    "include_offscreen": { "type": "boolean", "description": "Search outside current viewport too (default true)." },
                    "limit": { "type": "integer", "description": "Max matches to return (default 20)." }
                }
            }
        }),
        json!({
            "name": "chrome_batch",
            "description": "Execute a sequence of up to 20 Chrome actions (click, type, press_key, select_option, scroll, wait, navigate, find, get_page_state) in a single round-trip. Stops immediately on Pause or error.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "description": "Default tab_id applied to steps that omit tab_id." },
                    "steps": {
                        "type": "array",
                        "description": "Ordered steps to execute.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "tool": { "type": "string", "description": "Tool name (e.g. 'click', 'type', 'press_key', 'scroll', 'wait', 'navigate', 'find', or 'chrome_*')." },
                                "params": { "type": "object", "description": "Arguments for the step." }
                            },
                            "required": ["tool"]
                        }
                    },
                    "stop_on_error": { "type": "boolean", "description": "Abort remaining steps if a step fails (default true)." },
                    "return_state": { "type": "boolean", "description": "Append a compact page state snapshot after the final step (default false)." }
                },
                "required": ["steps"]
            }
        }),
        json!({
            "name": "chrome_screenshot",
            "description": "Capture a screenshot of a Chrome tab. Uses quiet captureVisibleTab for active visible tabs; escalates to on-demand CDP for full_page or background tabs. Pass annotate=true for Set-of-Marks numbered element badges.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "description": "Optional target tab ID (defaults to active tab)." },
                    "full_page": { "type": "boolean", "description": "Capture full scrollable page via CDP (default false)." },
                    "annotate": { "type": "boolean", "description": "Overlay numbered Set-of-Marks badges (e1, e2, ...) on interactive elements during capture (default false)." },
                    "format": { "type": "string", "enum": ["jpeg", "png"], "description": "Image format (default 'jpeg')." },
                    "quality": { "type": "integer", "description": "JPEG quality 1-100 (default 75)." }
                }
            }
        }),
        json!({
            "name": "chrome_click",
            "description": "Click an element by ref (from chrome_get_page_state / chrome_find), CSS selector, or viewport (x, y) coordinates. Animates a visual cursor/ripple and auto-detects triggered navigation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string", "description": "Element ref such as 'e1'." },
                    "selector": { "type": "string", "description": "CSS selector fallback." },
                    "x": { "type": "number", "description": "Viewport X coordinate." },
                    "y": { "type": "number", "description": "Viewport Y coordinate." },
                    "button": { "type": "string", "enum": ["left", "middle", "right"], "description": "Mouse button (default 'left')." },
                    "click_count": { "type": "integer", "description": "1 for single click, 2 for double click (default 1)." },
                    "trusted": { "type": "boolean", "description": "Use on-demand CDP trusted mouse events for Canvas/Shadow/strict handlers." },
                    "wait_for_navigation": { "type": "boolean", "description": "Auto-detect and wait for navigation triggered by click (default true)." }
                }
            }
        }),
        json!({
            "name": "chrome_type",
            "description": "Type or fill text into an input/textarea/contenteditable element by ref or CSS selector.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string", "description": "Element ref such as 'e5'." },
                    "selector": { "type": "string", "description": "CSS selector fallback." },
                    "text": { "type": "string", "description": "Text to enter." },
                    "clear_first": { "type": "boolean", "description": "Clear existing value before typing (default true)." },
                    "submit": { "type": "boolean", "description": "Press Enter after typing (default false)." },
                    "trusted": { "type": "boolean", "description": "Use on-demand CDP trusted text insertion." }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "chrome_press_key",
            "description": "Press a keyboard key or shortcut chord (e.g., 'Enter', 'Escape', 'Tab', 'Control+A').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "key": { "type": "string", "description": "Key name or chord (e.g. 'Enter', 'Control+A')." },
                    "trusted": { "type": "boolean", "description": "Use on-demand CDP trusted key events." }
                },
                "required": ["key"]
            }
        }),
        json!({
            "name": "chrome_select_option",
            "description": "Select an option in a <select> dropdown by value or visible label.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string" },
                    "selector": { "type": "string" },
                    "value": { "type": "string" },
                    "label": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "chrome_scroll",
            "description": "Scroll the page or a target element ref in a direction, by pixels, or to top/bottom.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string", "description": "Optional element ref to scroll into view or scroll inside." },
                    "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "amount": { "type": "integer", "description": "Pixels to scroll (default 600)." },
                    "to": { "type": "string", "enum": ["top", "bottom", "into_view"] }
                }
            }
        }),
        json!({
            "name": "chrome_wait",
            "description": "Wait for a CSS selector, visible text, URL substring, or bounded delay (aborts immediately on Pause).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "selector": { "type": "string" },
                    "text": { "type": "string" },
                    "url_contains": { "type": "string" },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds (default 10000, max 115000)." }
                }
            }
        }),
        json!({
            "name": "chrome_evaluate",
            "description": "Evaluate a JavaScript expression in the page's MAIN world via on-demand CDP Runtime.evaluate (works under strict CSPs).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "expression": { "type": "string", "description": "JavaScript expression to evaluate (promises are awaited)." }
                },
                "required": ["expression"]
            }
        }),
        json!({
            "name": "chrome_console_network",
            "description": "Start, read, clear, or stop on-demand CDP console log and network event capture on a tab.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "action": { "type": "string", "enum": ["start", "read", "stop", "clear"] },
                    "limit": { "type": "integer", "description": "Max recent entries to return on 'read' (default 50)." }
                },
                "required": ["action"]
            }
        }),
    ]
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        if ch == '\n' || ch == '\r' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn format_compact_element(el: &Value) -> String {
    let r = el.get("ref").and_then(|v| v.as_str()).unwrap_or("?");
    let tag = el.get("tag").and_then(|v| v.as_str()).unwrap_or("el");
    let ty = el.get("type").and_then(|v| v.as_str());
    let role = el.get("role").and_then(|v| v.as_str());
    let text = el.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
    let label = el.get("label").and_then(|v| v.as_str()).unwrap_or("").trim();
    let placeholder = el.get("placeholder").and_then(|v| v.as_str()).unwrap_or("").trim();
    let value = el.get("value").and_then(|v| v.as_str()).unwrap_or("").trim();
    let href = el.get("href").and_then(|v| v.as_str()).unwrap_or("").trim();
    let disabled = el.get("disabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let checked = el.get("checked").and_then(|v| v.as_bool());
    let frame_id = el.get("frame_id").and_then(|v| v.as_i64()).unwrap_or(0);

    let mut line = format!("[{}] {}", r, tag);
    if let Some(t) = ty {
        if !t.is_empty() {
            line.push_str(&format!("[{}]", t));
        }
    }
    if let Some(rl) = role {
        if !rl.is_empty() && rl != tag {
            line.push_str(&format!("({})", rl));
        }
    }
    if frame_id != 0 {
        line.push_str(&format!(" frame={}", frame_id));
    }
    if !text.is_empty() {
        line.push_str(&format!(" \"{}\"", truncate_str(text, 70)));
    }
    if !label.is_empty() && label != text {
        line.push_str(&format!(" label=\"{}\"", truncate_str(label, 70)));
    }
    if !placeholder.is_empty() && placeholder != label {
        line.push_str(&format!(" placeholder=\"{}\"", truncate_str(placeholder, 50)));
    }
    if !value.is_empty() {
        line.push_str(&format!(" val=\"{}\"", truncate_str(value, 50)));
    }
    if let Some(c) = checked {
        line.push_str(if c { " [checked]" } else { " [unchecked]" });
    }
    if disabled {
        line.push_str(" [disabled]");
    }
    if !href.is_empty() && !href.starts_with("javascript:") {
        line.push_str(&format!(" href=\"{}\"", truncate_str(href, 80)));
    }
    if let Some(rect) = el.get("rect") {
        let x = rect.get("x").and_then(|v| v.as_i64()).unwrap_or(0);
        let y = rect.get("y").and_then(|v| v.as_i64()).unwrap_or(0);
        let w = rect.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
        let h = rect.get("height").and_then(|v| v.as_i64()).unwrap_or(0);
        line.push_str(&format!(" @({},{},{}x{})", x, y, w, h));
    }
    line
}

pub fn format_compact_page_state(data: &Value) -> String {
    let tab_id = data.get("tab_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let url = data.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let scroll = data.get("scroll");
    let vw = scroll.and_then(|s| s.get("viewport_width")).and_then(|v| v.as_i64()).unwrap_or(0);
    let vh = scroll.and_then(|s| s.get("viewport_height")).and_then(|v| v.as_i64()).unwrap_or(0);
    let sx = scroll.and_then(|s| s.get("x")).and_then(|v| v.as_i64()).unwrap_or(0);
    let sy = scroll.and_then(|s| s.get("y")).and_then(|v| v.as_i64()).unwrap_or(0);
    let sw = scroll.and_then(|s| s.get("width")).and_then(|v| v.as_i64()).unwrap_or(0);
    let sh = scroll.and_then(|s| s.get("height")).and_then(|v| v.as_i64()).unwrap_or(0);

    let text = data.get("text").and_then(|v| v.as_str()).unwrap_or("");
    let text_offset = data.get("text_offset").and_then(|v| v.as_u64()).unwrap_or(0);
    let total_chars = data.get("total_text_chars").and_then(|v| v.as_u64()).unwrap_or(text.chars().count() as u64);
    let truncated = data.get("truncated").and_then(|v| v.as_bool()).unwrap_or(false);
    let elements = data.get("elements").and_then(|v| v.as_array());

    let mut out = String::new();
    out.push_str(&format!("Tab {} | {}\n", tab_id, title));
    out.push_str(&format!("URL: {}\n", url));
    out.push_str(&format!(
        "Viewport: {}x{} | Scroll: {},{} / {}x{} | Text: {}..{} of {}{}\n",
        vw,
        vh,
        sx,
        sy,
        sw,
        sh,
        text_offset,
        text_offset + text.chars().count() as u64,
        total_chars,
        if truncated { " (truncated)" } else { "" }
    ));

    if let Some(els) = elements {
        out.push_str(&format!("\n## Interactive Elements ({})\n", els.len()));
        for el in els {
            out.push_str(&format_compact_element(el));
            out.push('\n');
        }
    }

    if !text.is_empty() {
        out.push_str("\n## Visible Text\n");
        out.push_str(text);
    }
    out
}

pub fn format_compact_find_result(data: &Value) -> String {
    let tab_id = data.get("tab_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let url = data.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let total = data.get("total_elements").and_then(|v| v.as_u64()).unwrap_or(0);
    let matches = data.get("matches").and_then(|v| v.as_array());
    let mut out = format!(
        "Tab {} | {} | Matches: {} (scanned {})\n",
        tab_id,
        url,
        matches.map(|m| m.len()).unwrap_or(0),
        total
    );
    if let Some(list) = matches {
        for el in list {
            out.push_str(&format_compact_element(el));
            out.push('\n');
        }
    }
    out
}

pub fn format_tool_result(tool: &str, data: Value) -> Value {
    if tool == "chrome_screenshot" {
        if let Some(b64) = data.get("base64").and_then(|v| v.as_str()) {
            let mime = data
                .get("mime_type")
                .and_then(|v| v.as_str())
                .unwrap_or("image/jpeg");
            let mut meta = data.clone();
            if let Some(obj) = meta.as_object_mut() {
                obj.remove("base64");
            }
            return json!({
                "isError": false,
                "content": [
                    {
                        "type": "image",
                        "data": b64,
                        "mimeType": mime
                    },
                    {
                        "type": "text",
                        "text": serde_json::to_string_pretty(&meta).unwrap_or_else(|_| "{}".to_string())
                    }
                ]
            });
        }
    }

    if tool == "chrome_get_page_state" && !data.get("raw_json").and_then(|v| v.as_bool()).unwrap_or(false) {
        return json!({
            "isError": false,
            "content": [
                {
                    "type": "text",
                    "text": format_compact_page_state(&data)
                }
            ]
        });
    }

    if tool == "chrome_find" {
        return json!({
            "isError": false,
            "content": [
                {
                    "type": "text",
                    "text": format_compact_find_result(&data)
                }
            ]
        });
    }

    if tool == "chrome_batch" {
        let mut summary = data.clone();
        let final_state_txt = summary
            .as_object_mut()
            .and_then(|o| o.remove("final_state"))
            .map(|fs| format_compact_page_state(&fs));
        let mut text = serde_json::to_string_pretty(&summary).unwrap_or_else(|_| summary.to_string());
        if let Some(st) = final_state_txt {
            text.push_str("\n\n--- Final Page State ---\n");
            text.push_str(&st);
        }
        return json!({
            "isError": false,
            "content": [{ "type": "text", "text": text }]
        });
    }

    let text = serde_json::to_string_pretty(&data).unwrap_or_else(|_| data.to_string());
    json!({
        "isError": false,
        "content": [
            {
                "type": "text",
                "text": text
            }
        ]
    })
}

pub fn format_tool_error(err: &BridgeError) -> Value {
    let hint = match err.code {
        BridgeErrorCode::ExtensionDisconnected => {
            " Hint: Ensure the Antigravity Chrome Bridge extension is loaded in chrome://extensions and connected with your token (run `antigravity-chrome-bridge.exe token`)."
        }
        BridgeErrorCode::PausedByUser => {
            " Hint: The user paused Chrome Bridge. Stop acting and ask the user to click Resume in Chrome when ready."
        }
        BridgeErrorCode::BlockedDomain => {
            " Hint: This URL/domain is blocked by Chrome Bridge safety settings. Do not attempt workarounds."
        }
        BridgeErrorCode::NotAllowed => {
            " Hint: Chrome Bridge is in 'Allowed Tabs Only' mode. Ask the user to click 'Allow this tab' in the extension popup."
        }
        _ => "",
    };

    json!({
        "isError": true,
        "content": [
            {
                "type": "text",
                "text": format!("[{}] {}{}", err.code.as_str(), err.message, hint)
            }
        ]
    })
}
