// Pure self-contained functions safe for chrome.scripting.executeScript({ func, args })
// AND direct ES module import in automated tests.
// IMPORTANT: Never reference module-level variables inside exported functions below!

export function scanFrameState(options) {
  const opts = options || {};
  const includeOffscreen = Boolean(opts.includeOffscreen);
  const maxChars = Math.max(200, Math.min(Number(opts.maxChars) || 12000, 50000));
  const textOffset = Math.max(0, Number(opts.textOffset) || 0);
  const snapshotId = String(opts.snapshotId || Date.now());
  const OVERLAY_ID = '__agy_chrome_bridge_overlay__';

  const registry = new Map();
  window.__agyBridgeRegistry = { snapshotId, map: registry };

  const INTERACTIVE_ROLES = new Set([
    'button', 'link', 'textbox', 'searchbox', 'checkbox', 'radio', 'switch',
    'combobox', 'listbox', 'option', 'tab', 'menuitem', 'menuitemcheckbox',
    'menuitemradio', 'slider', 'spinbutton',
  ]);
  const INTERACTIVE_TAGS = new Set(['A', 'BUTTON', 'INPUT', 'TEXTAREA', 'SELECT', 'SUMMARY']);
  const SKIP_TAGS = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'SVG']);

  function isVisible(el) {
    if (!el || el.nodeType !== 1) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') {
      return false;
    }
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 && rect.height <= 0) return false;
    return true;
  }

  function isInViewport(rect) {
    const vw = window.innerWidth || document.documentElement.clientWidth || 0;
    const vh = window.innerHeight || document.documentElement.clientHeight || 0;
    return rect.bottom > 0 && rect.right > 0 && rect.top < vh && rect.left < vw;
  }

  function isInteractive(el) {
    if (!el || el.nodeType !== 1) return false;
    if (el.id === OVERLAY_ID) return false;
    const tag = el.tagName;
    if (INTERACTIVE_TAGS.has(tag)) {
      if (tag === 'A' && !el.hasAttribute('href') && !el.onclick && el.getAttribute('role') !== 'button') {
        return false;
      }
      if (tag === 'INPUT' && (el.type || '').toLowerCase() === 'hidden') return false;
      return true;
    }
    if (el.isContentEditable) return true;
    const role = (el.getAttribute('role') || '').toLowerCase();
    if (role && INTERACTIVE_ROLES.has(role)) return true;
    if (el.hasAttribute('onclick')) return true;
    const tabIdx = el.getAttribute('tabindex');
    if (tabIdx !== null && Number(tabIdx) >= 0) return true;
    return false;
  }

  function getLabel(el) {
    const aria = el.getAttribute('aria-label');
    if (aria && aria.trim()) return aria.trim();
    const labelledBy = el.getAttribute('aria-labelledby');
    if (labelledBy) {
      const root = el.getRootNode();
      const parts = labelledBy
        .split(/\s+/)
        .map((id) => (root && root.getElementById ? root.getElementById(id) : document.getElementById(id)))
        .filter(Boolean)
        .map((n) => (n.innerText || n.textContent || '').trim())
        .filter(Boolean);
      if (parts.length) return parts.join(' ');
    }
    if (el.id && document.querySelector) {
      try {
        const lbl = document.querySelector(`label[for="${CSS.escape(el.id)}"]`);
        if (lbl && lbl.textContent) return lbl.textContent.trim();
      } catch (_) {}
    }
    const title = el.getAttribute('title');
    if (title && title.trim()) return title.trim();
    const placeholder = el.getAttribute('placeholder');
    if (placeholder && placeholder.trim()) return placeholder.trim();
    const text = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
    if (text) return text.slice(0, 120);
    return '';
  }

  const elements = [];
  const textChunks = [];
  const iframeRects = [];
  let localCounter = 0;

  function walk(root) {
    if (!root) return;
    const children = root.childNodes || [];
    for (let i = 0; i < children.length; i++) {
      const node = children[i];
      if (node.nodeType === 3) {
        const t = (node.nodeValue || '').replace(/\s+/g, ' ').trim();
        if (t) textChunks.push(t);
        continue;
      }
      if (node.nodeType !== 1) continue;
      if (node.id === OVERLAY_ID) continue;
      const upperTag = String(node.tagName || '').toUpperCase();
      if (SKIP_TAGS.has(upperTag)) continue;

      const style = window.getComputedStyle(node);
      if (style && (style.display === 'none' || style.visibility === 'hidden')) continue;

      if (node.tagName === 'IFRAME') {
        const r = node.getBoundingClientRect();
        iframeRects.push({
          src: node.src || '',
          x: Math.round(r.left),
          y: Math.round(r.top),
          width: Math.round(r.width),
          height: Math.round(r.height),
        });
      }

      if (isInteractive(node) && isVisible(node)) {
        const rect = node.getBoundingClientRect();
        if (includeOffscreen || isInViewport(rect)) {
          localCounter += 1;
          const localRef = `f_${localCounter}`;
          registry.set(localRef, node);
          const tag = node.tagName.toLowerCase();
          const entry = {
            localRef,
            tag,
            type: tag === 'input' ? (node.type || 'text').toLowerCase() : undefined,
            role: (node.getAttribute('role') || '').toLowerCase() || undefined,
            label: getLabel(node),
            text: (node.innerText || node.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 100),
            placeholder: node.getAttribute('placeholder') || undefined,
            value:
              tag === 'input' || tag === 'textarea' || tag === 'select'
                ? (node.type === 'password' ? '***' : String(node.value || '').slice(0, 120))
                : undefined,
            checked: typeof node.checked === 'boolean' && (node.type === 'checkbox' || node.type === 'radio')
              ? node.checked
              : undefined,
            disabled: Boolean(node.disabled || node.getAttribute('aria-disabled') === 'true'),
            href: tag === 'a' ? (node.href || '').slice(0, 200) : undefined,
            rect: {
              x: Math.round(rect.left),
              y: Math.round(rect.top),
              width: Math.round(rect.width),
              height: Math.round(rect.height),
            },
          };
          elements.push(entry);
        }
      }

      if (node.shadowRoot) {
        walk(node.shadowRoot);
      }
      walk(node);
    }
  }

  walk(document.body || document.documentElement);

  const fullText = textChunks.join(' ').replace(/\s+/g, ' ').trim();
  const slicedText = fullText.slice(textOffset, textOffset + maxChars);

  return {
    url: window.location.href,
    title: document.title || '',
    isTop: window.top === window,
    scroll: {
      x: Math.round(window.scrollX || 0),
      y: Math.round(window.scrollY || 0),
      width: Math.round(document.documentElement.scrollWidth || 0),
      height: Math.round(document.documentElement.scrollHeight || 0),
      viewport_width: Math.round(window.innerWidth || 0),
      viewport_height: Math.round(window.innerHeight || 0),
    },
    text: slicedText,
    total_text_chars: fullText.length,
    text_offset: textOffset,
    truncated: textOffset + slicedText.length < fullText.length,
    elements,
    iframeRects,
  };
}

export function performFrameAction(payload) {
  const p = payload || {};
  const OVERLAY_ID = '__agy_chrome_bridge_overlay__';

  function queryDeep(selector, root) {
    const start = root || document;
    const direct = start.querySelector ? start.querySelector(selector) : null;
    if (direct && direct.id !== OVERLAY_ID) return direct;
    const all = start.querySelectorAll ? start.querySelectorAll('*') : [];
    for (let i = 0; i < all.length; i++) {
      if (all[i].id === OVERLAY_ID) continue;
      if (all[i].shadowRoot) {
        const found = queryDeep(selector, all[i].shadowRoot);
        if (found) return found;
      }
    }
    return null;
  }

  function resolveTarget() {
    if (p.localRef) {
      const reg = window.__agyBridgeRegistry;
      if (!reg || !reg.map) {
        return { error: 'Page snapshot expired. Call chrome_get_page_state again.' };
      }
      if (p.snapshotId && reg.snapshotId !== p.snapshotId) {
        return { error: 'Element ref belongs to a previous snapshot. Call chrome_get_page_state again.' };
      }
      const el = reg.map.get(p.localRef);
      if (!el || !el.isConnected) {
        return { error: 'Target element is no longer connected to the DOM. Call chrome_get_page_state again.' };
      }
      return { el };
    }
    if (p.selector) {
      const el = queryDeep(p.selector, document);
      if (!el) return { error: `No element matched selector: ${p.selector}` };
      return { el };
    }
    return { el: null };
  }

  function parseKeyChord(chord) {
    const parts = String(chord || '').split('+').map((s) => s.trim()).filter(Boolean);
    let ctrlKey = false;
    let altKey = false;
    let shiftKey = false;
    let metaKey = false;
    let key = parts[parts.length - 1] || '';
    for (let i = 0; i < parts.length - 1; i++) {
      const m = parts[i].toLowerCase();
      if (m === 'control' || m === 'ctrl') ctrlKey = true;
      else if (m === 'alt' || m === 'option') altKey = true;
      else if (m === 'shift') shiftKey = true;
      else if (m === 'meta' || m === 'cmd' || m === 'command') metaKey = true;
    }
    return { key, ctrlKey, altKey, shiftKey, metaKey };
  }

  function dispatchKey(target, keyChord) {
    const info = parseKeyChord(keyChord);
    const evInit = {
      key: info.key,
      code: info.key.length === 1 ? `Key${info.key.toUpperCase()}` : info.key,
      ctrlKey: info.ctrlKey,
      altKey: info.altKey,
      shiftKey: info.shiftKey,
      metaKey: info.metaKey,
      bubbles: true,
      cancelable: true,
      composed: true,
    };
    target.dispatchEvent(new KeyboardEvent('keydown', evInit));
    target.dispatchEvent(new KeyboardEvent('keypress', evInit));
    target.dispatchEvent(new KeyboardEvent('keyup', evInit));
    if (info.key === 'Enter' && target.form && typeof target.form.requestSubmit === 'function') {
      try {
        target.form.requestSubmit();
      } catch (_) {}
    }
  }

  if (p.kind === 'get_rect') {
    const resolved = resolveTarget();
    if (resolved.error) return { ok: false, error: resolved.error };
    if (!resolved.el) return { ok: false, error: 'Missing target ref or selector' };
    resolved.el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
    const r = resolved.el.getBoundingClientRect();
    return {
      ok: true,
      rect: { x: r.left, y: r.top, width: r.width, height: r.height },
      center: { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) },
    };
  }

  if (p.kind === 'click') {
    let target = null;
    let cx = typeof p.x === 'number' ? p.x : null;
    let cy = typeof p.y === 'number' ? p.y : null;

    if (p.localRef || p.selector) {
      const resolved = resolveTarget();
      if (resolved.error) return { ok: false, error: resolved.error };
      target = resolved.el;
      target.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      const r = target.getBoundingClientRect();
      cx = r.left + r.width / 2;
      cy = r.top + r.height / 2;
    } else if (cx !== null && cy !== null) {
      target = document.elementFromPoint(cx, cy);
    }

    if (!target) return { ok: false, error: 'No element found at target' };
    const buttonMap = { left: 0, middle: 1, right: 2 };
    const btn = buttonMap[p.button || 'left'] ?? 0;
    const count = Math.max(1, Number(p.clickCount) || 1);
    const common = {
      bubbles: true,
      cancelable: true,
      composed: true,
      clientX: cx || 0,
      clientY: cy || 0,
      button: btn,
    };

    target.dispatchEvent(new PointerEvent('pointerover', common));
    target.dispatchEvent(new PointerEvent('pointerenter', common));
    target.dispatchEvent(new MouseEvent('mousemove', common));
    for (let i = 1; i <= count; i++) {
      const clickInit = { ...common, detail: i };
      target.dispatchEvent(new PointerEvent('pointerdown', clickInit));
      target.dispatchEvent(new MouseEvent('mousedown', clickInit));
      if (typeof target.focus === 'function') target.focus();
      target.dispatchEvent(new PointerEvent('pointerup', clickInit));
      target.dispatchEvent(new MouseEvent('mouseup', clickInit));
      if (btn === 0) {
        if (i === 1 && typeof target.click === 'function') {
          target.click();
        } else {
          target.dispatchEvent(new MouseEvent('click', clickInit));
        }
      } else if (btn === 2) {
        target.dispatchEvent(new MouseEvent('contextmenu', clickInit));
      }
    }
    if (count >= 2 && btn === 0) {
      target.dispatchEvent(new MouseEvent('dblclick', { ...common, detail: 2 }));
    }
    return { ok: true, tag: target.tagName.toLowerCase(), x: Math.round(cx || 0), y: Math.round(cy || 0) };
  }

  if (p.kind === 'type') {
    const resolved = resolveTarget();
    if (resolved.error) return { ok: false, error: resolved.error };
    const el = resolved.el || document.activeElement;
    if (!el) return { ok: false, error: 'No target element to type into' };
    if (typeof el.scrollIntoView === 'function') {
      el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
    }
    if (typeof el.focus === 'function') el.focus();

    const text = String(p.text ?? '');
    const clearFirst = p.clearFirst !== false;
    const tag = el.tagName ? el.tagName.toUpperCase() : '';

    if (tag === 'INPUT' || tag === 'TEXTAREA') {
      const proto = tag === 'TEXTAREA' ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, 'value');
      const nextVal = clearFirst ? text : String(el.value || '') + text;
      if (desc && typeof desc.set === 'function') {
        desc.set.call(el, nextVal);
      } else {
        el.value = nextVal;
      }
      el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, data: text, inputType: 'insertText' }));
      el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
    } else if (el.isContentEditable) {
      if (clearFirst) {
        el.textContent = text;
      } else {
        el.textContent = (el.textContent || '') + text;
      }
      el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, data: text, inputType: 'insertText' }));
      el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
    } else {
      return { ok: false, error: `Element <${tag.toLowerCase()}> is not editable` };
    }

    if (p.submit) {
      dispatchKey(el, 'Enter');
    }
    return { ok: true, tag: tag.toLowerCase(), length: text.length };
  }

  if (p.kind === 'press_key') {
    const target = document.activeElement || document.body || document.documentElement;
    dispatchKey(target, p.key);
    return { ok: true, key: p.key };
  }

  if (p.kind === 'select_option') {
    const resolved = resolveTarget();
    if (resolved.error) return { ok: false, error: resolved.error };
    const el = resolved.el;
    if (!el || el.tagName !== 'SELECT') {
      return { ok: false, error: 'Target element is not a <select>' };
    }
    let matched = null;
    for (let i = 0; i < el.options.length; i++) {
      const opt = el.options[i];
      if (p.value !== undefined && opt.value === String(p.value)) {
        matched = opt;
        break;
      }
      if (p.label !== undefined && opt.text.trim() === String(p.label).trim()) {
        matched = opt;
        break;
      }
    }
    if (!matched) {
      return { ok: false, error: 'No matching <option> found' };
    }
    el.value = matched.value;
    el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
    return { ok: true, value: matched.value, label: matched.text };
  }

  if (p.kind === 'scroll') {
    const amount = Math.max(50, Number(p.amount) || 600);
    if (p.localRef || p.selector) {
      const resolved = resolveTarget();
      if (resolved.error) return { ok: false, error: resolved.error };
      const el = resolved.el;
      if (p.to === 'into_view' || (!p.direction && !p.to)) {
        el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      } else if (p.to === 'top') {
        el.scrollTop = 0;
      } else if (p.to === 'bottom') {
        el.scrollTop = el.scrollHeight;
      } else if (p.direction === 'down') {
        el.scrollBy(0, amount);
      } else if (p.direction === 'up') {
        el.scrollBy(0, -amount);
      } else if (p.direction === 'right') {
        el.scrollBy(amount, 0);
      } else if (p.direction === 'left') {
        el.scrollBy(-amount, 0);
      }
    } else {
      if (p.to === 'top') {
        window.scrollTo(0, 0);
      } else if (p.to === 'bottom') {
        window.scrollTo(0, document.documentElement.scrollHeight);
      } else if (p.direction === 'up') {
        window.scrollBy(0, -amount);
      } else if (p.direction === 'left') {
        window.scrollBy(-amount, 0);
      } else if (p.direction === 'right') {
        window.scrollBy(amount, 0);
      } else {
        window.scrollBy(0, amount);
      }
    }
    return {
      ok: true,
      scroll_x: Math.round(window.scrollX || 0),
      scroll_y: Math.round(window.scrollY || 0),
    };
  }

  if (p.kind === 'check_wait') {
    if (p.selector) {
      const found = queryDeep(p.selector, document);
      if (!found) return { ok: true, matched: false };
    }
    if (p.text) {
      const bodyText = (document.body ? document.body.innerText || document.body.textContent : '') || '';
      if (!bodyText.includes(String(p.text))) return { ok: true, matched: false };
    }
    if (p.urlContains) {
      if (!window.location.href.includes(String(p.urlContains))) return { ok: true, matched: false };
    }
    return { ok: true, matched: true, url: window.location.href };
  }

  return { ok: false, error: `Unknown frame action kind: ${p.kind}` };
}

export function showControlOverlay() {
  const OVERLAY_ID = '__agy_chrome_bridge_overlay__';
  let host = document.getElementById(OVERLAY_ID);
  if (host) {
    host.style.display = 'block';
    if (window.__agyBridgeOverlayApi) {
      window.__agyBridgeOverlayApi.setPillVisible(true);
    }
    return { ok: true };
  }

  host = document.createElement('div');
  host.id = OVERLAY_ID;
  host.setAttribute('data-agy-bridge-overlay', 'true');
  host.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;';

  const shadow = host.attachShadow({ mode: 'closed' });
  const style = document.createElement('style');
  style.textContent = `
    .frame {
      position: fixed;
      inset: 0;
      border: 3px solid rgba(56, 189, 248, 0.85);
      box-shadow: inset 0 0 16px rgba(37, 99, 235, 0.35);
      pointer-events: none;
      box-sizing: border-box;
      transition: opacity 0.15s ease;
    }
    .pill {
      position: fixed;
      top: 12px;
      right: 12px;
      display: inline-flex;
      align-items: center;
      gap: 10px;
      padding: 6px 12px;
      border-radius: 999px;
      background: rgba(15, 23, 42, 0.92);
      color: #f8fafc;
      font: 600 12px/1.2 -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      box-shadow: 0 6px 20px rgba(0, 0, 0, 0.35);
      border: 1px solid rgba(56, 189, 248, 0.55);
      pointer-events: auto;
      user-select: none;
    }
    .dot {
      width: 8px;
      height: 8px;
      border-radius: 50%;
      background: #38bdf8;
      box-shadow: 0 0 8px #38bdf8;
    }
    button {
      border: none;
      border-radius: 999px;
      padding: 4px 10px;
      background: #f59e0b;
      color: #0f172a;
      font: 700 11px/1 -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      cursor: pointer;
    }
    button:hover {
      background: #fbbf24;
    }
    .cursor {
      position: fixed;
      left: 0;
      top: 0;
      width: 22px;
      height: 22px;
      pointer-events: none;
      opacity: 0;
      transform: translate3d(-100px, -100px, 0);
      transition: transform 0.22s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.15s ease;
      filter: drop-shadow(0 2px 6px rgba(15, 23, 42, 0.65));
    }
    .ripple {
      position: fixed;
      left: 0;
      top: 0;
      width: 14px;
      height: 14px;
      margin-left: -7px;
      margin-top: -7px;
      border-radius: 50%;
      border: 2.5px solid #38bdf8;
      background: rgba(56, 189, 248, 0.25);
      pointer-events: none;
      opacity: 0;
    }
    @keyframes agy-ripple {
      0% { transform: scale(0.5); opacity: 0.95; }
      100% { transform: scale(3.2); opacity: 0; }
    }
    .ripple.active {
      animation: agy-ripple 0.45s ease-out forwards;
    }
    .som-layer {
      position: fixed;
      inset: 0;
      pointer-events: none;
    }
    .som-box {
      position: fixed;
      border: 1.5px solid #f97316;
      background: rgba(249, 115, 22, 0.08);
      box-sizing: border-box;
      pointer-events: none;
    }
    .som-tag {
      position: absolute;
      top: -1px;
      left: -1px;
      padding: 0 4px;
      background: #ea580c;
      color: #ffffff;
      font: 700 10px/14px ui-monospace, SFMono-Regular, Consolas, monospace;
      border-radius: 2px;
      white-space: nowrap;
      box-shadow: 0 1px 3px rgba(0, 0, 0, 0.45);
    }
  `;

  const frame = document.createElement('div');
  frame.className = 'frame';

  const somLayer = document.createElement('div');
  somLayer.className = 'som-layer';

  const cursor = document.createElement('div');
  cursor.className = 'cursor';
  cursor.innerHTML =
    '<svg viewBox="0 0 24 24" width="22" height="22" xmlns="http://www.w3.org/2000/svg">' +
    '<path d="M4 2 L4 20 L9.5 14.8 L14 21 L16.8 19.4 L12.3 13.2 L19.5 13.2 Z" fill="#38bdf8" stroke="#0f172a" stroke-width="1.6" stroke-linejoin="round"/>' +
    '</svg>';

  const ripple = document.createElement('div');
  ripple.className = 'ripple';

  const pill = document.createElement('div');
  pill.className = 'pill';

  const dot = document.createElement('span');
  dot.className = 'dot';
  const label = document.createElement('span');
  label.textContent = 'Antigravity active';
  const pauseBtn = document.createElement('button');
  pauseBtn.type = 'button';
  pauseBtn.textContent = 'Pause';
  pauseBtn.addEventListener('click', () => {
    try {
      if (typeof chrome !== 'undefined' && chrome.runtime && chrome.runtime.sendMessage) {
        chrome.runtime.sendMessage({ type: 'toggle_pause', paused: true });
      }
    } catch (_) {}
    host.remove();
    delete window.__agyBridgeOverlayApi;
  });

  pill.appendChild(dot);
  pill.appendChild(label);
  pill.appendChild(pauseBtn);
  shadow.appendChild(style);
  shadow.appendChild(frame);
  shadow.appendChild(somLayer);
  shadow.appendChild(cursor);
  shadow.appendChild(ripple);
  shadow.appendChild(pill);

  window.__agyBridgeOverlayApi = {
    setPillVisible(visible) {
      const disp = visible ? '' : 'none';
      frame.style.display = disp;
      pill.style.display = disp;
      cursor.style.display = disp;
      ripple.style.display = disp;
    },
    moveCursor(x, y, withRipple) {
      cursor.style.opacity = '1';
      cursor.style.transform = `translate3d(${Math.round(x)}px, ${Math.round(y)}px, 0)`;
      if (withRipple) {
        ripple.style.left = `${Math.round(x)}px`;
        ripple.style.top = `${Math.round(y)}px`;
        ripple.classList.remove('active');
        void ripple.offsetWidth;
        ripple.classList.add('active');
      }
    },
    setSom(items) {
      somLayer.innerHTML = '';
      let count = 0;
      for (const item of items || []) {
        const r = item?.rect;
        if (!r || r.width <= 0 || r.height <= 0) continue;
        const box = document.createElement('div');
        box.className = 'som-box';
        box.style.left = `${Math.max(0, Math.round(r.x))}px`;
        box.style.top = `${Math.max(0, Math.round(r.y))}px`;
        box.style.width = `${Math.round(r.width)}px`;
        box.style.height = `${Math.round(r.height)}px`;
        const tag = document.createElement('span');
        tag.className = 'som-tag';
        tag.textContent = String(item.ref || '');
        box.appendChild(tag);
        somLayer.appendChild(box);
        count += 1;
      }
      return count;
    },
    clearSom() {
      somLayer.innerHTML = '';
    },
  };

  (document.documentElement || document.body).appendChild(host);
  return { ok: true };
}

export function animateCursorTo(x, y, withRipple) {
  const api = window.__agyBridgeOverlayApi;
  if (!api) return { ok: false };
  api.moveCursor(Number(x) || 0, Number(y) || 0, Boolean(withRipple));
  return { ok: true };
}

export function setSomAnnotations(items) {
  const api = window.__agyBridgeOverlayApi;
  if (!api) return { ok: false, count: 0 };
  const count = api.setSom(items || []);
  return { ok: true, count };
}

export function clearSomAnnotations() {
  const api = window.__agyBridgeOverlayApi;
  if (!api) return { ok: false };
  api.clearSom();
  return { ok: true };
}

export function hideControlOverlay() {
  const host = document.getElementById('__agy_chrome_bridge_overlay__');
  if (host) host.remove();
  delete window.__agyBridgeOverlayApi;
  return { ok: true };
}

export function setOverlayVisibilityForScreenshot(hidden, keepSom) {
  const host = document.getElementById('__agy_chrome_bridge_overlay__');
  if (!host) return { ok: true };
  if (keepSom && window.__agyBridgeOverlayApi) {
    host.style.display = 'block';
    window.__agyBridgeOverlayApi.setPillVisible(!hidden);
  } else {
    host.style.display = hidden ? 'none' : 'block';
  }
  return { ok: true };
}
