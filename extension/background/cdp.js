export const CDP_IDLE_DETACH_MS = 1_500;
const MAX_LOG_ENTRIES = 200;

// tabId -> { attached: boolean, idleTimer, captureActive: boolean, alwaysCdp: boolean, console: [], network: [] }
const sessions = new Map();
let listenersRegistered = false;

function getSession(tabId) {
  let s = sessions.get(tabId);
  if (!s) {
    s = {
      attached: false,
      idleTimer: null,
      captureActive: false,
      alwaysCdp: false,
      console: [],
      network: [],
    };
    sessions.set(tabId, s);
  }
  return s;
}

function pushRing(arr, item) {
  arr.push(item);
  if (arr.length > MAX_LOG_ENTRIES) {
    arr.splice(0, arr.length - MAX_LOG_ENTRIES);
  }
}

function ensureGlobalListeners() {
  if (listenersRegistered || typeof chrome === 'undefined' || !chrome.debugger) return;
  listenersRegistered = true;

  chrome.debugger.onDetach.addListener((source) => {
    const tabId = source?.tabId;
    if (typeof tabId !== 'number') return;
    const s = sessions.get(tabId);
    if (s) {
      s.attached = false;
      s.captureActive = false;
      if (s.idleTimer) {
        clearTimeout(s.idleTimer);
        s.idleTimer = null;
      }
    }
  });

  chrome.debugger.onEvent.addListener((source, method, params) => {
    const tabId = source?.tabId;
    if (typeof tabId !== 'number') return;
    const s = sessions.get(tabId);
    if (!s || !s.captureActive) return;

    if (method === 'Runtime.consoleAPICalled') {
      const args = (params?.args || []).map((a) => a.value ?? a.description ?? a.type);
      pushRing(s.console, {
        ts: Date.now(),
        level: params?.type || 'log',
        text: args.map((x) => (typeof x === 'string' ? x : JSON.stringify(x))).join(' ').slice(0, 1000),
      });
    } else if (method === 'Log.entryAdded') {
      const e = params?.entry || {};
      pushRing(s.console, {
        ts: Date.now(),
        level: e.level || 'info',
        source: e.source,
        text: String(e.text || '').slice(0, 1000),
      });
    } else if (method === 'Network.requestWillBeSent') {
      const req = params?.request || {};
      pushRing(s.network, {
        ts: Date.now(),
        event: 'request',
        request_id: params?.requestId,
        method: req.method,
        url: String(req.url || '').slice(0, 500),
        type: params?.type,
      });
    } else if (method === 'Network.responseReceived') {
      const resp = params?.response || {};
      pushRing(s.network, {
        ts: Date.now(),
        event: 'response',
        request_id: params?.requestId,
        status: resp.status,
        mime_type: resp.mimeType,
        url: String(resp.url || '').slice(0, 500),
      });
    } else if (method === 'Network.loadingFailed') {
      pushRing(s.network, {
        ts: Date.now(),
        event: 'failed',
        request_id: params?.requestId,
        error: params?.errorText,
        canceled: Boolean(params?.canceled),
      });
    }
  });
}

function scheduleIdleDetach(tabId) {
  const s = sessions.get(tabId);
  if (!s) return;
  if (s.idleTimer) {
    clearTimeout(s.idleTimer);
    s.idleTimer = null;
  }
  if (s.captureActive || s.alwaysCdp) return;
  s.idleTimer = setTimeout(() => {
    detachTab(tabId);
  }, CDP_IDLE_DETACH_MS);
}

export async function attachIfNeeded(tabId, opts = {}) {
  ensureGlobalListeners();
  const s = getSession(tabId);
  s.alwaysCdp = Boolean(opts.alwaysCdp);

  if (!s.attached) {
    try {
      await chrome.debugger.attach({ tabId }, '1.3');
      s.attached = true;
    } catch (err) {
      const msg = String(err?.message || err);
      if (msg.includes('Already attached')) {
        s.attached = true;
      } else {
        throw err;
      }
    }
  }
  scheduleIdleDetach(tabId);
  return s;
}

export async function sendCdp(tabId, method, params = {}, opts = {}) {
  await attachIfNeeded(tabId, opts);
  const result = await chrome.debugger.sendCommand({ tabId }, method, params);
  scheduleIdleDetach(tabId);
  return result;
}

export async function detachTab(tabId, opts = {}) {
  const s = sessions.get(tabId);
  if (!s) return;
  if (s.idleTimer) {
    clearTimeout(s.idleTimer);
    s.idleTimer = null;
  }
  s.captureActive = false;
  if (opts.purgeLogs) {
    s.console = [];
    s.network = [];
  }
  if (s.attached) {
    s.attached = false;
    try {
      if (typeof chrome !== 'undefined' && chrome.debugger) {
        await chrome.debugger.detach({ tabId });
      }
    } catch (_) {}
  }
}

export async function setAlwaysCdpMode(enabled, detachFn = detachTab) {
  for (const [tabId, s] of sessions.entries()) {
    s.alwaysCdp = Boolean(enabled);
    if (!enabled && s.attached && !s.captureActive) {
      await detachFn(tabId);
    }
  }
}

export function _testRegisterSession(tabId, state) {
  sessions.set(tabId, {
    attached: false,
    idleTimer: null,
    captureActive: false,
    alwaysCdp: false,
    console: [],
    network: [],
    ...state,
  });
}

export function _testGetSession(tabId) {
  return sessions.get(tabId);
}

export async function detachAll() {
  const ids = Array.from(sessions.keys());
  await Promise.all(ids.map((id) => detachTab(id)));
}

export async function evaluateJs(tabId, expression, opts = {}) {
  const res = await sendCdp(
    tabId,
    'Runtime.evaluate',
    {
      expression: String(expression),
      awaitPromise: true,
      returnByValue: true,
      userGesture: true,
    },
    opts
  );
  if (res?.exceptionDetails) {
    const desc =
      res.exceptionDetails.exception?.description ||
      res.exceptionDetails.text ||
      'JavaScript evaluation threw an exception';
    const err = new Error(desc);
    err.bridgeCode = 'EXECUTION_ERROR';
    throw err;
  }
  return {
    value: res?.result?.value ?? null,
    type: res?.result?.type || 'undefined',
    description: res?.result?.description,
  };
}

export async function dispatchTrustedClick(tabId, x, y, button = 'left', clickCount = 1, opts = {}) {
  const btn = button === 'right' ? 'right' : button === 'middle' ? 'middle' : 'left';
  await sendCdp(tabId, 'Input.dispatchMouseEvent', { type: 'mouseMoved', x, y }, opts);
  for (let i = 1; i <= clickCount; i++) {
    await sendCdp(
      tabId,
      'Input.dispatchMouseEvent',
      { type: 'mousePressed', x, y, button: btn, clickCount: i },
      opts
    );
    await sendCdp(
      tabId,
      'Input.dispatchMouseEvent',
      { type: 'mouseReleased', x, y, button: btn, clickCount: i },
      opts
    );
  }
  return { ok: true, trusted: true, x, y, button: btn, click_count: clickCount };
}

function parseCdpKey(chord) {
  const parts = String(chord || '').split('+').map((s) => s.trim()).filter(Boolean);
  let modifiers = 0;
  for (let i = 0; i < parts.length - 1; i++) {
    const m = parts[i].toLowerCase();
    if (m === 'alt' || m === 'option') modifiers |= 1;
    else if (m === 'control' || m === 'ctrl') modifiers |= 2;
    else if (m === 'meta' || m === 'cmd' || m === 'command') modifiers |= 4;
    else if (m === 'shift') modifiers |= 8;
  }
  const key = parts[parts.length - 1] || '';
  const specialCodes = {
    Enter: { code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' },
    Tab: { code: 'Tab', windowsVirtualKeyCode: 9 },
    Escape: { code: 'Escape', windowsVirtualKeyCode: 27 },
    Backspace: { code: 'Backspace', windowsVirtualKeyCode: 8 },
    Delete: { code: 'Delete', windowsVirtualKeyCode: 46 },
    ArrowUp: { code: 'ArrowUp', windowsVirtualKeyCode: 38 },
    ArrowDown: { code: 'ArrowDown', windowsVirtualKeyCode: 40 },
    ArrowLeft: { code: 'ArrowLeft', windowsVirtualKeyCode: 37 },
    ArrowRight: { code: 'ArrowRight', windowsVirtualKeyCode: 39 },
    Space: { code: 'Space', windowsVirtualKeyCode: 32, key: ' ', text: ' ' },
  };
  const sp = specialCodes[key] || {};
  return {
    key: sp.key || key,
    code: sp.code || (key.length === 1 ? `Key${key.toUpperCase()}` : key),
    windowsVirtualKeyCode: sp.windowsVirtualKeyCode || (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0),
    text: modifiers === 0 ? (sp.text || (key.length === 1 ? key : undefined)) : undefined,
    modifiers,
  };
}

export async function dispatchTrustedKey(tabId, keyChord, opts = {}) {
  const k = parseCdpKey(keyChord);
  await sendCdp(
    tabId,
    'Input.dispatchKeyEvent',
    {
      type: k.text ? 'keyDown' : 'rawKeyDown',
      key: k.key,
      code: k.code,
      windowsVirtualKeyCode: k.windowsVirtualKeyCode,
      modifiers: k.modifiers,
      text: k.text,
      unmodifiedText: k.text,
    },
    opts
  );
  await sendCdp(
    tabId,
    'Input.dispatchKeyEvent',
    {
      type: 'keyUp',
      key: k.key,
      code: k.code,
      windowsVirtualKeyCode: k.windowsVirtualKeyCode,
      modifiers: k.modifiers,
    },
    opts
  );
  return { ok: true, trusted: true, key: keyChord };
}

export async function dispatchTrustedType(tabId, text, submit = false, opts = {}) {
  await sendCdp(tabId, 'Input.insertText', { text: String(text ?? '') }, opts);
  if (submit) {
    await dispatchTrustedKey(tabId, 'Enter', opts);
  }
  return { ok: true, trusted: true, length: String(text ?? '').length };
}

export async function captureScreenshotCdp(tabId, { fullPage = false, format = 'jpeg', quality = 75 } = {}, opts = {}) {
  const fmt = format === 'png' ? 'png' : 'jpeg';
  const params = {
    format: fmt,
    captureBeyondViewport: Boolean(fullPage),
  };
  if (fmt === 'jpeg') {
    params.quality = Math.max(10, Math.min(100, Number(quality) || 75));
  }
  const res = await sendCdp(tabId, 'Page.captureScreenshot', params, opts);
  return {
    base64: res?.data || '',
    mime_type: fmt === 'png' ? 'image/png' : 'image/jpeg',
    full_page: Boolean(fullPage),
    via: 'cdp',
  };
}

export async function handleConsoleNetwork(tabId, { action, limit = 50 }, opts = {}) {
  const s = getSession(tabId);
  if (action === 'start') {
    await attachIfNeeded(tabId, opts);
    s.captureActive = true;
    if (s.idleTimer) {
      clearTimeout(s.idleTimer);
      s.idleTimer = null;
    }
    await sendCdp(tabId, 'Runtime.enable', {}, opts);
    await sendCdp(tabId, 'Log.enable', {}, opts);
    await sendCdp(tabId, 'Network.enable', {}, opts);
    return { ok: true, capturing: true, tab_id: tabId };
  }
  if (action === 'read') {
    const cap = Math.max(1, Math.min(200, Number(limit) || 50));
    return {
      ok: true,
      capturing: s.captureActive,
      tab_id: tabId,
      console: s.console.slice(-cap),
      network: s.network.slice(-cap),
    };
  }
  if (action === 'clear') {
    s.console = [];
    s.network = [];
    return { ok: true, cleared: true, tab_id: tabId };
  }
  if (action === 'stop') {
    s.captureActive = false;
    if (!s.alwaysCdp) {
      await detachTab(tabId);
    }
    return { ok: true, capturing: false, tab_id: tabId };
  }
  const err = new Error(`Invalid chrome_console_network action: ${action}`);
  err.bridgeCode = 'INVALID_PARAMS';
  throw err;
}
