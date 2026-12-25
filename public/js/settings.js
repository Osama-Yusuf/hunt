// Dashboard globals: $, AGENT_ICONS, Hunt, Onboarding, RexHint, TabPrefs, confirmDialog,
// currentSettings, editorName, editors, esc, loadPorts, requestNotificationPermission,
// runtimeIconHTML, showToast, sourceAction, tildify, updateExportVisibility.
// Preferences shared by the settings form, dashboard and views.
let runtimeDefs = {};
let groupingDepth = 1;

// ── Settings modal ───────────────────────────────────────────────
async function loadSettings() {
  const saveAtStart = appearanceSave;
  const wasSaving = pendingAppearance.length > 0;
  const response = await fetch('/api/settings');
  const settings = await response.json();
  // A PUT may have started or finished while the GET or its body was in flight.
  const appearance = wasSaving || saveAtStart !== appearanceSave
    ? appliedAppearance()
    : { theme: settings.theme || 'dark', palette: settings.palette || 'hunt' };
  currentSettings = settings;
  globalThis.HuntOrb?.apply();
  displayAppearance(appearance);
}

async function openSettings() {
  const [, runtimes] = await Promise.all([loadSettings(), fetch('/api/runtimes').then(r => r.json())]);
  runtimeDefs = runtimes;
  $('showOther').checked = currentSettings.showOtherProcesses || false;
  $('notificationsToggle').checked = currentSettings.notifications !== false;
  $('rexHintToggle').checked = !currentSettings.rexHintOff;
  $('groupingDepth').value = String(currentSettings.groupingDepth ?? 1);
  $('showHistoryToggle').checked = currentSettings.showHistory !== false;
  $('showExportToggle').checked = currentSettings.showExport || false;
  $('usageHistoryToggle').checked = currentSettings.usageHistory !== false;
  $('usageDays').value = String(currentSettings.usageDays ?? 1);
  $('netAlwaysToggle').checked = currentSettings.netAlways === true;
  usageInfo();
  $('tabLabels').value = currentSettings.tabLabels || 'both';
  $('idleAfterHours').value = String(currentSettings.idleAfterHours ?? 24);
  $('autoKillIdle').checked = !!currentSettings.autoKillIdle;
  $('diskLowAlert').checked = currentSettings.diskLowAlert === true;
  $('diskLowGB').value = String(currentSettings.diskLowGB ?? 15);
  $('weeklyClean').checked = currentSettings.weeklyClean === true;
  $('autoUpdateToggle').checked = currentSettings.autoUpdate !== false;
  $('tmuxOpen').value = currentSettings.tmuxOpen === 'terminal' ? 'terminal' : 'hunt';
  if (typeof HuntAlerts !== 'undefined') HuntAlerts.load(); // Mac only
  fillAgentSettings();
  loadAgentModels();
  editors = await fetch('/api/editors').then(r => r.json()).catch(() => []);
  $('editorSelect').innerHTML = editors.length
    ? editors.map(e => `<option ${e === editorName() ? 'selected' : ''}>${esc(e)}</option>`).join('')
    : '<option value="">None installed</option>';

  $('tabToggles').innerHTML = TabPrefs.TABS.filter(t => t.id !== 'home').map(t => `
        <div class="settings-row">
          <div><label for="tabpref-${t.id}">${t.name}</label><div class="sub">${t.blurb}</div></div>
          <label class="toggle"><input type="checkbox" id="tabpref-${t.id}" data-tabpref="${t.id}" ${(currentSettings.hiddenTabs || []).includes(t.id) ? '' : 'checked'} /><span class="toggle-slider"></span></label>
        </div>`).join('');

  const container = $('runtimeToggles');
  container.innerHTML = '';
  Object.entries(runtimeDefs).sort((a, b) => a[1].name.localeCompare(b[1].name)).forEach(([key, rt]) => {
    const enabled = currentSettings.runtimes?.[key]?.enabled ?? true;
    const div = document.createElement('div');
    div.className = 'runtime-toggle';
    div.title = `Matches: ${rt.commands.join(', ') || 'unrecognized processes'}`;
    div.innerHTML = `
          <div class="runtime-toggle-left">
            ${runtimeIconHTML(key, rt.color, rt.icon, 18)}
            <div class="runtime-toggle-info">
              <h4>${rt.name}</h4>
            </div>
          </div>
          <label class="toggle">
            <input type="checkbox" data-runtime="${key}" ${enabled ? 'checked' : ''} />
            <span class="toggle-slider"></span>
          </label>
        `;
    container.appendChild(div);
  });

  if ($('settingsModal').style.display === 'none') settingsFrom = document.activeElement;
  $('settingsModal').style.display = 'block';
  $('settingsNav').querySelector('button.active')?.focus({ focusVisible: false });
}

// Only installed agents can be picked; the list comes from the agents source
function fillAgentSettings() {
  const list = Hunt.sourceData.agents?.agents || [];
  const pick = list.find(a => a.installed && a.id === currentSettings.agent) || list.find(a => a.installed);
  $('agentsEnabled').checked = !!currentSettings.agentsEnabled;
  $('orbToggle').checked = currentSettings.orb !== false;
  $('agentSelect').innerHTML = list.map(a => `<option value="${a.id}" ${a.installed ? '' : 'disabled'} ${a === pick ? 'selected' : ''}>${esc(a.label)}</option>`).join('');
  paintAgentCards();
  $('agentAccess').value = currentSettings.agentReadOnly ? 'readonly' : 'full';
  fillAgentModel();
  $('agentHint').textContent = list.some(a => a.installed) ? 'Runs headless in the background, in its own tmux session' : 'Install Claude Code, Codex or OpenCode to use this';
  dimAgentRows();
}
// Ask Hunt uses the same agent, model and effort; Access is only for runs on a selection
function dimAgentRows() {
  const runs = $('agentsEnabled').checked, any = runs || $('orbToggle').checked;
  document.querySelectorAll('.agents-dep').forEach(r => r.classList.toggle('is-off', !(r.classList.contains('agents-only') ? runs : any)));
}

// The agent as a card with its logo; the hidden select keeps the value the save reads
const AGENT_TINT = { claude: '#D97757', codex: '#10A37F', opencode: '#60A5FA' }; // each agent's own color on its card
function paintAgentCards() {
  const list = Hunt.sourceData.agents?.agents || [];
  const cur = $('agentSelect').value;
  $('agentCards').innerHTML = list.length ? list.map(a => {
    const ico = AGENT_ICONS[a.label];
    const logo = ico ? `<svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor"><path d="${ico.d}"/></svg>` : `<span class="agent-card-glyph">${a.id === 'opencode' ? '\u232C' : '\u2726'}</span>`;
    return `<button type="button" role="radio" aria-checked="${a.id === cur}" class="agent-card ${a.id === cur ? 'on' : ''}" data-agent="${a.id}" ${a.installed ? '' : 'disabled'}
          title="${esc(a.installed ? `${a.label}${a.version ? ' ' + a.version : ''}` : `${a.label} isn't installed`)}" style="--ac:${AGENT_TINT[a.id] || 'var(--text)'}">
          <span class="agent-card-logo">${logo}</span><span class="agent-card-name">${esc(a.label)}</span>${a.installed ? '' : '<em>Not installed</em>'}</button>`;
  }).join('') : '<span class="agent-card-wait">Looking for agents\u2026</span>';
}
// each section's title gets its sidebar icon in a chip
document.querySelectorAll('#settingsModal .settings-pane[data-pane]').forEach(p => {
  const svg = document.querySelector(`#settingsNav button[data-pane="${p.dataset.pane}"] svg`), t = p.querySelector('.pane-title');
  if (svg && t && !t.querySelector('.pane-ico')) t.insertAdjacentHTML('afterbegin', `<span class="pane-ico">${svg.outerHTML}</span>`);
});
$('agentCards').addEventListener('click', e => {
  const b = e.target.closest('[data-agent]:not([disabled])');
  if (!b || b.dataset.agent === $('agentSelect').value) return;
  $('agentSelect').value = b.dataset.agent;
  paintAgentCards();
  $('agentSelect').dispatchEvent(new Event('change', { bubbles: true }));
});

// Model and effort are kept per agent: their model names don't overlap. The lists come from
// the agents themselves (Codex's model cache, `opencode models`); Claude's are its aliases.
let agentModelData = null;
const EFFORT = { minimal: 'Minimal', low: 'Low', medium: 'Medium', high: 'High', xhigh: 'Extra high', max: 'Max', ultra: 'Ultra' };
async function loadAgentModels() {
  const d = await sourceAction('agents', 'models');
  if (d) { agentModelData = d; fillAgentModel(); }
}
function fillAgentModel() {
  const id = $('agentSelect').value, o = agentModelData?.[id] || { models: [], efforts: [] };
  const saved = currentSettings.agentModels?.[id] || '';
  const models = o.models.some(m => m.id === saved) || !saved ? o.models : [{ id: saved, label: saved }, ...o.models];
  const opt = m => `<option value="${esc(m.id)}">${esc(m.label)}${m.desc ? ` \u00B7 ${esc(m.desc)}` : ''}</option>`;
  const groups = [...new Set(models.map(m => m.group).filter(Boolean))];
  $('agentModel').innerHTML = `<option value="">Default${o.default ? ` (${esc(o.default)})` : ''}</option>`
    + (groups.length > 1 ? models.filter(m => !m.group).map(opt).join('') + groups.map(g => `<optgroup label="${esc(g)}">${models.filter(m => m.group === g).map(opt).join('')}</optgroup>`).join('') : models.map(opt).join(''));
  $('agentModel').value = saved;
  $('agentModelHint').textContent = { claude: 'From Claude Code\'s own model list', codex: 'From Codex\'s own model list', opencode: 'Every provider/model OpenCode knows' }[id] || 'What it thinks with';
  fillAgentEffort();
}
// a Codex model lists the efforts it takes; the others take their agent's set
function fillAgentEffort() {
  const id = $('agentSelect').value, o = agentModelData?.[id] || { models: [], efforts: [] };
  const m = o.models.find(x => x.id === $('agentModel').value);
  const saved = currentSettings.agentEffort?.[id] || '';
  // until the lists arrive (or if they never do), keep what's saved so another setting's save can't blank it
  const list = !agentModelData ? (saved ? [saved] : []) : Array.isArray(m?.efforts) ? m.efforts : o.efforts; // [] = takes none
  $('agentEffort').innerHTML = '<option value="">Default</option>' + list.map(e => `<option value="${esc(e)}">${esc(EFFORT[e] || e)}</option>`).join('');
  $('agentEffort').value = list.includes(saved) ? saved : '';
}

let settingsFrom = null; // what had focus, to go back to
function closeSettings() {
  if ($('settingsModal').style.display === 'none') return;
  $('settingsModal').style.display = 'none';
  settingsFrom?.focus?.({ focusVisible: false });
}

// "Saved · Notifications on", "Saved · Python off", "Saved · Grouping depth 2"
function describeChange(el) {
  const row = el?.closest('.settings-row, .runtime-toggle');
  const name = row?.querySelector('h4, label')?.textContent.trim();
  if (!name) return '';
  if (el.type === 'checkbox') return `${name} ${el.checked ? 'on' : 'off'}`;
  return `${name}: ${el.options?.[el.selectedIndex]?.text || el.value}`;
}

function syncAppearanceControls(theme, palette) {
  $('appearanceTheme').value = theme;
  document.querySelectorAll('input[name="palette"]').forEach(input => {
    input.checked = input.value === palette;
  });
}

// Arrowing through swatches previews immediately. Write selections in order.
let appearanceSave = Promise.resolve();
const pendingAppearance = [];
let confirmedAppearance;

function appliedAppearance() {
  return { theme: preferredTheme, palette: document.documentElement.getAttribute('data-palette') };
}

function displayAppearance({ theme, palette }) {
  Object.assign(currentSettings, { theme, palette });
  applyAppearance(theme, palette);
  syncAppearanceControls(theme, palette);
}

function saveAppearance(key, value) {
  if (!pendingAppearance.length) confirmedAppearance = appliedAppearance();
  const patch = { [key]: value };
  pendingAppearance.push(patch);
  displayAppearance({ ...appliedAppearance(), ...patch });
  appearanceSave = appearanceSave.then(async () => {
    const ok = await putSettings(patch);
    pendingAppearance.shift();
    if (ok) Object.assign(confirmedAppearance, patch);
    else {
      displayAppearance(Object.assign({}, confirmedAppearance, ...pendingAppearance));
      showToast('Could not save appearance', 'warn', 'settings');
    }
  });
  return appearanceSave;
}

async function saveSettings(what) {
  const runtimes = {};
  $('runtimeToggles').querySelectorAll('input[data-runtime]').forEach(i => {
    runtimes[i.dataset.runtime] = { enabled: i.checked };
  });

  const notifs = $('notificationsToggle').checked;
  if (notifs) requestNotificationPermission();

  const newDepth = parseInt($('groupingDepth').value);
  groupingDepth = newDepth;

  const body = {
    runtimes,
    showOtherProcesses: $('showOther').checked,
    notifications: notifs,
    // live value unless this toggle changed: a "Don't show again" since the modal opened stays
    rexHintOff: what?.target?.id === 'rexHintToggle' ? !$('rexHintToggle').checked : !!currentSettings.rexHintOff,
    groupingDepth: newDepth,
    showHistory: $('showHistoryToggle').checked,
    showExport: $('showExportToggle').checked,
    usageHistory: $('usageHistoryToggle').checked,
    usageDays: parseInt($('usageDays').value),
    netAlways: $('netAlwaysToggle').checked,
    tabLabels: $('tabLabels').value,
    idleAfterHours: parseInt($('idleAfterHours').value),
    autoKillIdle: $('autoKillIdle').checked,
    diskLowAlert: $('diskLowAlert').checked,
    diskLowGB: parseInt($('diskLowGB').value),
    weeklyClean: $('weeklyClean').checked,
    autoUpdate: $('autoUpdateToggle').checked,
    editor: $('editorSelect').value,
    tmuxOpen: $('tmuxOpen').value,
    agentsEnabled: $('agentsEnabled').checked,
    orb: $('orbToggle').checked,
    ...(!$('orbToggle').checked && { orbAllowed: [] }), // turned off: it asks again next time
    agent: $('agentSelect').value,
    agentReadOnly: $('agentAccess').value === 'readonly',
    agentModels: { ...currentSettings.agentModels, [$('agentSelect').value]: $('agentModel').value.trim() },
    agentEffort: { ...currentSettings.agentEffort, [$('agentSelect').value]: $('agentEffort').value },
    // the toggles only when one changed; otherwise the live value (onboarding may have changed it)
    hiddenTabs: what?.target?.dataset?.tabpref
      ? [...$('tabToggles').querySelectorAll('input[data-tabpref]')].filter(i => !i.checked).map(i => i.dataset.tabpref)
      : currentSettings.hiddenTabs || [],
  };
  // kept now, not after the save: a quick agent switch must spread this, not the old map
  Object.assign(currentSettings, { agentModels: body.agentModels, agentEffort: body.agentEffort });

  const hintBefore = currentSettings.rexHintOff;
  const ok = await putSettings(body);
  if (!ok) return showToast('Could not save settings', 'warn', 'settings');
  // "Don't show again" during the save wins over what this save sent
  if (currentSettings.rexHintOff !== hintBefore) body.rexHintOff = currentSettings.rexHintOff;
  else if (what?.target?.id === 'rexHintToggle' && !body.rexHintOff) globalThis.RexHint?.rearm();

  const tabsChanged = JSON.stringify(TabPrefs.clean(currentSettings.hiddenTabs)) !== JSON.stringify(TabPrefs.clean(body.hiddenTabs));
  currentSettings = { ...currentSettings, ...body };
  if (tabsChanged) Hunt.applyTabs(body.hiddenTabs);
  updateExportVisibility(body.showExport);
  document.documentElement.dataset.tabs = body.tabLabels;
  dimAgentRows();
  globalThis.HuntOrb?.apply();
  const label = typeof what === 'string' ? what : describeChange(what?.target);
  showToast(label ? `Saved \u00B7 ${label}` : 'Settings saved', 'success', 'settings');
  loadPorts(true);
}

$('settingsBtn').addEventListener('click', openSettings);
$('modalClose').addEventListener('click', closeSettings);
// Auto-save: every toggle/select change persists immediately
// runs before the modal's save: the model and effort shown must be the new agent's
$('agentSelect').addEventListener('change', fillAgentModel);
$('agentModel').addEventListener('change', fillAgentEffort);
$('appearancePane').addEventListener('change', event => {
  event.stopPropagation();
  saveAppearance(event.target.name, event.target.value);
});
$('settingsModal').addEventListener('change', saveSettings);
// Esc always closes settings, whatever has focus inside it
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && $('settingsModal').style.display !== 'none' && $('confirmModal').style.display === 'none') {
    e.stopImmediatePropagation();
    closeSettings();
  }
}, true);
$('modalOverlay').addEventListener('click', (e) => { if (e.target === $('modalOverlay')) closeSettings(); });

// ── Settings panes: one section at a time, last one remembered ────
// Version, build, and a check against the newest GitHub release
fetch('/api/version').then(r => r.json()).then(v => { $('appVersion').textContent = v.version; $('appBuild').textContent = v.build; }).catch(() => {});
// The app downloads and verifies updates itself; a browser tab only links to the release
let update = null;
function showUpdate(u) {
  update = u;
  const b = $('updateCheck'), st = $('updateStatus'), pill = $('updateBadge');
  const ready = u.state === 'ready';
  pill.style.display = ready ? '' : 'none';
  pill.textContent = `Restart to update to ${u.latest}`;
  $('autoUpdateRow').style.display = u.canInstall ? '' : 'none';
  b.disabled = u.state === 'checking' || u.state === 'downloading';
  b.textContent = { checking: 'Checking…', downloading: `Downloading${u.progress ? ` ${u.progress}%` : '…'}`, ready: 'Restart to update' }[u.state]
    || (u.available && u.canInstall ? `Install ${u.latest}` : 'Check for updates');
  st.innerHTML = u.state === 'error' ? ' · ' + esc(u.error)
    : !u.checkedAt && !u.available ? ''
    : ' · ' + (!u.available ? "You're on the latest version"
      : u.canInstall ? `<b>${esc(u.latest)}</b> ${ready ? 'is ready' : 'is out'}. <a href="${esc(u.url)}" target="_blank">What's new</a>`
      : `<b>${esc(u.latest)}</b> is out. <a href="${esc(u.url)}" target="_blank">Download it</a>`);
}
async function installUpdate() {
  $('updateBadge').disabled = $('updateCheck').disabled = true;
  $('updateBadge').textContent = $('updateCheck').textContent = update?.state === 'ready' ? 'Restarting…' : 'Downloading…';
  const r = await fetch('/api/update/install', { method: 'POST' }).then(r => r.json()).catch(() => ({ error: 'Hunt stopped answering' }));
  if (r.error) { showToast(r.error, 'warn'); $('updateBadge').disabled = false; fetch('/api/update').then(r => r.json()).then(showUpdate).catch(() => {}); }
}
$('updateBadge').addEventListener('click', installUpdate);
$('updateCheck').addEventListener('click', async () => {
  if (update?.canInstall && (update.state === 'ready' || update.available)) return installUpdate();
  $('updateCheck').disabled = true; $('updateCheck').textContent = 'Checking…';
  const u = await fetch('/api/update').then(r => r.json()).catch(e => ({ error: e.message }));
  if (u.error && !u.state) { $('updateStatus').textContent = ' · ' + u.error; $('updateCheck').textContent = 'Try again'; $('updateCheck').disabled = false; }
  else showUpdate(u.state ? u : { ...update, state: 'error', error: u.error });
});
const PANE_KEY = 'hunt:settings-pane';
function showPane(name) {
  const btns = [...$('settingsNav').querySelectorAll('button[data-pane]')];
  if (!btns.some(b => b.dataset.pane === name)) name = btns[0].dataset.pane;
  btns.forEach(b => b.classList.toggle('active', b.dataset.pane === name));
  document.querySelectorAll('.settings-pane').forEach(p => p.classList.toggle('active', p.dataset.pane === name));
  if (name === 'alerts') HuntAlerts.note();
  try { localStorage.setItem(PANE_KEY, name); } catch {}
}
$('settingsNav').addEventListener('click', (e) => {
  const b = e.target.closest('button[data-pane]');
  if (b) showPane(b.dataset.pane);
});
let initialPane = 'general';
try { initialPane = localStorage.getItem(PANE_KEY) || 'general'; } catch {}
showPane(initialPane);
document.addEventListener('keydown', (e) => {
  if ($('settingsModal').style.display === 'none' || !['ArrowUp', 'ArrowDown'].includes(e.key)) return;
  if (['SELECT', 'INPUT'].includes(e.target.tagName) && e.target.type !== 'checkbox') return;
  e.preventDefault();
  const btns = [...$('settingsNav').querySelectorAll('button[data-pane]')];
  const i = btns.findIndex(b => b.classList.contains('active'));
  showPane(btns[(i + (e.key === 'ArrowDown' ? 1 : btns.length - 1)) % btns.length].dataset.pane);
});

// what the usage history holds, in plain words (usage.rs)
async function usageInfo() {
  const i = await sourceAction('home', 'usageInfo');
  if (!i) return;
  const size = i.bytes >= 1e6 ? `${(i.bytes / 1e6).toFixed(1)} MB` : `${Math.ceil(i.bytes / 1e3)} KB`;
  const keep = +$('usageDays').value * 24, h = i.bytes ? Math.min(keep, (Date.now() - i.since) / 36e5) : 0;
  const dur = h < 1 ? `${Math.max(1, Math.round(h * 60))} min` : `${Math.round(h)} h`;
  $('usageFill').style.width = `${h / keep * 100}%`;
  $('usageInfo').textContent = i.bytes ? `${dur} of ${keep} h · ${size}` : 'Nothing yet';
  $('usageReveal').title = tildify(i.path);
}
$('usageDays').addEventListener('change', usageInfo);
$('usageReveal').addEventListener('click', () => sourceAction('home', 'usageReveal'));
$('clearUsage').addEventListener('click', async () => {
  if (!await confirmDialog('Delete all recorded app usage?', 'This can\'t be undone. Recording carries on if it\'s on.', 'Delete')) return;
  if (await sourceAction('home', 'usageClear')) { showToast('App usage deleted'); usageInfo(); }
});

$('clearHistory').addEventListener('click', async () => {
  if (!await confirmDialog('Clear all port history?', '', 'Clear')) return;
  await fetch('/api/history', { method: 'DELETE' });
  showToast('History cleared');
});

$('showOnboarding').addEventListener('click', () => { closeSettings(); Onboarding.open(currentSettings); });

$('enableAll').addEventListener('click', () => {
  $('runtimeToggles').querySelectorAll('input[data-runtime]').forEach(i => i.checked = true);
  saveSettings('All runtimes on');
});
$('disableAll').addEventListener('click', () => {
  $('runtimeToggles').querySelectorAll('input[data-runtime]').forEach(i => i.checked = false);
  saveSettings('All runtimes off');
});
