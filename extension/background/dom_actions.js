import { extractDomain, isUrlBlocked, redactTabForAgent } from '../shared/blocklist.js';
import {
  animateCursorTo,
  clearSomAnnotations,
  hideControlOverlay,
  performFrameAction,
  scanFrameState,
  setOverlayVisibilityForScreenshot,
  setSomAnnotations,
  showControlOverlay,
} from './content_injected.js';
import {
  captureScreenshotCdp,
  detachTab,
  dispatchTrustedClick,
  dispatchTrustedKey,
  dispatchTrustedType,
  evaluateJs,
  handleConsoleNetwork,
} from './cdp.js';

export const OVERLAY_FADE_MS = 2_500;

// tabId -> { snapshotId, refs: Map<string, { frameId, localRef, topRect }> }
const tabSnapshots = new Map();
// tabId -> timeoutId
const overlayTimers = new Map();

export function translateFrameRect(rect, frameOffset) {
  const ox = Number(frameOffset?.x) || 0;
  const oy = Number(frameOffset?.y) || 0;
  return {
    x: Math.round((Number(rect?.x) || 0) + ox),
    y: Math.round((Number(rect?.y) || 0) + oy),
    width: Math.round(Number(rect?.width) || 0),
    height: Math.round(Number(rect?.height) || 0),
  };
}

export function checkRedirectPolicy(finalUrl, userBlocked = []) {
  if (isUrlBlocked(finalUrl, userBlocked)) {
    return {
      blocked: true,
      code: 'BLOCKED_DOMAIN',
      message: 'Navigation redirected to a blocked domain.',
    };
  }
  return { blocked: false };
}

function bridgeError(code, message, domain) {
  const err = new Error(message);
  err.bridgeCode = code;
  if (domain) err.domain = domain;
  return err;
}

function checkAborted(ctx) {
  if (ctx?.signal?.aborted) {
    const code = ctx.signal.reason === 'PAUSED_BY_USER' ? 'PAUSED_BY_USER' : 'TIMEOUT';
    throw bridgeError(code, `Command aborted (${code}).`);
  }
}

async function resolveTargetTab(tabIdParam, ctx) {
  let tab;
  if (typeof tabIdParam === 'number') {
    try {
      tab = await chrome.tabs.get(tabIdParam);
    } catch (_) {
      throw bridgeError('INVALID_PARAMS', `Tab ${tabIdParam} not found.`);
    }
  } else {
    const [active] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
    if (!active) {
      const [anyActive] = await chrome.tabs.query({ active: true });
      tab = anyActive;
    } else {
      tab = active;
    }
    if (!tab) {
      throw bridgeError('EXECUTION_ERROR', 'No active Chrome tab found.');
    }
  }

  const userBlocked = ctx.settings?.blockedDomains || [];
  if (isUrlBlocked(tab.url || '', userBlocked)) {
    throw bridgeError('BLOCKED_DOMAIN', `Tab ${tab.id} is on a blocked domain.`, '[blocked]');
  }
  if (ctx.settings?.accessMode === 'allowed_only' && !ctx.allowedTabIds.has(tab.id)) {
    throw bridgeError(
      'NOT_ALLOWED',
      `Tab ${tab.id} is not allowed in 'Allowed Tabs Only' mode. Ask the user to click 'Allow this tab' in the extension popup.`
    );
  }
  return tab;
}

async function markTabActiveOverlay(tabId) {
  try {
    await chrome.scripting.executeScript({
      target: { tabId },
      func: showControlOverlay,
    });
  } catch (_) {}

  if (overlayTimers.has(tabId)) {
    clearTimeout(overlayTimers.get(tabId));
  }
  const timer = setTimeout(async () => {
    overlayTimers.delete(tabId);
    try {
      await chrome.scripting.executeScript({
        target: { tabId },
        func: hideControlOverlay,
      });
    } catch (_) {}
  }, OVERLAY_FADE_MS);
  overlayTimers.set(tabId, timer);
}

export async function hideTabOverlay(tabId) {
  if (overlayTimers.has(tabId)) {
    clearTimeout(overlayTimers.get(tabId));
    overlayTimers.delete(tabId);
  }
  try {
    await chrome.scripting.executeScript({
      target: { tabId },
      func: hideControlOverlay,
    });
  } catch (_) {}
}

export async function hideAllOverlays() {
  const tabIds = Array.from(overlayTimers.keys());
  for (const id of tabIds) {
    await hideTabOverlay(id);
  }
}

export async function waitForTabLoad(tabId, waitUntil, signal, opts = {}) {
  const maxWaitMs = opts.maxWaitMs ?? 20000;
  const pollMs = opts.pollMs ?? 150;
  const previousUrl = opts.previousUrl || null;
  const getTab = opts.getTab || ((id) => chrome.tabs.get(id));

  const start = Date.now();
  let sawLoadingOrChange = false;
  let lastTab = null;

  while (Date.now() - start < maxWaitMs) {
    if (signal?.aborted) break;
    const t = await getTab(tabId);
    lastTab = t;
    const curUrl = t.url || '';
    const changedFromPrev = Boolean(previousUrl && curUrl && curUrl !== previousUrl);

    if (t.status === 'loading' || changedFromPrev) {
      sawLoadingOrChange = true;
    }

    if (waitUntil === 'commit') {
      // Wait until tab.url is actually committed (non-empty, and changed from previousUrl if navigating)
      if (curUrl) {
        if (!previousUrl) return t;
        if (changedFromPrev) return t;
        // Same-URL reload or hash-less navigation: wait until we observed loading or grace period elapsed
        if (sawLoadingOrChange && t.status === 'complete') return t;
        if (Date.now() - start >= Math.min(800, maxWaitMs)) return t;
      }
    } else {
      // waitUntil === 'complete'
      if (t.status === 'complete' && curUrl) {
        if (!previousUrl || sawLoadingOrChange || Date.now() - start >= Math.min(400, maxWaitMs)) {
          return t;
        }
      }
    }

    await new Promise((r) => setTimeout(r, pollMs));
  }
  return lastTab || (await getTab(tabId));
}

export function assertFocusSucceeded(focusRes, domain) {
  if (!focusRes || !focusRes.ok) {
    throw bridgeError(
      'EXECUTION_ERROR',
      focusRes?.error || 'Failed to focus target element for trusted typing.',
      domain
    );
  }
}

export async function pollWaitWithSafety(opts) {
  const {
    tabId,
    timeoutMs,
    pollMs = 150,
    userBlocked = [],
    hasCondition,
    getTab,
    checkFrame,
    onBlocked,
    onKeepAlive,
    signal,
    domain,
  } = opts;
  const deadline = Date.now() + timeoutMs;
  let lastKeepAlive = Date.now();

  while (Date.now() < deadline) {
    if (signal?.aborted) {
      const code = signal.reason === 'PAUSED_BY_USER' ? 'PAUSED_BY_USER' : 'TIMEOUT';
      throw bridgeError(code, `Command aborted (${code}).`, domain);
    }

    const currentTab = await getTab(tabId);
    const tabUrl = currentTab?.url || '';
    if (tabUrl && isUrlBlocked(tabUrl, userBlocked)) {
      if (onBlocked) await onBlocked(tabId);
      throw bridgeError('BLOCKED_DOMAIN', 'Tab redirected to a blocked domain during wait.', '[blocked]');
    }

    if (onKeepAlive && Date.now() - lastKeepAlive >= 4000) {
      lastKeepAlive = Date.now();
      await onKeepAlive(tabId);
    }

    if (hasCondition) {
      const res = await checkFrame();
      if (res?.url && isUrlBlocked(res.url, userBlocked)) {
        if (onBlocked) await onBlocked(tabId);
        throw bridgeError('BLOCKED_DOMAIN', 'Tab redirected to a blocked domain during wait.', '[blocked]');
      }
      if (res?.matched) {
        return { ok: true, matched: true, url: res.url || tabUrl };
      }
    }

    await new Promise((r) => setTimeout(r, pollMs));
  }

  if (signal?.aborted) {
    const code = signal.reason === 'PAUSED_BY_USER' ? 'PAUSED_BY_USER' : 'TIMEOUT';
    throw bridgeError(code, `Command aborted (${code}).`, domain);
  }

  if (!hasCondition) {
    return { ok: true, waited_ms: timeoutMs };
  }
  throw bridgeError('TIMEOUT', `Wait condition not met within ${timeoutMs}ms.`, domain);
}

export function filterElementsByQuery(elements, opts = {}) {
  const query = String(opts.query || '').trim().toLowerCase();
  const roleFilter = String(opts.role || '').trim().toLowerCase();
  const tagFilter = String(opts.tag || '').trim().toLowerCase();
  const limit = Math.max(1, Math.min(100, Number(opts.limit) || 20));

  const scored = [];
  for (const el of elements || []) {
    if (roleFilter && String(el.role || '').toLowerCase() !== roleFilter) continue;
    if (tagFilter && String(el.tag || '').toLowerCase() !== tagFilter) continue;
    if (!query) {
      scored.push({ el, score: 1 });
      continue;
    }
    const text = String(el.text || '').toLowerCase();
    const label = String(el.label || '').toLowerCase();
    const placeholder = String(el.placeholder || '').toLowerCase();
    const href = String(el.href || '').toLowerCase();
    const value = String(el.value || '').toLowerCase();

    let score = 0;
    if (text === query || label === query) score = 100;
    else if (text.startsWith(query) || label.startsWith(query)) score = 70;
    else if (text.includes(query) || label.includes(query)) score = 50;
    else if (placeholder.includes(query) || value.includes(query)) score = 35;
    else if (href.includes(query)) score = 20;

    if (score > 0) scored.push({ el, score });
  }
  scored.sort((a, b) => b.score - a.score);
  return scored.slice(0, limit).map((s) => s.el);
}

const SHORT_BATCH_TOOL_MAP = {
  click: 'chrome_click',
  type: 'chrome_type',
  press_key: 'chrome_press_key',
  select_option: 'chrome_select_option',
  scroll: 'chrome_scroll',
  wait: 'chrome_wait',
  navigate: 'chrome_navigate',
  find: 'chrome_find',
  get_page_state: 'chrome_get_page_state',
  activate_tab: 'chrome_activate_tab',
  open_tab: 'chrome_open_tab',
  evaluate: 'chrome_evaluate',
};

export async function runBatchSteps(steps, execStep, opts = {}) {
  const list = Array.isArray(steps) ? steps.slice(0, 20) : [];
  const stopOnError = opts.stopOnError !== false;
  const signal = opts.signal;
  const results = [];
  let aborted = false;

  for (let i = 0; i < list.length; i++) {
    if (signal?.aborted) {
      aborted = true;
      break;
    }
    const raw = list[i] || {};
    const rawName = String(raw.tool || '').trim();
    const fullTool = SHORT_BATCH_TOOL_MAP[rawName] || rawName;
    if (fullTool === 'chrome_batch') {
      const errEntry = { step: i, tool: fullTool, ok: false, error: 'Nested chrome_batch is not allowed.' };
      results.push(errEntry);
      if (stopOnError) break;
      continue;
    }
    try {
      const data = await execStep(fullTool, raw.params || {});
      results.push({ step: i, tool: fullTool, ok: true, data });
    } catch (err) {
      if (signal?.aborted || err?.bridgeCode === 'PAUSED_BY_USER') {
        aborted = true;
        results.push({ step: i, tool: fullTool, ok: false, error: err?.message || 'Aborted', code: err?.bridgeCode || 'PAUSED_BY_USER' });
        break;
      }
      results.push({ step: i, tool: fullTool, ok: false, error: err?.message || String(err), code: err?.bridgeCode || 'EXECUTION_ERROR' });
      if (stopOnError) break;
    }
  }

  return {
    ok: !aborted && results.every((r) => r.ok),
    aborted,
    completed: results.filter((r) => r.ok).length,
    total: list.length,
    results,
  };
}

async function captureTabSnapshot(tab, params, userBlocked) {
  const snapshotId = `${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
  const frameResults = await chrome.scripting.executeScript({
    target: { tabId: tab.id, allFrames: true },
    func: scanFrameState,
    args: [
      {
        includeOffscreen: Boolean(params.include_offscreen),
        maxChars: params.max_chars || 8000,
        textOffset: params.text_offset || 0,
        snapshotId,
      },
    ],
  });

  const topResult = frameResults.find((r) => r.frameId === 0)?.result;
  if (!topResult) {
    throw bridgeError('EXECUTION_ERROR', 'Failed to read top-level document state.', extractDomain(tab.url));
  }

  const refsMap = new Map();
  const unifiedElements = [];
  const textParts = [topResult.text];
  let counter = 0;

  const iframeOffsetBySrc = new Map();
  for (const ifr of topResult.iframeRects || []) {
    if (ifr.src) iframeOffsetBySrc.set(ifr.src, { x: ifr.x, y: ifr.y });
  }

  for (const fr of frameResults) {
    const r = fr.result;
    if (!r) continue;
    if (fr.frameId !== 0 && isUrlBlocked(r.url || '', userBlocked)) {
      continue;
    }
    const offset = fr.frameId === 0 ? { x: 0, y: 0 } : iframeOffsetBySrc.get(r.url) || { x: 0, y: 0 };
    if (fr.frameId !== 0 && r.text) {
      textParts.push(`[iframe ${extractDomain(r.url)}] ${r.text.slice(0, 1500)}`);
    }
    for (const el of r.elements || []) {
      counter += 1;
      const ref = `e${counter}`;
      const topRect = translateFrameRect(el.rect, offset);
      refsMap.set(ref, { frameId: fr.frameId, localRef: el.localRef, topRect });
      unifiedElements.push({
        ref,
        frame_id: fr.frameId,
        tag: el.tag,
        type: el.type,
        role: el.role,
        label: el.label,
        text: el.text,
        placeholder: el.placeholder,
        value: el.value,
        checked: el.checked,
        disabled: el.disabled,
        href: el.href,
        rect: topRect,
      });
    }
  }

  tabSnapshots.set(tab.id, { snapshotId, refs: refsMap, elements: unifiedElements });
  return {
    tab_id: tab.id,
    url: topResult.url,
    title: topResult.title,
    scroll: topResult.scroll,
    text: textParts.filter(Boolean).join('\n\n'),
    total_text_chars: topResult.total_text_chars,
    text_offset: topResult.text_offset,
    truncated: topResult.truncated,
    elements: unifiedElements,
    raw_json: Boolean(params.raw_json),
  };
}

async function execInFrame(tabId, frameId, func, args = []) {
  const results = await chrome.scripting.executeScript({
    target: { tabId, frameIds: [frameId] },
    func,
    args,
  });
  return results?.[0]?.result;
}

function resolveRefEntry(tabId, ref) {
  const snap = tabSnapshots.get(tabId);
  if (!snap) {
    throw bridgeError('INVALID_PARAMS', `No snapshot found for tab ${tabId}. Call chrome_get_page_state first.`);
  }
  const entry = snap.refs.get(ref);
  if (!entry) {
    throw bridgeError('INVALID_PARAMS', `Unknown element ref '${ref}'. Call chrome_get_page_state again.`);
  }
  return { snapshotId: snap.snapshotId, entry };
}

export async function executeTool(tool, params, ctx) {
  checkAborted(ctx);
  const userBlocked = ctx.settings?.blockedDomains || [];
  const alwaysCdp = ctx.settings?.cdpMode === 'always';
  const cdpOpts = { alwaysCdp };

  if (tool === 'chrome_list_tabs') {
    const query = typeof params.window_id === 'number' ? { windowId: params.window_id } : {};
    const tabs = await chrome.tabs.query(query);
    const list = tabs.map((t) =>
      redactTabForAgent(t, {
        userBlocked,
        accessMode: ctx.settings?.accessMode || 'all',
        allowedTabIds: ctx.allowedTabIds,
      })
    );
    await ctx.recordActivity({ tool, status: 'OK', domain: `${list.length} tabs` });
    return { tabs: list };
  }

  if (tool === 'chrome_open_tab') {
    const url = String(params.url || '').trim();
    if (!url || isUrlBlocked(url, userBlocked)) {
      throw bridgeError('BLOCKED_DOMAIN', 'Requested URL is blocked by Chrome Bridge safety rules.', '[blocked]');
    }
    const created = await chrome.tabs.create({
      url,
      active: params.active !== false,
    });
    ctx.onTabCreatedByAgent(created.id);
    const settled = await waitForTabLoad(created.id, params.wait_until || 'complete', ctx.signal);
    checkAborted(ctx);

    const effectiveUrl = settled.url || settled.pendingUrl || '';
    const redirectCheck = checkRedirectPolicy(effectiveUrl, userBlocked);
    if (redirectCheck.blocked) {
      await detachTab(created.id, { purgeLogs: true });
      await hideTabOverlay(created.id);
      throw bridgeError('BLOCKED_DOMAIN', redirectCheck.message, '[blocked]');
    }
    await ctx.recordActivity({ tool, status: 'OK', domain: extractDomain(effectiveUrl || url) });
    return {
      tab_id: settled.id,
      window_id: settled.windowId,
      url: effectiveUrl || url,
      title: settled.title || '',
    };
  }

  if (tool === 'chrome_activate_tab') {
    const tab = await resolveTargetTab(params.tab_id, ctx);
    await chrome.tabs.update(tab.id, { active: true });
    await chrome.windows.update(tab.windowId, { focused: true });
    await ctx.recordActivity({ tool, status: 'OK', domain: extractDomain(tab.url) });
    return { ok: true, tab_id: tab.id, window_id: tab.windowId, url: tab.url, title: tab.title };
  }

  if (tool === 'chrome_close_tab') {
    const tab = await resolveTargetTab(params.tab_id, ctx);
    await detachTab(tab.id);
    tabSnapshots.delete(tab.id);
    await chrome.tabs.remove(tab.id);
    await ctx.recordActivity({ tool, status: 'OK', domain: extractDomain(tab.url) });
    return { ok: true, closed_tab_id: tab.id };
  }

  if (tool === 'chrome_navigate') {
    const tab = await resolveTargetTab(params.tab_id, ctx);
    const previousUrl = tab.url || '';
    const action = params.action || 'goto';
    if (action === 'goto') {
      const url = String(params.url || '').trim();
      if (!url || isUrlBlocked(url, userBlocked)) {
        throw bridgeError('BLOCKED_DOMAIN', 'Destination URL is blocked by Chrome Bridge safety rules.', '[blocked]');
      }
      await chrome.tabs.update(tab.id, { url });
    } else if (action === 'back') {
      await chrome.tabs.goBack(tab.id);
    } else if (action === 'forward') {
      await chrome.tabs.goForward(tab.id);
    } else if (action === 'reload') {
      await chrome.tabs.reload(tab.id);
    } else {
      throw bridgeError('INVALID_PARAMS', `Unknown navigate action: ${action}`);
    }

    const settled = await waitForTabLoad(tab.id, params.wait_until || 'complete', ctx.signal, {
      previousUrl,
    });
    checkAborted(ctx);
    const effectiveUrl = settled.url || settled.pendingUrl || '';
    const redirectCheck = checkRedirectPolicy(effectiveUrl, userBlocked);
    if (redirectCheck.blocked) {
      await detachTab(tab.id, { purgeLogs: true });
      await hideTabOverlay(tab.id);
      throw bridgeError('BLOCKED_DOMAIN', redirectCheck.message, '[blocked]');
    }
    tabSnapshots.delete(tab.id);
    await markTabActiveOverlay(tab.id);
    await ctx.recordActivity({ tool, status: 'OK', domain: extractDomain(effectiveUrl) });
    return {
      ok: true,
      tab_id: settled.id,
      url: effectiveUrl,
      title: settled.title || '',
    };
  }

  if (tool === 'chrome_batch') {
    const defaultTabId = typeof params.tab_id === 'number' ? params.tab_id : undefined;
    const batchResult = await runBatchSteps(
      params.steps,
      async (stepTool, stepParams) => {
        const mergedParams =
          defaultTabId !== undefined && stepParams.tab_id === undefined
            ? { ...stepParams, tab_id: defaultTabId }
            : stepParams;
        return executeTool(stepTool, mergedParams, ctx);
      },
      { signal: ctx.signal, stopOnError: params.stop_on_error !== false }
    );
    if (batchResult.aborted) {
      const code = ctx.signal?.reason === 'PAUSED_BY_USER' ? 'PAUSED_BY_USER' : 'TIMEOUT';
      throw bridgeError(code, `Batch aborted (${code}).`);
    }
    if (params.return_state) {
      const tab = await resolveTargetTab(defaultTabId, ctx);
      batchResult.final_state = await captureTabSnapshot(tab, { max_chars: 4000 }, userBlocked);
    }
    await ctx.recordActivity({ tool, status: batchResult.ok ? 'OK' : 'ERR', domain: `${batchResult.completed}/${batchResult.total} steps` });
    return batchResult;
  }

  // Remaining tools operate on a resolved, non-blocked, allowed tab
  const tab = await resolveTargetTab(params.tab_id, ctx);
  const domain = extractDomain(tab.url);

  if (tool === 'chrome_get_page_state') {
    await markTabActiveOverlay(tab.id);
    const snap = await captureTabSnapshot(tab, params, userBlocked);
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return snap;
  }

  if (tool === 'chrome_find') {
    await markTabActiveOverlay(tab.id);
    const snap = await captureTabSnapshot(
      tab,
      {
        include_offscreen: params.include_offscreen !== false,
        max_chars: 200,
        text_offset: 0,
      },
      userBlocked
    );
    const matches = filterElementsByQuery(snap.elements, {
      query: params.query,
      role: params.role,
      tag: params.tag,
      limit: params.limit,
    });
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return {
      tab_id: tab.id,
      url: snap.url,
      title: snap.title,
      total_elements: snap.elements.length,
      matches,
    };
  }

  if (tool === 'chrome_screenshot') {
    const fullPage = Boolean(params.full_page);
    const annotate = Boolean(params.annotate);
    const format = params.format === 'png' ? 'png' : 'jpeg';
    const quality = Math.max(10, Math.min(100, Number(params.quality) || 75));

    if (annotate) {
      await markTabActiveOverlay(tab.id);
      let snap = tabSnapshots.get(tab.id);
      if (!snap || !snap.elements) {
        await captureTabSnapshot(tab, { include_offscreen: false, max_chars: 200 }, userBlocked);
        snap = tabSnapshots.get(tab.id);
      }
      const somItems = (snap?.elements || []).slice(0, 120).map((e) => ({ ref: e.ref, rect: e.rect }));
      try {
        await chrome.scripting.executeScript({
          target: { tabId: tab.id },
          func: setSomAnnotations,
          args: [somItems],
        });
      } catch (_) {}
    }

    // Briefly hide overlay frame/pill (keeping Set-of-Marks badges when annotate=true)
    try {
      await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        func: setOverlayVisibilityForScreenshot,
        args: [true, annotate],
      });
    } catch (_) {}

    try {
      const win = await chrome.windows.get(tab.windowId);
      const canQuietCapture = !fullPage && !alwaysCdp && tab.active && win.state !== 'minimized';

      let shot;
      if (canQuietCapture) {
        const dataUrl = await chrome.tabs.captureVisibleTab(tab.windowId, {
          format,
          quality: format === 'jpeg' ? quality : undefined,
        });
        const comma = dataUrl.indexOf(',');
        const base64 = comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl;
        shot = {
          base64,
          mime_type: format === 'png' ? 'image/png' : 'image/jpeg',
          full_page: false,
          annotated: annotate,
          via: 'captureVisibleTab',
        };
      } else {
        if (tab.discarded || win.state === 'minimized') {
          throw bridgeError(
            'EXECUTION_ERROR',
            `Tab ${tab.id} is discarded or its window is minimized. Call chrome_activate_tab first to capture it.`,
            domain
          );
        }
        shot = await captureScreenshotCdp(tab.id, { fullPage, format, quality }, cdpOpts);
        shot.annotated = annotate;
      }

      await ctx.recordActivity({ tool, status: 'OK', domain });
      return {
        ...shot,
        tab_id: tab.id,
        url: tab.url,
        title: tab.title,
      };
    } finally {
      if (annotate) {
        try {
          await chrome.scripting.executeScript({
            target: { tabId: tab.id },
            func: clearSomAnnotations,
          });
        } catch (_) {}
      }
      try {
        await chrome.scripting.executeScript({
          target: { tabId: tab.id },
          func: setOverlayVisibilityForScreenshot,
          args: [false, false],
        });
      } catch (_) {}
    }
  }

  if (tool === 'chrome_click') {
    await markTabActiveOverlay(tab.id);
    const beforeUrl = tab.url || '';
    const useTrusted = Boolean(params.trusted) || alwaysCdp;
    const button = params.button || 'left';
    const clickCount = Math.max(1, Number(params.click_count) || 1);
    const waitNav = params.wait_for_navigation !== false;

    let clickRes;
    if (useTrusted) {
      let x = params.x;
      let y = params.y;
      if (params.ref) {
        const { snapshotId, entry } = resolveRefEntry(tab.id, params.ref);
        if (entry.frameId === 0) {
          const rectRes = await execInFrame(tab.id, 0, performFrameAction, [
            { kind: 'get_rect', localRef: entry.localRef, snapshotId },
          ]);
          if (!rectRes?.ok) throw bridgeError('EXECUTION_ERROR', rectRes?.error || 'Failed to locate element', domain);
          x = rectRes.center.x;
          y = rectRes.center.y;
        } else {
          x = Math.round(entry.topRect.x + entry.topRect.width / 2);
          y = Math.round(entry.topRect.y + entry.topRect.height / 2);
        }
      } else if (params.selector) {
        const rectRes = await execInFrame(tab.id, 0, performFrameAction, [
          { kind: 'get_rect', selector: params.selector },
        ]);
        if (!rectRes?.ok) throw bridgeError('EXECUTION_ERROR', rectRes?.error || 'Selector not found', domain);
        x = rectRes.center.x;
        y = rectRes.center.y;
      }
      if (typeof x !== 'number' || typeof y !== 'number') {
        throw bridgeError('INVALID_PARAMS', 'Provide ref, selector, or (x, y) coordinates for chrome_click.', domain);
      }
      try {
        await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: animateCursorTo, args: [x, y, true] });
      } catch (_) {}
      clickRes = await dispatchTrustedClick(tab.id, x, y, button, clickCount, cdpOpts);
    } else {
      let frameId = 0;
      let payload = { kind: 'click', button, clickCount };
      let animCoords = null;
      if (params.ref) {
        const { snapshotId, entry } = resolveRefEntry(tab.id, params.ref);
        frameId = entry.frameId;
        payload.localRef = entry.localRef;
        payload.snapshotId = snapshotId;
        animCoords = {
          x: Math.round(entry.topRect.x + entry.topRect.width / 2),
          y: Math.round(entry.topRect.y + entry.topRect.height / 2),
        };
      } else if (params.selector) {
        payload.selector = params.selector;
      } else if (typeof params.x === 'number' && typeof params.y === 'number') {
        payload.x = params.x;
        payload.y = params.y;
        animCoords = { x: params.x, y: params.y };
      } else {
        throw bridgeError('INVALID_PARAMS', 'Provide ref, selector, or (x, y) coordinates for chrome_click.', domain);
      }

      if (animCoords) {
        try {
          await chrome.scripting.executeScript({
            target: { tabId: tab.id },
            func: animateCursorTo,
            args: [animCoords.x, animCoords.y, true],
          });
        } catch (_) {}
      }

      clickRes = await execInFrame(tab.id, frameId, performFrameAction, [payload]);
      if (!clickRes?.ok) throw bridgeError('EXECUTION_ERROR', clickRes?.error || 'Click failed', domain);
      if (!animCoords && typeof clickRes.x === 'number' && typeof clickRes.y === 'number') {
        try {
          await chrome.scripting.executeScript({
            target: { tabId: tab.id },
            func: animateCursorTo,
            args: [clickRes.x, clickRes.y, true],
          });
        } catch (_) {}
      }
    }

    // Smart post-click navigation detection (returns new URL/title automatically if click navigated!)
    let navigated = false;
    let finalUrl = beforeUrl;
    let finalTitle = tab.title || '';
    if (waitNav) {
      await new Promise((r) => setTimeout(r, 250));
      checkAborted(ctx);
      try {
        const after = await chrome.tabs.get(tab.id);
        const startedNav =
          after.status === 'loading' ||
          Boolean(after.pendingUrl) ||
          (after.url && after.url !== beforeUrl);
        if (startedNav) {
          const settled = await waitForTabLoad(tab.id, 'complete', ctx.signal, {
            previousUrl: beforeUrl,
            maxWaitMs: 6000,
          });
          checkAborted(ctx);
          finalUrl = settled.url || settled.pendingUrl || beforeUrl;
          finalTitle = settled.title || '';
          const redirectCheck = checkRedirectPolicy(finalUrl, userBlocked);
          if (redirectCheck.blocked) {
            await detachTab(tab.id, { purgeLogs: true });
            await hideTabOverlay(tab.id);
            throw bridgeError('BLOCKED_DOMAIN', redirectCheck.message, '[blocked]');
          }
          navigated = true;
          tabSnapshots.delete(tab.id);
          await markTabActiveOverlay(tab.id);
        }
      } catch (err) {
        if (err?.bridgeCode === 'BLOCKED_DOMAIN' || err?.bridgeCode === 'PAUSED_BY_USER') throw err;
      }
    }

    await ctx.recordActivity({ tool, status: 'OK', domain: extractDomain(finalUrl) });
    return {
      ...clickRes,
      navigated,
      url: finalUrl,
      title: finalTitle,
    };
  }

  if (tool === 'chrome_type') {
    await markTabActiveOverlay(tab.id);
    const useTrusted = Boolean(params.trusted) || alwaysCdp;
    let frameId = 0;
    let localRef;
    let snapshotId;
    if (params.ref) {
      const resolved = resolveRefEntry(tab.id, params.ref);
      frameId = resolved.entry.frameId;
      localRef = resolved.entry.localRef;
      snapshotId = resolved.snapshotId;
    }

    if (useTrusted) {
      // Focus target first via DOM click; abort immediately if target ref/selector failed
      if (localRef || params.selector) {
        const focusRes = await execInFrame(tab.id, frameId, performFrameAction, [
          { kind: 'click', localRef, snapshotId, selector: params.selector },
        ]);
        assertFocusSucceeded(focusRes, domain);
      }
      if (params.clear_first !== false) {
        await dispatchTrustedKey(tab.id, 'Control+A', cdpOpts);
        await dispatchTrustedKey(tab.id, 'Backspace', cdpOpts);
      }
      const res = await dispatchTrustedType(tab.id, params.text ?? '', Boolean(params.submit), cdpOpts);
      await ctx.recordActivity({ tool, status: 'OK', domain });
      return res;
    }

    const res = await execInFrame(tab.id, frameId, performFrameAction, [
      {
        kind: 'type',
        localRef,
        snapshotId,
        selector: params.selector,
        text: params.text ?? '',
        clearFirst: params.clear_first !== false,
        submit: Boolean(params.submit),
      },
    ]);
    if (!res?.ok) throw bridgeError('EXECUTION_ERROR', res?.error || 'Type failed', domain);
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return res;
  }

  if (tool === 'chrome_press_key') {
    await markTabActiveOverlay(tab.id);
    const key = String(params.key || '');
    if (!key) throw bridgeError('INVALID_PARAMS', 'Missing required parameter: key', domain);
    const useTrusted = Boolean(params.trusted) || alwaysCdp;
    const res = useTrusted
      ? await dispatchTrustedKey(tab.id, key, cdpOpts)
      : await execInFrame(tab.id, 0, performFrameAction, [{ kind: 'press_key', key }]);
    if (!res?.ok) throw bridgeError('EXECUTION_ERROR', res?.error || 'Press key failed', domain);
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return res;
  }

  if (tool === 'chrome_select_option') {
    await markTabActiveOverlay(tab.id);
    let frameId = 0;
    let localRef;
    let snapshotId;
    if (params.ref) {
      const resolved = resolveRefEntry(tab.id, params.ref);
      frameId = resolved.entry.frameId;
      localRef = resolved.entry.localRef;
      snapshotId = resolved.snapshotId;
    }
    const res = await execInFrame(tab.id, frameId, performFrameAction, [
      {
        kind: 'select_option',
        localRef,
        snapshotId,
        selector: params.selector,
        value: params.value,
        label: params.label,
      },
    ]);
    if (!res?.ok) throw bridgeError('EXECUTION_ERROR', res?.error || 'Select option failed', domain);
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return res;
  }

  if (tool === 'chrome_scroll') {
    await markTabActiveOverlay(tab.id);
    let frameId = 0;
    let localRef;
    let snapshotId;
    if (params.ref) {
      const resolved = resolveRefEntry(tab.id, params.ref);
      frameId = resolved.entry.frameId;
      localRef = resolved.entry.localRef;
      snapshotId = resolved.snapshotId;
    }
    const res = await execInFrame(tab.id, frameId, performFrameAction, [
      {
        kind: 'scroll',
        localRef,
        snapshotId,
        direction: params.direction,
        amount: params.amount,
        to: params.to,
      },
    ]);
    if (!res?.ok) throw bridgeError('EXECUTION_ERROR', res?.error || 'Scroll failed', domain);
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return res;
  }

  if (tool === 'chrome_wait') {
    const timeoutMs = Math.max(100, Math.min(Number(params.timeout_ms) || 10000, 115000));
    const hasCondition = Boolean(params.selector || params.text || params.url_contains);
    await markTabActiveOverlay(tab.id);

    const res = await pollWaitWithSafety({
      tabId: tab.id,
      timeoutMs,
      pollMs: 150,
      userBlocked,
      hasCondition,
      getTab: (id) => chrome.tabs.get(id),
      checkFrame: () =>
        execInFrame(tab.id, 0, performFrameAction, [
          {
            kind: 'check_wait',
            selector: params.selector,
            text: params.text,
            urlContains: params.url_contains,
          },
        ]),
      onBlocked: async (id) => {
        await detachTab(id, { purgeLogs: true });
        await hideTabOverlay(id);
      },
      onKeepAlive: (id) => markTabActiveOverlay(id),
      signal: ctx.signal,
      domain,
    });
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return res;
  }

  if (tool === 'chrome_evaluate') {
    const expression = String(params.expression || '');
    if (!expression.trim()) {
      throw bridgeError('INVALID_PARAMS', 'Missing required parameter: expression', domain);
    }
    await markTabActiveOverlay(tab.id);
    const res = await evaluateJs(tab.id, expression, cdpOpts);
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return res;
  }

  if (tool === 'chrome_console_network') {
    const res = await handleConsoleNetwork(
      tab.id,
      { action: params.action, limit: params.limit },
      cdpOpts
    );
    await ctx.recordActivity({ tool, status: 'OK', domain });
    return res;
  }

  throw bridgeError('INVALID_PARAMS', `Unknown tool: ${tool}`, domain);
}
