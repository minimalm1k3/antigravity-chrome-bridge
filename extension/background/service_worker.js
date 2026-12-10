import { loadSettings, saveSettings, appendActivity, getActivityLog, requestAutoPairToken, buildExtensionWsUrl, isHubReachable } from '../shared/state.js';
import { isUrlBlocked } from '../shared/blocklist.js';
import { executeTool, hideAllOverlays, hideTabOverlay } from './dom_actions.js';
import { detachAll as detachAllCdp, detachTab, setAlwaysCdpMode } from './cdp.js';

const KEEP_ALIVE_ALARM = 'agy_bridge_watchdog';
const PING_INTERVAL_MS = 20_000;
const BACKOFF_STEPS_MS = [1000, 2000, 5000, 10000];

let ws = null;
let wsConnected = false;
let pingTimer = null;
let reconnectTimer = null;
let backoffIndex = 0;
let activeCommand = null; // { requestId, controller }
let settingsCache = null;

// Allowed tab tracking for `allowed_only` mode
const allowedTabIds = new Set();

const automationHandlers = {
  executeTool,
  detachAllCdp,
  hideAllOverlays,
};

async function ensureAutomationLoaded() {
  // Statically imported at module load for MV3 service worker compatibility.
}

async function getSettings() {
  if (!settingsCache) {
    settingsCache = await loadSettings();
  }
  return settingsCache;
}

async function updateBadge(mode) {
  if (typeof chrome === 'undefined' || !chrome.action) return;
  const s = await getSettings();
  const effective = mode || (s.paused ? 'PAUSE' : wsConnected ? 'ON' : 'OFF');
  const styles = {
    ON: { text: 'ON', color: '#16a34a' },
    ACT: { text: 'ACT', color: '#2563eb' },
    PAUSE: { text: 'PAUS', color: '#d97706' },
    OFF: { text: 'OFF', color: '#dc2626' },
  };
  const cfg = styles[effective] || styles.OFF;
  try {
    await chrome.action.setBadgeText({ text: cfg.text });
    await chrome.action.setBadgeBackgroundColor({ color: cfg.color });
  } catch (_) {}
}

function sendWs(obj) {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify(obj));
    return true;
  }
  return false;
}

async function sendStateUpdate() {
  const s = await getSettings();
  sendWs({
    type: 'state_update',
    paused: Boolean(s.paused),
    access_mode: s.accessMode,
    cdp_mode: s.cdpMode,
  });
}

function clearTimers() {
  if (pingTimer) {
    clearInterval(pingTimer);
    pingTimer = null;
  }
  if (reconnectTimer) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
}

function scheduleReconnect() {
  if (reconnectTimer) return;
  const delay = BACKOFF_STEPS_MS[Math.min(backoffIndex, BACKOFF_STEPS_MS.length - 1)];
  backoffIndex = Math.min(backoffIndex + 1, BACKOFF_STEPS_MS.length - 1);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    connectWebSocket();
  }, delay);
}

async function tryAutoPair(port) {
  try {
    const paired = await requestAutoPairToken(port);
    settingsCache = await saveSettings({ token: paired.token, port: paired.port });
    return settingsCache;
  } catch (_) {
    return null;
  }
}

async function connectWebSocket(forceReconnect = false) {
  let s = await getSettings();

  if (ws) {
    if (!forceReconnect && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
      return;
    }
    try {
      ws.onclose = null;
      ws.onerror = null;
      ws.onmessage = null;
      ws.close();
    } catch (_) {}
    ws = null;
  }

  clearTimers();

  // Probe /health silently before creating a WebSocket so Chrome does not log noisy
  // ERR_CONNECTION_REFUSED errors on chrome://extensions while Antigravity/Hub is offline.
  const reachable = await isHubReachable(s.port);
  if (!reachable) {
    wsConnected = false;
    await updateBadge('OFF');
    scheduleReconnect();
    return;
  }

  if (!s.token || !s.token.trim()) {
    const paired = await tryAutoPair(s.port);
    if (paired && paired.token) {
      s = paired;
    } else {
      wsConnected = false;
      await updateBadge('OFF');
      scheduleReconnect();
      return;
    }
  }

  const url = buildExtensionWsUrl(s.port);

  try {
    const sock = new WebSocket(url);
    ws = sock;

    sock.onopen = async () => {
      if (ws !== sock) return;
      wsConnected = true;
      backoffIndex = 0;
      const manifest = chrome.runtime.getManifest();
      const latest = await getSettings();
      // Authenticate via first WebSocket message instead of URL query string (keeps token out of logs)
      sendWs({
        type: 'auth',
        token: latest.token.trim(),
      });
      sendWs({
        type: 'hello',
        extension_version: manifest.version || '0.2.1',
        paused: Boolean(latest.paused),
        access_mode: latest.accessMode,
        cdp_mode: latest.cdpMode,
      });
      await updateBadge();

      pingTimer = setInterval(() => {
        sendWs({ type: 'ping' });
      }, PING_INTERVAL_MS);
    };

    sock.onmessage = async (event) => {
      if (ws !== sock) return;
      let msg;
      try {
        msg = JSON.parse(event.data);
      } catch (_) {
        return;
      }

      if (msg.type === 'pong') {
        return;
      }
      if (msg.type === 'cancel') {
        if (activeCommand && activeCommand.requestId === msg.request_id) {
          activeCommand.controller.abort('CANCELLED');
        }
        return;
      }
      if (msg.type === 'command') {
        handleIncomingCommand(msg);
      }
    };

    sock.onerror = () => {
      // onclose handles cleanup & backoff
    };

    sock.onclose = async () => {
      if (ws !== sock) return;
      const wasConnected = wsConnected;
      ws = null;
      wsConnected = false;
      clearTimers();
      if (activeCommand) {
        activeCommand.controller.abort('DISCONNECTED');
        activeCommand = null;
      }
      // If connection failed before opening (e.g. token rotated/reinstalled), silently refresh via Auto-Pair
      if (!wasConnected) {
        await tryAutoPair((await getSettings()).port);
      }
      await updateBadge('OFF');
      scheduleReconnect();
    };
  } catch (_) {
    wsConnected = false;
    await updateBadge('OFF');
    scheduleReconnect();
  }
}

async function handleIncomingCommand(msg) {
  const { request_id: requestId, tool, params, timeout_ms: timeoutMs } = msg;
  const s = await getSettings();

  if (s.paused) {
    sendWs({
      type: 'result',
      request_id: requestId,
      ok: false,
      error: { code: 'PAUSED_BY_USER', message: 'Chrome Bridge is paused by the user.' },
    });
    return;
  }

  await ensureAutomationLoaded();
  if (!automationHandlers.executeTool) {
    sendWs({
      type: 'result',
      request_id: requestId,
      ok: false,
      error: { code: 'EXECUTION_ERROR', message: 'Automation engine not loaded.' },
    });
    return;
  }

  const controller = new AbortController();
  activeCommand = { requestId, controller };
  await updateBadge('ACT');

  try {
    const result = await automationHandlers.executeTool(tool, params || {}, {
      signal: controller.signal,
      timeoutMs: timeoutMs || 30_000,
      settings: s,
      allowedTabIds,
      onTabCreatedByAgent: (tabId) => allowedTabIds.add(tabId),
      recordActivity: (entry) => appendActivity(entry),
    });

    if (controller.signal.aborted) {
      const reason = controller.signal.reason;
      const code = reason === 'PAUSED_BY_USER' ? 'PAUSED_BY_USER' : 'TIMEOUT';
      sendWs({
        type: 'result',
        request_id: requestId,
        ok: false,
        error: { code, message: `Command aborted (${code}).` },
      });
    } else {
      sendWs({
        type: 'result',
        request_id: requestId,
        ok: true,
        data: result,
      });
    }
  } catch (err) {
    const code = err?.bridgeCode || (controller.signal.aborted ? 'PAUSED_BY_USER' : 'EXECUTION_ERROR');
    const message = err?.message || String(err);
    await appendActivity({ tool, status: code === 'BLOCKED_DOMAIN' ? 'BLOCKED' : 'ERR', domain: err?.domain || '-' });
    sendWs({
      type: 'result',
      request_id: requestId,
      ok: false,
      error: { code, message },
    });
  } finally {
    if (activeCommand && activeCommand.requestId === requestId) {
      activeCommand = null;
    }
    await updateBadge();
  }
}

export async function setPaused(paused) {
  settingsCache = await saveSettings({ paused: Boolean(paused) });
  if (paused) {
    if (activeCommand) {
      activeCommand.controller.abort('PAUSED_BY_USER');
    }
    await ensureAutomationLoaded();
    if (automationHandlers.detachAllCdp) {
      try {
        await automationHandlers.detachAllCdp();
      } catch (_) {}
    }
    if (automationHandlers.hideAllOverlays) {
      try {
        await automationHandlers.hideAllOverlays();
      } catch (_) {}
    }
    await appendActivity({ tool: 'user_pause', status: 'PAUSED', domain: '-' });
  }
  await sendStateUpdate();
  await updateBadge();
  return settingsCache;
}

if (typeof chrome !== 'undefined' && chrome.runtime) {
  chrome.alarms?.create(KEEP_ALIVE_ALARM, { periodInMinutes: 1 });
  chrome.alarms?.onAlarm.addListener((alarm) => {
    if (alarm.name === KEEP_ALIVE_ALARM) {
      connectWebSocket(false);
    }
  });

  chrome.tabs?.onRemoved.addListener((tabId) => {
    allowedTabIds.delete(tabId);
    detachTab(tabId, { purgeLogs: true });
  });

  chrome.tabs?.onUpdated.addListener(async (tabId, changeInfo, tab) => {
    const candidateUrl = changeInfo.url || tab?.url;
    if (!candidateUrl) return;
    const s = await getSettings();
    if (isUrlBlocked(candidateUrl, s.blockedDomains || [])) {
      await detachTab(tabId, { purgeLogs: true });
      await hideTabOverlay(tabId);
    }
  });

  chrome.runtime.onInstalled.addListener(() => {
    chrome.alarms?.create(KEEP_ALIVE_ALARM, { periodInMinutes: 1 });
    connectWebSocket(true);
  });

  chrome.runtime.onStartup.addListener(() => {
    chrome.alarms?.create(KEEP_ALIVE_ALARM, { periodInMinutes: 1 });
    connectWebSocket(true);
  });

  chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
    (async () => {
      if (!msg || !msg.type) {
        sendResponse({ ok: false });
        return;
      }
      if (msg.type === 'get_status') {
        const s = await getSettings();
        const activity = await getActivityLog();
        const [activeTab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
        sendResponse({
          ok: true,
          connected: wsConnected,
          settings: s,
          activity,
          activeTab: activeTab
            ? {
                id: activeTab.id,
                title: activeTab.title || '',
                url: activeTab.url || '',
                allowed: allowedTabIds.has(activeTab.id),
              }
            : null,
        });
        return;
      }
      if (msg.type === 'toggle_pause') {
        const current = await getSettings();
        const nextPaused = typeof msg.paused === 'boolean' ? msg.paused : !current.paused;
        const updated = await setPaused(nextPaused);
        sendResponse({ ok: true, settings: updated });
        return;
      }
      if (msg.type === 'update_settings') {
        const prev = await getSettings();
        settingsCache = await saveSettings(msg.patch || {});
        if (prev.cdpMode !== settingsCache.cdpMode) {
          await setAlwaysCdpMode(settingsCache.cdpMode === 'always');
        }
        const connChanged =
          prev.port !== settingsCache.port || prev.token !== settingsCache.token;
        if (connChanged) {
          backoffIndex = 0;
          await connectWebSocket(true);
        } else {
          await sendStateUpdate();
          await updateBadge();
        }
        sendResponse({ ok: true, connected: wsConnected, settings: settingsCache });
        return;
      }
      if (msg.type === 'reconnect') {
        backoffIndex = 0;
        await connectWebSocket(true);
        sendResponse({ ok: true, connected: wsConnected });
        return;
      }
      if (msg.type === 'auto_pair') {
        const s = await getSettings();
        const port = Number(msg.port) > 0 ? Number(msg.port) : s.port;
        const paired = await tryAutoPair(port);
        if (!paired) {
          sendResponse({ ok: false, error: 'Could not reach local Hub for Auto-Pair. Ensure Antigravity plugin is installed.' });
          return;
        }
        backoffIndex = 0;
        await connectWebSocket(true);
        sendResponse({ ok: true, connected: wsConnected, settings: paired });
        return;
      }
      if (msg.type === 'allow_tab' && typeof msg.tabId === 'number') {
        allowedTabIds.add(msg.tabId);
        sendResponse({ ok: true, allowed: true });
        return;
      }
      if (msg.type === 'revoke_tab' && typeof msg.tabId === 'number') {
        allowedTabIds.delete(msg.tabId);
        sendResponse({ ok: true, allowed: false });
        return;
      }
      sendResponse({ ok: false, error: 'Unknown message type' });
    })();
    return true;
  });

  // Initial connect when service worker wakes
  connectWebSocket(false);
}
