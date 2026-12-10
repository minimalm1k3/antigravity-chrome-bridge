export const DEFAULT_SETTINGS = {
  port: 9224,
  token: '',
  paused: false,
  accessMode: 'all', // 'all' | 'allowed_only'
  cdpMode: 'hybrid', // 'hybrid' | 'always'
  blockedDomains: [],
};

export const MAX_ACTIVITY_ENTRIES = 15;
const SETTINGS_KEY = 'agy_bridge_settings';
const ACTIVITY_KEY = 'agy_bridge_activity';

export function pushActivityEntry(existing, entry) {
  const next = [entry, ...(Array.isArray(existing) ? existing : [])];
  return next.slice(0, MAX_ACTIVITY_ENTRIES);
}

export function parseBlockedDomainsInput(text) {
  return String(text || '')
    .split(/\r?\n|,/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export function buildExtensionWsUrl(port) {
  const p = Number(port) > 0 ? Number(port) : DEFAULT_SETTINGS.port;
  return `ws://127.0.0.1:${p}/ws/extension`;
}

export async function isHubReachable(port, fetchFn = fetch) {
  const p = Number(port) > 0 ? Number(port) : DEFAULT_SETTINGS.port;
  try {
    const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = controller ? setTimeout(() => controller.abort(), 800) : null;
    try {
      const resp = await fetchFn(`http://127.0.0.1:${p}/health`, {
        method: 'GET',
        cache: 'no-store',
        signal: controller ? controller.signal : undefined,
      });
      if (!resp || !resp.ok) return false;
      const data = await resp.json();
      return Boolean(data && data.status === 'ok');
    } finally {
      if (timer) clearTimeout(timer);
    }
  } catch (_) {
    return false;
  }
}

export async function requestAutoPairToken(port, fetchFn = fetch) {
  const p = Number(port) > 0 ? Number(port) : DEFAULT_SETTINGS.port;
  const resp = await fetchFn(`http://127.0.0.1:${p}/pair`, {
    method: 'POST',
    headers: { 'X-Antigravity-Bridge': 'chrome-extension' },
  });
  if (!resp || !resp.ok) {
    throw new Error(`Auto-pair failed with HTTP ${resp ? resp.status : 'network error'}`);
  }
  const data = await resp.json();
  if (!data || !data.token || typeof data.token !== 'string') {
    throw new Error('Auto-pair response did not contain a valid token');
  }
  return { token: data.token.trim(), port: Number(data.port) || p };
}

function hasChromeStorage() {
  return typeof chrome !== 'undefined' && chrome.storage && chrome.storage.local;
}

export async function loadSettings() {
  if (!hasChromeStorage()) return { ...DEFAULT_SETTINGS };
  const raw = await chrome.storage.local.get(SETTINGS_KEY);
  const stored = raw[SETTINGS_KEY] || {};
  return {
    ...DEFAULT_SETTINGS,
    ...stored,
    port: Number(stored.port) > 0 ? Number(stored.port) : DEFAULT_SETTINGS.port,
    blockedDomains: Array.isArray(stored.blockedDomains) ? stored.blockedDomains : [],
  };
}

export async function saveSettings(patch) {
  const current = await loadSettings();
  const merged = {
    ...current,
    ...patch,
    port: Number(patch.port ?? current.port) > 0 ? Number(patch.port ?? current.port) : DEFAULT_SETTINGS.port,
    blockedDomains: Array.isArray(patch.blockedDomains ?? current.blockedDomains)
      ? (patch.blockedDomains ?? current.blockedDomains)
      : [],
  };
  if (hasChromeStorage()) {
    await chrome.storage.local.set({ [SETTINGS_KEY]: merged });
  }
  return merged;
}

export async function getActivityLog() {
  if (!hasChromeStorage()) return [];
  const raw = await chrome.storage.local.get(ACTIVITY_KEY);
  return Array.isArray(raw[ACTIVITY_KEY]) ? raw[ACTIVITY_KEY] : [];
}

export async function appendActivity(entry) {
  const current = await getActivityLog();
  const updated = pushActivityEntry(current, {
    ts: Date.now(),
    ...entry,
  });
  if (hasChromeStorage()) {
    await chrome.storage.local.set({ [ACTIVITY_KEY]: updated });
  }
  return updated;
}
