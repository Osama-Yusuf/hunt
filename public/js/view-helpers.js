// Dashboard globals: $, AGENT_ICONS, Hunt, Live, RUNTIME_ICONS, closeAllMenus,
// currentSettings, esc, showToast.
// Shared markup, formatting and actions used by dashboard views.
// Sparkline with a soft area under it, and a dashed line where the alarm starts (Home, Containers)
function sparkline(values, { color, limit, w = 148, h = 42 } = {}) {
  if (!(values?.length > 1)) return ''; // one point is no trend
  const { line, limitY, endY } = sparkGeometry(values, limit, w, h);
  // All charts share the same handful of theme colors.
  const id = 'spark-' + color.replace(/[^a-z0-9-]/gi, '');
  if (!$(id)) $('sparkGradients').insertAdjacentHTML('beforeend',
    `<linearGradient id="${id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${color}" stop-opacity=".32"/><stop offset="1" stop-color="${color}" stop-opacity="0"/></linearGradient>`);
  return `<svg class="hspark" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">
        ${limit ? `<line x1="0" x2="${w}" y1="${limitY}" y2="${limitY}" stroke="${color}" stroke-opacity=".45" stroke-dasharray="3 3"/>` : ''}
        <path d="${line}L${w},${h}L0,${h}Z" fill="url(#${id})"/>
        <path d="${line}" fill="none" stroke="${color}" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"/>
        <circle cx="${w}" cy="${endY}" r="2.6" fill="${color}"/>
      </svg>`;
}

function sparkGeometry(values, limit, w, h) {
  const max = Math.max(...values, limit || 0) * 1.08 || 1, min = limit ? 0 : Math.min(...values) * 0.92;
  const x = i => (i / Math.max(1, values.length - 1)) * w, y = v => h - ((v - min) / (max - min || 1)) * (h - 4) - 2;
  const line = values.map((v, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join('');
  return { line, limitY: y(limit), endY: y(values[values.length - 1]) };
}

function updateSpark(slot, values, options) {
  if (!(values?.length > 1)) {
    if (slot.firstChild) slot.replaceChildren();
    slot._values = null;
    return;
  }
  const previous = slot._values;
  if (slot.firstChild && previous?.length === values.length && values.every((v, i) => v === previous[i])) return;
  slot._values = values;
  if (!slot.firstChild) { slot.innerHTML = sparkline(values, options); return; }
  const { limit, w = 148, h = 42 } = options;
  const { line, limitY, endY } = sparkGeometry(values, limit, w, h);
  // sparkline() emits an optional threshold, then fill, stroke and endpoint.
  const svg = slot.firstElementChild;
  const endpoint = svg.lastElementChild;
  const stroke = endpoint.previousElementSibling, fill = stroke.previousElementSibling;
  Live.attr(fill, 'd', line + `L${w},${h}L0,${h}Z`);
  Live.attr(stroke, 'd', line);
  Live.attr(endpoint, 'cy', endY);
  if (limit) {
    const threshold = svg.firstElementChild;
    Live.attr(threshold, 'y1', limitY);
    Live.attr(threshold, 'y2', limitY);
  }
}

function formatMem(mb) {
  if (!mb || mb === 0) return '0 MB';
  if (mb < 1024) return Math.round(mb) + ' MB';
  return (mb / 1024).toFixed(1) + ' GB';
}

// Official logo when we have one, letter badge otherwise
function runtimeIconHTML(key, color, letters, size = 16) {
  const d = RUNTIME_ICONS[key];
  return d
    ? `<svg class="runtime-logo" width="${size}" height="${size}" viewBox="0 0 24 24" fill="${color}" aria-hidden="true"><path d="${d}"/></svg>`
    : `<span class="runtime-icon" style="background:${color}">${esc(letters || '?')}</span>`;
}

// Icon + process name (only when it isn't just the runtime binary) + subtle version
function processCell(p) {
  const cmd = String(p.procName || p.command || '');
  const plain = cmd.toLowerCase().startsWith(p.runtime) || cmd.toLowerCase().startsWith(String(p.runtimeName).toLowerCase());
  const tip = [`${p.runtimeName}${p.version ? ' ' + p.version : ''}`, `process: ${cmd}`, p.exePath, `user: ${p.user}`,
    p.launcher && `launched by ${p.launcher.name}`].filter(Boolean).join('\n');
  // logo, then label with the version stacked underneath
  return `<span class="proc" title="${esc(tip)}">
        ${runtimeIconHTML(p.runtime, p.runtimeColor, p.runtimeIcon)}
        <span class="proc-text">
          <span class="proc-name trunc ${plain ? 'is-runtime' : ''}">${esc(plain ? p.runtimeName : cmd)}</span>
          ${p.version ? `<span class="proc-ver">v${esc(p.version)}</span>` : ''}
        </span>
      </span>`;
}

// Agent logo when we have one, a labeled chip otherwise
// A Claude Code session's state (src-tauri/src/detect.rs): working, needs you, or idle.
// compact: just the icon, the words go in the tooltip (Sessions); otherwise icon and words
const STATE_ICON = window.STATE_ICON = {
  working: '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12h4l3-8 4 16 3-8h4"/></svg>',
  'needs-you': '<svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm-1.2 5h2.4l-.4 7h-1.6zm1.2 8.6a1.4 1.4 0 1 1 0 2.8 1.4 1.4 0 0 1 0-2.8z"/></svg>',
  idle: '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M10 9v6M14 9v6"/></svg>',
};
function agentStateHTML(st, compact) {
  if (!st) return '';
  const mins = st.since ? Math.max(0, Math.floor((Date.now() - st.since) / 60000)) : null;
  const ago = mins == null ? '' : mins < 1 ? 'now' : mins < 60 ? `${mins}m` : mins < 1440 ? `${Math.floor(mins / 60)}h` : `${Math.floor(mins / 1440)}d`;
  const LABEL = { working: 'Working', 'needs-you': 'Needs you', idle: 'Idle' };
  const TIP = {
    working: 'Claude Code is working on a turn',
    'needs-you': 'Waiting on you: a permission prompt or a question',
    idle: 'Finished its turn. Waiting for your next message',
  };
  // subagents and background shells it started that haven't reported back
  const n = (k, w) => st.bg?.[k] ? `${st.bg[k]} ${w}${st.bg[k] > 1 ? 's' : ''}` : '';
  const bg = [n('agents', 'subagent'), n('shells', 'shell')].filter(Boolean).join(', ');
  const tip = `${LABEL[st.status]}${ago ? ` for ${ago}` : ''}\n${TIP[st.status]}${bg ? `\nStill running in the background: ${bg}` : ''}`;
  const chip = bg && !compact ? `<span class="ast-bg">${[n('agents', 'agent'), n('shells', 'shell')].filter(Boolean).join(' · ')}</span>` : '';
  return `<span class="ast ast-${st.status} ${bg ? 'has-bg' : ''} ${compact ? 'compact' : ''}" title="${esc(tip)}">${STATE_ICON[st.status]}${compact ? '' : `<span>${LABEL[st.status]}</span>${ago ? `<em>${ago}</em>` : ''}`}</span>${chip}`;
}

// a coding agent's own name (Claude's session name, else its folder) says more than "claude"
function agentNames(match) {
  return (Hunt.sourceData.coding?.agents || []).filter(match).map(a => a.name);
}
function agentHTML(name, title) {
  const ico = AGENT_ICONS[name];
  return ico
    ? `<span class="agent-ico" title="${esc(title)}"><svg width="13" height="13" viewBox="0 0 24 24" fill="${ico.color}"><path d="${ico.d}"/></svg></span>`
    : `<span class="chip chip-agent" title="${esc(title)}">${esc(name)}</span>`;
}

// Where something runs, as chips: the folder (last two parts; full path on hover, click copies)
// and the git branch. Shared by Home, Ports, Sessions and Agents.
const CHIP_ICO = {
  folder: viewIcon('<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>', 12),
  branch: viewIcon('<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10a6 6 0 0 1-6 6H8"/>', 12),
};
function pathChip(path, extra = '', hint = 'Click to copy') {
  if (!path) return '';
  const short = tildify(path).split('/').filter(Boolean).slice(-2).join('/') || path;
  return `<span class="hchip path-chip" data-path="${esc(path)}" onclick="copyText(this.dataset.path, 'Path')" ${extra} title="${esc(path)}\n${hint}">${CHIP_ICO.folder}<span class="trunc">${esc(short)}</span></span>`;
}
function branchChip(b) {
  return b ? `<span class="hchip br" title="git branch: ${esc(b)}">${CHIP_ICO.branch}<span class="trunc">${esc(b)}</span></span>` : '';
}

function chipsHTML(p) {
  let html = branchChip(p.branch);
  if (p.launcher?.kind === 'agent') html += agentHTML(p.launcher.name, agentNames(a => a.pid == p.launcher.pid)[0] || `Started by ${p.launcher.name}`);
  if (p.tmux) html += `<span class="chip chip-tmux" data-session="${esc(p.tmux.session)}" data-target="${esc(p.tmux.target)}" onclick="attachTmux(this.dataset.session, this.dataset.target)" title="Running in tmux pane ${esc(p.tmux.target)}\nClick to open it">tmux ${esc(p.tmux.session)}</span>`;
  if (p.idle) html += `<span class="chip chip-idle" title="No real CPU activity since ${new Date(p.lastActive).toLocaleString()}">idle ${timeAgo(p.lastActive).replace(' ago', '')}</span>`;
  if (p.dupOf?.length) html += `<span class="chip chip-dup" title="Another server from this folder is running:\n${p.dupOf.map(d => `:${d.port} (pid ${d.pid})`).join('\n')}">also on :${p.dupOf[0].port}</span>`;
  if (p.orphan) html += `<span class="chip chip-orphan" title="Parent process exited: probably left behind by a closed terminal or agent session">orphan</span>`;
  return html;
}

function contextLine(p) {
  return [`port ${p.port}`, `${p.runtimeName}${p.version ? ' ' + p.version : ''}`, `pid ${p.pid}`,
    p.scriptPath, p.branch && `branch ${p.branch}`, p.launcher && `via ${p.launcher.name}`].filter(Boolean).join(' \u00B7 ');
}

// a dev server on your phone: a QR code of this Mac's network address, or why it can't be reached
async function openPhone(port, pid, machineId) {
  closeAllMenus();
  const r = machineId ? await sourceAction('machines', 'portPhone', { id: machineId, port }) : await fetch(`/api/phone/${pid}/${port}`).then(x => x.ok ? x.json() : null).catch(() => null);
  if (!r || (machineId && !r.url)) return showToast('That port is gone', 'warn');
  const ov = document.createElement('div');
  ov.className = 'st-review-ov';
  const cmd = r.fix?.how || '';
  const body = !r.url ? `<p class="ph-note">This Mac has no address on a local network right now. Join the same Wi-Fi as your phone.</p>`
    : r.localOnly ? `<p class="ph-note"><b>Only this Mac can reach it.</b> It listens on localhost, so your phone can't connect.</p>
            <p class="ph-note">${r.fix.tool ? `It's ${esc(r.fix.tool)}: restart` : 'Restart'} it with</p>
            <div class="ph-cmd"><code>${esc(cmd)}</code><button class="hbtn" id="phCopyFix">Copy</button></div>
            <p class="st-fine">Then it's at <code>${esc(r.url)}</code> from any device on your network.</p>`
    : `<div class="ph-qr">${r.qr}</div>
            <div class="ph-cmd"><code>${esc(r.url)}</code><button class="hbtn" id="phCopy">Copy</button></div>
            <p class="st-fine">${r.only ? `It listens on ${esc(r.only)} only, so this works only from a device on that network.` : "Point your phone's camera at it. Your phone has to be on the same Wi-Fi as this Mac."}</p>`;
  ov.innerHTML = `<div class="st-review un-review ph-sheet" role="dialog" aria-modal="true" aria-label="Open on your phone">
        <div class="un-rv-head"><span class="un-ico un-ico-none"><svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="6" y="2" width="12" height="20" rx="2.5"/><line x1="11" y1="18" x2="13" y2="18"/></svg></span><div><h3>Port ${port} on your phone</h3><span>${r.url ? esc(r.url) : 'no network'}</span></div><b></b></div>
        ${body}
        <div class="st-review-btns"><button class="st-go" id="phDone">Done</button></div></div>`;
  document.body.appendChild(ov);
  requestAnimationFrame(() => ov.classList.add('in'));
  const close = () => { ov.classList.remove('in'); setTimeout(() => ov.remove(), 200); document.removeEventListener('keydown', key); };
  const key = e => { if (e.key === 'Escape') close(); };
  document.addEventListener('keydown', key);
  ov.addEventListener('click', e => { if (e.target === ov) close(); });
  ov.querySelector('#phDone').onclick = close;
  ov.querySelector('#phCopy')?.addEventListener('click', () => copyText(r.url, 'URL'));
  ov.querySelector('#phCopyFix')?.addEventListener('click', () => copyText(cmd, 'Flag'));
  ov.querySelector('#phDone').focus();
}
window.openPhone = openPhone;

function copyText(text, label) {
  navigator.clipboard.writeText(text).then(() => showToast(`${label} copied`));
}

function timeAgo(ts) {
  const s = Math.max(0, (Date.now() - ts) / 1000);
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}

// In group view the group header already shows the common prefix
function tildify(path) {
  const home = currentSettings.home;
  return home && (path === home || path.startsWith(home + '/')) ? '~' + path.slice(home.length) : path;
}


// CPU: dim at zero, colored only when it's actually busy
const usageBarWidth = mb => Number(Math.max(3, Math.min(mb / 1024 * 40, 40)).toFixed(2)) + 'px';
function cpuClass(cpu) { return cpu >= 80 ? 'cpu-hot' : cpu >= 30 ? 'cpu-warm' : cpu < 0.05 ? 'cpu-zero' : ''; }

function usageColor(val, max) {
  if (val < max * 0.3) return 'var(--green)';
  if (val < max * 0.7) return 'var(--yellow)';
  return 'var(--red)';
}

// Returns the result or null. A view can handle the error inline instead of showing a toast.
// One sheet at a time. A minimized clean hides in a pill but keeps its sheet, so bring it
// back instead of doing nothing: a silent no-op looked like a broken button.
function sheetOpen() {
  if (!document.querySelector('.st-review-ov')) return false;
  document.querySelector('.st-pill')?.click();
  return true;
}

async function sourceAction(source, action, params, onError) {
  const res = await fetch(`/api/sources/${source}/${action}`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(params || {}),
  }).catch(() => null);
  const body = res && await res.json().catch(() => ({}));
  if (res?.ok) return body;
  const message = body?.error || 'Something went wrong';
  if (onError) onError(message);
  else showToast(message, 'warn');
  return null;
}
