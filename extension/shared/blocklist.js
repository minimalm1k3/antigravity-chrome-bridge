export const BUILTIN_BLOCKED_PATTERNS = [
  'chrome://*',
  'chrome-extension://*',
  'edge://*',
  'about:*',
  'devtools://*',
  'view-source:*',
  'chromewebstore.google.com',
];

const BUILTIN_SCHEMES = [
  'chrome:',
  'chrome-extension:',
  'edge:',
  'about:',
  'devtools:',
  'view-source:',
  'javascript:',
  'data:',
  'blob:',
  'filesystem:',
];

function normalizeHost(host) {
  return String(host || '').trim().toLowerCase().replace(/\.+$/, '');
}

function matchDomainPattern(hostname, rawPattern) {
  const pattern = String(rawPattern || '').trim().toLowerCase();
  if (!pattern) return false;

  // Strip optional scheme / path if user pasted a URL or wildcard host
  let cleaned = pattern;
  if (cleaned.includes('://')) {
    try {
      const u = new URL(cleaned.replace(/\*/g, 'wildcard'));
      cleaned = u.hostname.replace(/wildcard/g, '*');
    } catch (_) {
      cleaned = cleaned.split('://')[1] || cleaned;
    }
  }
  cleaned = normalizeHost(cleaned.split('/')[0].split(':')[0]);
  if (!cleaned) return false;

  const host = normalizeHost(hostname);
  if (cleaned.startsWith('*.')) {
    const base = normalizeHost(cleaned.slice(2));
    if (!base) return false;
    return host === base || host.endsWith('.' + base);
  }
  return host === cleaned;
}

export function isUrlBlocked(url, userPatterns = []) {
  if (!url || typeof url !== 'string') return true;
  const trimmed = url.trim();
  if (!trimmed) return true;

  const lower = trimmed.toLowerCase();
  for (const scheme of BUILTIN_SCHEMES) {
    if (lower.startsWith(scheme)) return true;
  }

  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch (_) {
    return true;
  }

  if (BUILTIN_SCHEMES.includes(parsed.protocol.toLowerCase())) {
    return true;
  }

  const host = normalizeHost(parsed.hostname);
  if (host === 'chromewebstore.google.com' || host === 'chrome.google.com') {
    if (host === 'chromewebstore.google.com' || parsed.pathname.startsWith('/webstore')) {
      return true;
    }
  }

  for (const pattern of userPatterns || []) {
    const p = String(pattern || '').trim();
    if (!p) continue;
    if (p.endsWith(':*') || p.endsWith('://*')) {
      const prefix = p.slice(0, p.indexOf('*')).toLowerCase();
      if (lower.startsWith(prefix)) return true;
    } else if (matchDomainPattern(host, p)) {
      return true;
    }
  }

  return false;
}

export function extractDomain(url) {
  try {
    return new URL(url).hostname || url;
  } catch (_) {
    return url || 'unknown';
  }
}

export function redactTabForAgent(tab, opts = {}) {
  const userBlocked = opts.userBlocked || [];
  const accessMode = opts.accessMode || 'all';
  const allowedTabIds = opts.allowedTabIds || new Set();

  const blocked = isUrlBlocked(tab.url || '', userBlocked);
  const allowed = !blocked && (accessMode !== 'allowed_only' || allowedTabIds.has(tab.id));

  if (blocked) {
    return {
      tab_id: tab.id,
      window_id: tab.windowId,
      active: Boolean(tab.active),
      pinned: Boolean(tab.pinned),
      blocked: true,
      allowed: false,
      url: '[blocked]',
      title: '[blocked]',
    };
  }

  if (!allowed) {
    return {
      tab_id: tab.id,
      window_id: tab.windowId,
      active: Boolean(tab.active),
      pinned: Boolean(tab.pinned),
      blocked: false,
      allowed: false,
      url: '[not allowed]',
      title: '[not allowed]',
    };
  }

  return {
    tab_id: tab.id,
    window_id: tab.windowId,
    active: Boolean(tab.active),
    pinned: Boolean(tab.pinned),
    blocked: false,
    allowed: true,
    url: tab.url || '',
    title: tab.title || '',
  };
}
