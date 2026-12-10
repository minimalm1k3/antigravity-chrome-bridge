import { parseBlockedDomainsInput } from '../shared/state.js';

const elStatusBadge = document.getElementById('status-badge');
const elPauseBtn = document.getElementById('pause-btn');
const elPortInput = document.getElementById('port-input');
const elTokenInput = document.getElementById('token-input');
const elToggleTokenBtn = document.getElementById('toggle-token-btn');
const elAutoPairBtn = document.getElementById('auto-pair-btn');
const elSaveConnectBtn = document.getElementById('save-connect-btn');
const elConnFeedback = document.getElementById('conn-feedback');
const elAccessMode = document.getElementById('access-mode-select');
const elCdpMode = document.getElementById('cdp-mode-select');
const elAllowTabRow = document.getElementById('allow-tab-row');
const elActiveTabLabel = document.getElementById('active-tab-label');
const elAllowTabBtn = document.getElementById('allow-tab-btn');
const elBlockedDomains = document.getElementById('blocked-domains-input');
const elSaveBlocklistBtn = document.getElementById('save-blocklist-btn');
const elResetBlocklistBtn = document.getElementById('reset-blocklist-btn');
const elBlocklistFeedback = document.getElementById('blocklist-feedback');
const elActivityList = document.getElementById('activity-list');

let currentActiveTab = null;

function sendMsg(payload) {
  return new Promise((resolve) => {
    chrome.runtime.sendMessage(payload, (resp) => resolve(resp || { ok: false }));
  });
}

function flash(el, text) {
  el.textContent = text;
  setTimeout(() => {
    if (el.textContent === text) el.textContent = '';
  }, 2000);
}

function formatTime(ts) {
  if (!ts) return '';
  const d = new Date(ts);
  return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

function renderState(resp) {
  if (!resp || !resp.ok) return;
  const { connected, settings, activity, activeTab } = resp;
  currentActiveTab = activeTab || null;

  if (settings.paused) {
    elStatusBadge.textContent = 'Paused';
    elStatusBadge.className = 'badge badge-paused';
    elPauseBtn.textContent = 'Resume';
    elPauseBtn.classList.add('is-paused');
  } else if (connected) {
    elStatusBadge.textContent = 'Connected';
    elStatusBadge.className = 'badge badge-on';
    elPauseBtn.textContent = 'Pause';
    elPauseBtn.classList.remove('is-paused');
  } else {
    elStatusBadge.textContent = 'Disconnected';
    elStatusBadge.className = 'badge badge-off';
    elPauseBtn.textContent = 'Pause';
    elPauseBtn.classList.remove('is-paused');
  }

  elPortInput.value = String(settings.port || 9224);
  elTokenInput.value = settings.token || '';
  elAccessMode.value = settings.accessMode || 'all';
  elCdpMode.value = settings.cdpMode || 'hybrid';
  elBlockedDomains.value = (settings.blockedDomains || []).join('\n');

  if (settings.accessMode === 'allowed_only' && currentActiveTab) {
    elAllowTabRow.classList.remove('hidden');
    elActiveTabLabel.textContent = currentActiveTab.title || currentActiveTab.url || `Tab #${currentActiveTab.id}`;
    elAllowTabBtn.textContent = currentActiveTab.allowed ? 'Revoke this tab' : 'Allow this tab';
  } else {
    elAllowTabRow.classList.add('hidden');
  }

  elActivityList.innerHTML = '';
  if (!activity || activity.length === 0) {
    const empty = document.createElement('li');
    empty.className = 'empty';
    empty.textContent = 'No commands yet.';
    elActivityList.appendChild(empty);
  } else {
    for (const item of activity) {
      const li = document.createElement('li');
      const left = document.createElement('div');
      left.className = 'act-left';

      const toolEl = document.createElement('span');
      toolEl.className = 'act-tool';
      toolEl.textContent = `${item.tool} · ${formatTime(item.ts)}`;

      const domEl = document.createElement('span');
      domEl.className = 'act-domain';
      domEl.textContent = item.domain || '-';

      left.appendChild(toolEl);
      left.appendChild(domEl);

      const statusEl = document.createElement('span');
      const st = item.status || 'OK';
      statusEl.className = `act-status act-${st}`;
      statusEl.textContent = st;

      li.appendChild(left);
      li.appendChild(statusEl);
      elActivityList.appendChild(li);
    }
  }
}

async function refresh() {
  const resp = await sendMsg({ type: 'get_status' });
  renderState(resp);
}

elToggleTokenBtn.addEventListener('click', () => {
  const hidden = elTokenInput.type === 'password';
  elTokenInput.type = hidden ? 'text' : 'password';
  elToggleTokenBtn.textContent = hidden ? 'Hide' : 'Show';
});

elPauseBtn.addEventListener('click', async () => {
  await sendMsg({ type: 'toggle_pause' });
  await refresh();
});

elAutoPairBtn.addEventListener('click', async () => {
  const port = Number(elPortInput.value) || 9224;
  const resp = await sendMsg({ type: 'auto_pair', port });
  if (resp && resp.ok) {
    flash(elConnFeedback, 'Auto-paired & connecting...');
  } else {
    flash(elConnFeedback, resp?.error || 'Auto-pair failed');
  }
  setTimeout(refresh, 400);
});

elSaveConnectBtn.addEventListener('click', async () => {
  const port = Number(elPortInput.value) || 9224;
  const token = elTokenInput.value.trim();
  await sendMsg({ type: 'update_settings', patch: { port, token } });
  await sendMsg({ type: 'reconnect' });
  flash(elConnFeedback, 'Saved & reconnecting...');
  setTimeout(refresh, 400);
});

elAccessMode.addEventListener('change', async () => {
  await sendMsg({ type: 'update_settings', patch: { accessMode: elAccessMode.value } });
  await refresh();
});

elCdpMode.addEventListener('change', async () => {
  await sendMsg({ type: 'update_settings', patch: { cdpMode: elCdpMode.value } });
  await refresh();
});

elAllowTabBtn.addEventListener('click', async () => {
  if (!currentActiveTab) return;
  const type = currentActiveTab.allowed ? 'revoke_tab' : 'allow_tab';
  await sendMsg({ type, tabId: currentActiveTab.id });
  await refresh();
});

elSaveBlocklistBtn.addEventListener('click', async () => {
  const blockedDomains = parseBlockedDomainsInput(elBlockedDomains.value);
  await sendMsg({ type: 'update_settings', patch: { blockedDomains } });
  flash(elBlocklistFeedback, 'Blocklist saved');
  await refresh();
});

elResetBlocklistBtn.addEventListener('click', async () => {
  elBlockedDomains.value = '';
  await sendMsg({ type: 'update_settings', patch: { blockedDomains: [] } });
  flash(elBlocklistFeedback, 'Cleared custom list');
  await refresh();
});

if (typeof chrome !== 'undefined' && chrome.runtime) {
  refresh();
}
