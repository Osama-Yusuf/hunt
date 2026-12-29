// Machines tab: servers running hunt-agent, from src-tauri/src/sources/machines.rs.
// A card per machine (your name, emoji or picture, colour), a sheet to add one with the
// scope you choose, and a page per machine with the same tabs as Hunt: Overview (what
// needs you, like Home), Processes, Ports, Containers, Terminal and Settings.
(function () {
  const view = document.getElementById('machinesView');
  const svg = (paths, size = 16, extra = '') => viewIcon(paths, size, ' ' + extra);
  const ICON = {
    plus: svg('<path d="M12 5v14M5 12h14"/>', 14),
    copy: svg('<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>', 13),
    jump: svg('<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>', 13),
    term: svg('<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>', 13),
    shield: svg('<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>', 14),
    check: svg('<path d="m5 12.5 4.5 4.5L19 7.5"/>', 13, 'stroke-width="2.6"'),
    warn: svg('<path d="M12 9v4M12 17h.01"/><path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/>', 13),
    lock: svg('<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>', 13),
    key: svg('<circle cx="7.5" cy="15.5" r="4.5"/><path d="m10.7 12.3 9.3-9.3M17 6l3 3M14 9l2 2"/>', 13),
    net: svg('<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>', 13),
    eye: svg('<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>', 13),
    finger: svg('<path d="M12 11v3a7 7 0 0 1-1.5 4.3"/><path d="M8.5 7.5A4.5 4.5 0 0 1 16.5 10v2.5a11 11 0 0 1-.8 4.1"/><path d="M5.5 9a7 7 0 0 1 13.4-1.5"/><path d="M8 12v1a10 10 0 0 1-1.4 5.2"/><path d="M19.8 13a15 15 0 0 1-.9 4.3"/>', 12),
    stop: svg('<rect x="6" y="6" width="12" height="12" rx="2"/>', 11),
    play: svg('<path d="M7 5v14l11-7z"/>', 11),
    update: svg('<path d="M12 3v12"/><polyline points="7 10 12 15 17 10"/><path d="M5 21h14"/>', 11),
    edit: svg('<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>', 11),
    search: svg('<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>', 14),
    image: svg('<rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="9" cy="9" r="2"/><path d="m21 15-5-5L5 21"/>', 26),
    redo: svg('<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/>', 11),
    hand: svg('<path d="M18 11V6a2 2 0 0 0-4 0v5M14 10V4a2 2 0 0 0-4 0v6M10 10.5V6a2 2 0 0 0-4 0v8"/><path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.9-5.9-2.3l-3.6-3.6a2 2 0 0 1 2.8-2.8L7 15"/>', 13),
    back: svg('<path d="m15 18-6-6 6-6"/>', 16, 'stroke-width="2.4"'),
    close: svg('<path d="M18 6 6 18M6 6l12 12"/>', 11),
    trash: svg('<polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/>', 13),
    server: svg('<rect x="3" y="3" width="18" height="7" rx="2"/><rect x="3" y="14" width="18" height="7" rx="2"/><path d="M7 6.5h.01M7 17.5h.01"/>', 22),
    monitor: svg('<rect x="2" y="3" width="20" height="13" rx="2"/><path d="M8 21h8M12 16v5"/>', 30),
    laptop: svg('<rect x="4" y="4" width="16" height="11" rx="1.5"/><path d="M2 19h20"/>', 22),
    box: svg('<path d="M21 8 12 3 3 8v8l9 5 9-5z"/><path d="m3 8 9 5 9-5M12 13v8"/>', 18),
    pulse: svg('<path d="M3 12h4l3-8 4 16 3-8h4"/>', 18),
    sliders: svg('<path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12M20 18h0"/><circle cx="16" cy="6" r="2"/><circle cx="10" cy="12" r="2"/><circle cx="18" cy="18" r="2"/>', 18),
  };
  const COLORS = ['#60a5fa', '#a78bfa', '#34d399', '#f472b6', '#fbbf24', '#22d3ee', '#fb7185', '#94a3b8'];
  const SCOPES = [
    ['system', 'System', 'CPU, memory, disks, network speed, and host details like OS and model', true],
    ['processes', 'Processes', 'Top CPU and memory users and coding agents, with their owners', true],
    ['ports', 'Listening ports', 'Which ports are open and what holds them', true],
    ['containers', 'Containers', 'Docker containers and their usage. Needs Docker access, which is root-level on most machines', false],
    ['actions', 'Actions', 'Stop processes; start, stop and restart containers. Each one asks for Touch ID on this Mac, and the machine checks it', false],
  ];
  const DISTRO = { ubuntu: '#e95420', debian: '#a80030', fedora: '#51a2da', alpine: '#0d597f', arch: '#1793d1', macos: '#a3a3a3', centos: '#932279', rocky: '#10b981', raspbian: '#c51a4a', nixos: '#7ebae4' };

  const data = () => Hunt.sourceData.machines || { machines: [] };
  const byId = id => data().machines.find(m => m.id === id);
  let openId = null;     // the machine page
  let reach = {};      // id -> { reason } from a TCP check of the SSH port, once per page open and target change
  let muxes = {};      // id -> { loading, sessions, error } over SSH
  let adding = null;     // add sheet state: { step, id, command }
  let updating = null;   // machine whose update sheet is open

  const pct = (a, b) => b ? Math.min(100, a / b * 100) : 0;
  const bytes = n => { const u = ['B', 'KB', 'MB', 'GB', 'TB']; let i = 0; while (n >= 1024 && i < 4) { n /= 1024; i++; } return `${n < 10 && i ? n.toFixed(1) : Math.round(n)} ${u[i]}`; };
  const rate = n => { const u = ['B', 'KB', 'MB', 'GB']; let i = 0; while (n >= 1000 && i < 3) { n /= 1000; i++; } return `${n < 10 && i ? n.toFixed(1) : Math.round(n)} ${u[i]}/s`; };
  const dur = s => { const m = Math.floor(s / 60); return m < 60 ? `${m}m` : m < 1440 ? `${Math.floor(m / 60)}h` : `${Math.floor(m / 1440)}d`; };

  // A Simple Icons logo in its brand colour; near-black brands use the text colour so they show on dark
  const lum = hex => { const [r, g, b] = [0, 2, 4].map(i => parseInt(hex.slice(i, i + 2), 16) / 255); return .2126 * r + .7152 * g + .0722 * b; };
  const brand = (hex, d, px) => `<svg viewBox="0 0 24 24" width="${px}" height="${px}" aria-hidden="true"><path fill="${lum(hex) < .22 || lum(hex) > .92 ? 'var(--text)' : '#' + hex}" d="${d}"/></svg>`;
  function avatar(m, size = 40) {
    const inner = m.picture ? `<img src="/api/machines/${m.id}/picture?v=${m.picture}" alt="">`
      : m.icon ? brand(m.icon.hex, m.icon.path, size * .52)
      : m.emoji ? `<span class="memoji">${esc(m.emoji)}</span>` : ICON.server.replace(/width="28" height="28"/, `width="${size * .5}" height="${size * .5}"`);
    return `<span class="mavatar" style="--mc:${m.color};width:${size}px;height:${size}px">${inner}</span>`;
  }
  // a ring meter: value 0-100
  function ring(v, label, color, size = 54) {
    const r = size / 2 - 5, c = 2 * Math.PI * r, warn = v >= 90 ? 'var(--red)' : v >= 75 ? 'var(--yellow)' : color;
    return `<div class="mring" title="${label} ${Math.round(v)}%"><svg width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">
      <circle cx="${size / 2}" cy="${size / 2}" r="${r}" fill="none" stroke="var(--border-row)" stroke-width="5"/>
      <circle cx="${size / 2}" cy="${size / 2}" r="${r}" fill="none" stroke="${warn}" stroke-width="5" stroke-linecap="round"
        stroke-dasharray="${(v / 100 * c).toFixed(1)} ${c.toFixed(1)}" transform="rotate(-90 ${size / 2} ${size / 2})"/></svg>
      <b>${Math.round(v)}<small>%</small></b><span>${label}</span></div>`;
  }
  const rootDisk = s => (s?.disks || []).find(d => d.mount === '/') || s?.disks?.[0];
  // a tunnel's or bridge's traffic is already in the card that carries it
  const netTotal = s => (s?.net || []).filter(i => !i.virtual).reduce((n, i) => ({ rx: n.rx + i.rx, tx: n.tx + i.tx }), { rx: 0, tx: 0 });
  const statusPill = m => ({
    online: '<span class="mstatus on"><i></i>Online</span>',
    offline: `<span class="mstatus off" title="${esc(m.error || '')}"><i></i>Offline${m.lastSeen ? ` · ${timeAgo(m.lastSeen)}` : ''}</span>`,
    pending: '<span class="mstatus wait"><i></i>Waiting</span>',
    confirm: '<span class="mstatus wait"><i></i>Check its key</span>',
    untrusted: `<span class="mstatus bad" title="${esc(m.error || '')}"><i></i>Key changed</span>`,
  })[m.status] || '';
  const layersOn = m => [true, true, m.networks !== 'any', true, true].filter(Boolean).length;

  function card(m) {
    const s = m.snap, h = s?.host;
    if (m.status === 'pending') return `
      <article class="mcard pending" style="--mc:${m.color}" onclick="HuntViews.machines.openAdd('${m.id}')">
        <header>${avatar(m)}<div class="mtitle"><b>${esc(m.name)}</b><span>${esc(m.host)}:${m.port}</span></div>${statusPill(m)}</header>
        <div class="mradar"><i></i><i></i><i></i><span>${esc(m.note || 'Waiting for the agent…')}</span></div>
        <footer><span>Run the install command on ${esc(m.host)}</span><span class="link">Show command →</span></footer>
      </article>`;
    if (m.status === 'confirm') return `
      <article class="mcard pending" style="--mc:${m.color}" onclick="HuntViews.machines.openAdd('${m.id}')">
        <header>${avatar(m)}<div class="mtitle"><b>${esc(m.name)}</b><span>${esc(m.host)}:${m.port}</span></div>${statusPill(m)}</header>
        <div class="mkey">${esc(m.keyCode)}</div>
        <footer><span>Does the install show this key?</span><span class="link">Check →</span></footer>
      </article>`;
    const d = rootDisk(s), n = netTotal(s);
    return `
      <article class="mcard ${m.status}" style="--mc:${m.color}" onclick="HuntViews.machines.open('${m.id}')">
        <header>${avatar(m)}<div class="mtitle"><b>${esc(m.name)}</b><span>${esc(h ? h.hostname : m.host)}${h?.distro ? ` · ${esc(h.distro)}` : ''}</span></div>${statusPill(m)}</header>
        ${(() => { const l = live(m).filter(i => i.type !== 'offline' && i.severity !== 'done'); return l.length ? `<div class="missues sev-${l.some(i => i.severity === 'critical') ? 'critical' : 'tidy'}">${ICON.warn}${[...new Set(l.map(i => LABEL[i.type]))].join(' · ')}</div>` : ''; })()}
        ${s ? `<div class="mrings">${ring(s.cpu?.usage || 0, 'CPU', 'var(--accent)')}${ring(s.mem ? pct(s.mem.used, s.mem.total) : 0, 'Memory', '#a78bfa')}${ring(d ? pct(d.used, d.total) : 0, 'Disk', '#34d399')}
          <div class="mnet"><span class="down">↓ ${rate(n.rx)}</span><span>↑ ${rate(n.tx)}</span>${sparkline(m.spark?.cpu, { color: 'var(--accent)', w: 96, h: 28 })}</div></div>`
        : `<div class="mempty">${m.status === 'untrusted' ? 'Hunt stopped talking to it: its key isn\'t the one you paired.' : esc(m.error || 'No data yet')}</div>`}
        <footer>
          <span>${h ? `${h.cores} cores · ${bytes(h.memTotal)} · up ${dur(s.uptime)}` : ''}</span>
          <span class="mshield" title="${layersOn(m)} of 5 security layers on">${ICON.shield}${s?.version ? `v${esc(s.version)}` : ''}</span>
        </footer>
      </article>`;
  }

  function render() {
    if (Hunt.tab !== 'machines') return;
    settleUpdates();
    const d = data();
    const list = d.machines;
    for (const id in reach) if (!byId(id)) delete reach[id];
    const on = list.filter(m => m.status === 'online').length;
    const m = openId && byId(openId);
    if (openId && !m) { HuntViews.machines.panel?.close(); openId = null; }
    const regions = Live.regions();
    document.getElementById('viewStats').html = !openId && list.length
      ? `<div class="stat"><span class="status-dot ${on === list.length ? 'running' : 'warn'}"></span><span class="stat-value">${on}/${list.length}</span><span class="stat-label">online</span></div>` : '';
    document.getElementById('viewTools').html = openId ? '' : `<button class="btn-primary madd-icon" title="Add machine" aria-label="Add machine" onclick="HuntViews.machines.openAdd()">${ICON.plus}</button>`;
    if (adding) renderAdd();
    if (m) {
      if (!reach[m.id] && !d.demo) HuntViews.machines.sshCheck(m.id);
      // typing in a field: don't redraw under the cursor; the next scan catches up
      if (view.contains(document.activeElement) && document.activeElement.matches('input')) return;
      setViewResult(0, 0);
      regions.render(view, page(m, regions));
      syncPortChecks();
      HuntViews.machines.panel?.refresh();
      if (mtab === 'storage' && m.snap) HuntMachineDisk.mount(document.getElementById('machineDisk'), m, bytes);
      if (mtab === 'sessions' && !muxes[m.id]) HuntViews.machines.sessions(m.id);
      return;
    }
    stopPortChecks();
    const q = searchInput.value.trim().toLowerCase();
    const shown = list.filter(m => !q || [m.name, m.host, m.snap?.host?.distro, m.snap?.host?.hostname].join(' ').toLowerCase().includes(q));
    setViewResult(shown.length, list.length);
    regions.render(view, !Hunt.sourceData.machines ? '<div class="empty-view">Loading…</div>'
      : list.length ? `<div class="mgrid" ${regions.list(shown.map(m => [m.id, card(m)]))}></div>` : emptyHTML());
  }

  function emptyHTML() {
    return `<section class="mhero">
      <div class="mhero-art">${ICON.monitor}</div>
      <h2>No machines yet</h2>
      <p>See your servers, VMs and Raspberry Pis next to this Mac: vitals, processes, ports and containers.</p>
      <div class="mlink" aria-hidden="true">
        <div class="mlink-node">${ICON.laptop}<span>This Mac</span></div>
        <div class="mlink-wire"><i></i><b>${ICON.lock}</b></div>
        <div class="mlink-node">${ICON.server}<span>Your machine</span></div>
      </div>
      <ol class="msteps">
        <li><b>1</b><span>Tell Hunt where it is</span></li>
        <li><b>2</b><span>Run one command on it</span></li>
        <li><b>3</b><span>Check the key, and it's paired</span></li>
      </ol>
      <button class="btn-primary madd" onclick="HuntViews.machines.openAdd()">${ICON.plus}Add Machine…</button>
      <p class="mfine">${ICON.key}Only this Mac's key gets in, and every action asks for Touch ID.</p>
    </section>`;
  }

  // ── Add a machine ──────────────────────────────────────────────────
  function sheet(id, body, fresh) {
    let el = document.getElementById(id);
    if (!el) {
      el = document.createElement('div');
      el.id = id;
      el.className = 'modal-overlay msheet-overlay';
      el.addEventListener('mousedown', e => { if (e.target === el) close(); });
      document.body.appendChild(el);
    }
    el.style.display = 'flex';
    if (el.dataset.body === body) return el; // same content: leave it, so animations and focus keep running
    el.dataset.body = body;
    // keep what the user typed across live re-renders
    const focus = el.contains(document.activeElement) && document.activeElement.name;
    const keep = fresh ? [] : [...el.querySelectorAll('input[name]')].map(i => [i.name, i.type === 'checkbox' || i.type === 'radio' ? i.checked : i.value, i.value]);
    el.innerHTML = `<div class="modal msheet" role="dialog" aria-modal="true">${body}</div>`;
    for (const [name, v, val] of keep) {
      const i = el.querySelector(`input[name="${name}"]${typeof v === 'boolean' ? `[value="${val}"]` : ''}`);
      if (i) typeof v === 'boolean' ? (i.checked = v) : (i.value = v);
    }
    if (focus) { const i = el.querySelector(`input[name="${focus}"]`); if (i?.setSelectionRange) { i.focus(); i.setSelectionRange(i.value.length, i.value.length); } }
    return el;
  }
  function close() {
    adding = null; look = null; found = null; updating = null;
    document.querySelectorAll('.msheet-overlay').forEach(e => e.remove());
  }
  document.addEventListener('keydown', e => {
    if (e.key !== 'Escape' || Hunt.tab !== 'machines' || document.querySelector('.ph-sheet, .modal-overlay[style*="flex"]:not(.msheet-overlay)')) return;
    if (adding || look || updating) close();
    else if (HuntViews.machines.panel?.isOpen) return;
    else if (openId && !e.target.matches('input')) HuntViews.machines.back();
  });

  function renderAdd() {
    if (!adding) return;
    const m = adding.id && byId(adding.id);
    if (adding.id && !m) return close();
    if (m?.status === 'confirm') return sheet('maddSheet', `
      <div class="modal-header"><div class="modal-title">Check ${esc(m.name)}'s key</div><button class="modal-close" onclick="HuntViews.machines.close()">&times;</button></div>
      <p class="msub">An agent answered with the pairing code. The install on ${esc(m.host)} printed its key as it finished: pair only if it's this one.</p>
      <div class="mkey big">${esc(m.keyCode)}</div>
      <p class="msub">If it differs, something else on the network or on that machine answered first. Hunt forgets it, and you can start over.</p>
      <div class="modal-footer"><button class="hbtn danger" onclick="HuntViews.machines.confirm('${m.id}', false, ${js(m.keyCode)})">It doesn't match</button>
        <button class="btn-primary" onclick="HuntViews.machines.confirm('${m.id}', true, ${js(m.keyCode)})">${ICON.check}It matches</button></div>`);
    if (m && m.status !== 'pending') { // paired while the sheet was open
      return sheet('maddSheet', `<div class="mdone">${avatar(m, 64)}<div class="mdone-check">${ICON.check}</div>
        <h2>${esc(m.name)} is paired</h2><p>Only this Mac can talk to it, over an encrypted link, and it shares only what you picked.</p>
        <button class="btn-primary" onclick="HuntViews.machines.close();HuntViews.machines.open('${m.id}')">Open ${esc(m.name)}</button></div>`);
    }
    if (m) return installStep(m);
    wizard();
  }

  // ── Step 3: run the command, and a short tour of what it does ─────
  // Each stop lights up its part of the command and plays a small loop that shows the idea.
  const TOUR = [
    ['download', 'It fetches the installer and checks it', 'The download must match the installer bundled with Hunt, byte for byte. The installer then only accepts an agent signed with Hunt\'s release key.',
      [/curl -fsSLo "\$d\/i\.sh" \S+/, /grep -q "\^[0-9a-f]+ "/]],
    ['master', 'It trusts only this Mac', 'This Mac\'s key fingerprint is baked in. Anything else that knocks on the agent\'s port is turned away, even on your own network.', [/--master \S+/]],
    ['token', 'A one-time code proves it\'s yours', 'The code works once, within an hour. It goes to the installer on its input, so it never shows up in a command line other users could read.', [/t=[^;]+;/, /IFS= read -r t/]],
    ['scope', 'It shares only what you picked', 'The list is written into the agent\'s settings. Only root on that machine can widen it later, never Hunt.', [/--scope \S+/, /--action-key \S+/]],
    ['sandbox', 'It runs locked down', 'Root access is only needed to set up the service. The agent itself runs as its own user, with no privileges and a 64 MB memory cap.', [/"\$@" "\$d\/i\.sh"/]],
    ['key', 'You check its key', 'When it finishes it prints the agent\'s key. Hunt shows you the same key before it trusts the machine.', []],
  ];
  function marked(cmd, res) {
    const hits = [];
    for (const re of res) { const x = re.exec(cmd); if (x) hits.push([x.index, x.index + x[0].length]); }
    hits.sort((a, b) => a[0] - b[0]);
    let out = '', at = 0;
    for (const [a, b] of hits) if (a >= at) { out += esc(cmd.slice(at, a)) + `<mark>${esc(cmd.slice(a, b))}</mark>`; at = b; }
    return out + esc(cmd.slice(at));
  }
  function tourArt(k, m) {
    const scopes = SCOPES.map(([id, label]) => `<span class="${m.scope?.[id] ? 'on' : ''}">${label}</span>`).join('');
    return {
      download: `<div class="ta-dl"><span class="ta-cloud">${ICON.net}</span><span class="ta-file">${ICON.copy}</span><span class="ta-seal">${ICON.check}</span></div>`,
      master: `<div class="ta-master"><span class="ta-mac">${ICON.laptop}<i>${ICON.key}</i></span><span class="ta-x x1">${ICON.laptop}</span><span class="ta-x x2">${ICON.laptop}</span><span class="ta-srv">${ICON.server}</span><b class="ta-beam"></b></div>`,
      token: `<div class="ta-code">${[0, 1, 2, 3, 4, 5].map(i => `<span style="--i:${i}"></span>`).join('')}<em>used</em></div>`,
      scope: `<div class="ta-scope">${scopes}</div>`,
      sandbox: `<div class="ta-box"><span class="ta-agent">${ICON.shield}</span><div class="ta-mem"><i></i><b>64 MB</b></div><small>user: hunt · no sudo</small></div>`,
      key: `<div class="ta-keys"><code>${esc((m.keyCode || '7F3A 91C2 E04B').slice(0, 14))}</code><span>${ICON.check}</span><code>${esc((m.keyCode || '7F3A 91C2 E04B').slice(0, 14))}</code></div>`,
    }[k];
  }
  function installStep(m) {
    const f = adding, steps = `<ol class="mwz-steps">${STEPS.map((t, i) => `<li class="${i < 2 ? 'done' : 'on'}"><b>${i < 2 ? ICON.check : 3}</b>${t}</li>`).join('<i></i>')}</ol>`;
    const head = `<div class="modal-header"><div class="modal-title">Install on ${esc(m.name)}</div><button class="modal-close" aria-label="Close" onclick="HuntViews.machines.close()">&times;</button></div>${steps}`;
    if (f.tour != null) {
      const [k, title, text, res] = TOUR[f.tour], last = f.tour === TOUR.length - 1;
      return sheet('maddSheet', `${head}
        <div class="mtour" data-k="${k}">
          <div class="mtour-art" aria-hidden="true">${tourArt(k, m)}</div>
          <div class="mtour-n">${f.tour + 1} of ${TOUR.length}</div>
          <h3 class="mwz-q">${title}</h3><p class="mtour-p">${text}</p>
          <pre class="mtour-cmd">${marked(m.command, res)}</pre>
          <div class="mtour-dots">${TOUR.map((_, i) => `<button aria-label="Step ${i + 1}" class="${i === f.tour ? 'on' : ''}" onclick="HuntViews.machines.tourGo(${i})"></button>`).join('')}</div>
        </div>
        <div class="modal-footer"><button class="hbtn ghost" onclick="HuntViews.machines.tourGo(${f.tour ? f.tour - 1 : null})">${f.tour ? 'Back' : 'Done'}</button>
          <button class="btn-primary" onclick="HuntViews.machines.tourGo(${last ? null : f.tour + 1})">${last ? 'Got It' : 'Next'}</button></div>`, true);
    }
    const how = f.how || 'ssh', orb = /\.orb\.local$/.test(m.host) && m.host.replace(/\.orb\.local$/, '');
    return sheet('maddSheet', `${head}
      <h3 class="mwz-q">How do you want to run it?</h3>
      <div class="mpresets">
        <label class="mpreset"><input type="radio" name="how" value="ssh" ${how === 'ssh' ? 'checked' : ''} onchange="HuntViews.machines.set('how', 'ssh')">
          <span class="mpreset-ic">${ICON.term}</span><span><b>Run it for me<em>Recommended</em></b><small>Hunt runs the installer over SSH. sudo or doas may ask for your password.</small></span></label>
        <label class="mpreset"><input type="radio" name="how" value="paste" ${how === 'paste' ? 'checked' : ''} onchange="HuntViews.machines.set('how', 'paste')">
          <span class="mpreset-ic">${ICON.copy}</span><span><b>I'll paste it myself</b><small>Copy one command and run it in any terminal on ${esc(m.name)}.</small></span></label>
      </div>
      ${how === 'ssh' ? `<label class="mfield"><span>Connect as</span><input name="ssh" value="${esc(f.ssh ?? m.ssh ?? '')}" placeholder="${esc(f.target || m.host)}" oninput="HuntViews.machines.set('ssh', this.value)" spellcheck="false"><small>Use user@host or a ~/.ssh/config name.</small></label>
        <div class="mrun"><button ${f.target ? '' : 'disabled'} class="btn-primary" onclick="HuntViews.machines.ssh('${m.id}')">${ICON.play}Run on ${esc(m.name)}</button></div>`
        : `<ol class="mpaste">
          <li><b>1</b><span>Open a terminal on ${esc(m.name)}: <code>${orb ? `orb -m ${esc(orb)}` : `ssh ${esc(m.host)}`}</code>${orb ? ' (an OrbStack machine)' : ', or its own console'}</span></li>
          <li><b>2</b><span>Paste this and press Return</span></li></ol>
          <div class="mcmd"><code>${esc(m.command)}</code><button class="hbtn" onclick="copyText(HuntViews.machines.cmd('${m.id}'), 'Install command')">${ICON.copy}Copy</button></div>`}
      <div class="mwait"><div class="mradar small"><i></i><i></i><i></i></div><div><b>${esc(m.note || 'Waiting for the agent…')}</b><span>Checking ${esc(m.host)}:${m.port} every few seconds. The code in the command works once, for an hour.</span></div></div>
      <button class="mtour-open" onclick="HuntViews.machines.tourGo(0)">${ICON.shield}<span><b>What does the command do?</b><small>Six short steps, about a minute</small></span>${ICON.back}</button>
      <div class="modal-footer"><button class="hbtn ghost" onclick="HuntViews.machines.remove('${m.id}')">Cancel and Forget It</button></div>`, true);
  }

  // ── The add flow: three short steps, choices instead of forms ─────
  const PRESETS = [
    ['watch', ICON.pulse, 'Watch it', 'Vitals, the busiest processes and open ports. Nothing can change on it.', { system: true, processes: true, ports: true }],
    ['docker', ICON.box, 'Watch it and its containers', 'Adds Docker containers and compose stacks. Docker access is root-level on most machines.', { system: true, processes: true, ports: true, containers: true }],
    ['control', ICON.hand, 'Watch and act', 'Also stop processes and run containers and stacks. Each action asks for Touch ID here, and the machine checks it.', { system: true, processes: true, ports: true, containers: true, actions: true }],
    ['custom', ICON.sliders, 'Choose myself', 'Pick exactly what it may share.', null],
  ];
  const STEPS = ['Where', 'Access', 'Install'];
  let found = null; // machines Hunt spotted on this Mac's network, fetched once per open
  function defaultName(host) {
    const addr = host.startsWith('[') && host.endsWith(']') ? host.slice(1, -1) : host;
    const octets = addr.split('.');
    if (octets.length === 4 && octets.every(o => /^(0|[1-9]\d{0,2})$/.test(o) && Number(o) <= 255)) return host;
    if (addr.includes(':') && /^[\da-f:.]+$/i.test(addr) && URL.canParse(`http://[${addr}]/`)) return host;
    return host.split('.')[0];
  }
  function wizard() {
    const f = adding;
    const steps = `<ol class="mwz-steps">${STEPS.map((t, i) => `<li class="${i < f.step ? 'done' : i === f.step ? 'on' : ''}"><b>${i < f.step ? ICON.check : i + 1}</b>${t}</li>`).join('<i></i>')}</ol>`;
    const head = `<div class="modal-header"><div class="modal-title">Add Machine</div><button class="modal-close" aria-label="Close" onclick="HuntViews.machines.close()">&times;</button></div>${steps}`;
    if (f.step === 0) {
      const sugg = (found || []).filter(x => !data().machines.some(m => m.host === x.host));
      return sheet('maddSheet', `${head}
      <h3 class="mwz-q">Where is it?</h3>
      <label class="mfield"><input name="host" value="${esc(f.host)}" placeholder="nas.local, 192.168.1.20 or a Tailscale name" autocomplete="off" spellcheck="false" autofocus
        oninput="HuntViews.machines.set('host', this.value)" onkeydown="if(event.key==='Enter')HuntViews.machines.next()"></label>
      ${found === null ? `<div class="mwz-found dim">Looking for machines nearby…</div>` : sugg.length ? `<div class="mwz-found"><span>Found on this Mac</span>${sugg.map(x => `<button class="mpick ${f.host === x.host ? 'on' : ''}" data-h="${esc(x.host)}" data-n="${esc(x.name)}" onclick="HuntViews.machines.pickHost(this.dataset.h, this.dataset.n)" title="${esc(x.host)}">${ICON.server}<b>${esc(x.name)}</b><small>${esc(x.from)}</small></button>`).join('')}</div>` : ''}
      <details class="mwz-more" ${f.name || f.port !== '7337' ? 'open' : ''}><summary>Name and port</summary>
        <div class="mfields2"><label class="mfield"><span>Name</span><input name="name" value="${esc(f.name)}" placeholder="${esc(defaultName(f.host.trim()) || 'optional')}" maxlength="40" oninput="HuntViews.machines.set('name', this.value)"></label>
          <label class="mfield"><span>Port</span><input name="port" value="${esc(f.port)}" inputmode="numeric" oninput="HuntViews.machines.set('port', this.value)"></label></div></details>
      <div class="modal-footer"><button class="hbtn ghost" onclick="HuntViews.machines.close()">Cancel</button><button class="btn-primary" ${f.host.trim() ? '' : 'disabled'} onclick="HuntViews.machines.next()">Continue</button></div>`, true);
    }
    const custom = f.preset === 'custom';
    sheet('maddSheet', `${head}
      <h3 class="mwz-q">What may Hunt do on ${esc(f.name || f.host)}?</h3>
      <div class="mpresets">${PRESETS.map(([k, ic, t, d]) => `<label class="mpreset"><input type="radio" name="preset" value="${k}" ${f.preset === k ? 'checked' : ''} onchange="HuntViews.machines.set('preset', this.value)">
        <span class="mpreset-ic">${ic}</span><span><b>${t}${k === 'watch' ? '<em>Recommended</em>' : ''}</b><small>${d}</small></span></label>`).join('')}</div>
      ${custom ? `<div class="mscopes mcompact">${SCOPES.map(([k, label, hint]) => `<label class="mscope" title="${esc(hint)}"><input type="checkbox" ${f.scope[k] ? 'checked' : ''} onchange="HuntViews.machines.scope('${k}', this.checked)"><span><b>${label}</b></span></label>`).join('')}</div>` : ''}
      <div class="mwz-net"><span>Reachable from</span><div class="mseg" role="radiogroup">${[['private', 'Private networks'], ['any', 'Any network']].map(([v, t]) => `<button role="radio" aria-checked="${f.networks === v}" class="${f.networks === v ? 'on' : ''}" onclick="HuntViews.machines.set('networks', '${v}')">${t}</button>`).join('')}</div>
        <small>${f.networks === 'private' ? 'Your LAN and Tailscale. Recommended.' : "Still only this Mac's key gets in, but the port answers from anywhere."}</small></div>
      <div class="modal-footer"><button class="hbtn ghost" onclick="HuntViews.machines.back1()">Back</button><button class="btn-primary" ${Object.values(f.scope).some(Boolean) ? '' : 'disabled'} onclick="HuntViews.machines.create()">Create Install Command</button></div>`, true);
  }

  // ── The icon picker: brand icons, emoji, or your own picture ──────
  // Brand icons are Simple Icons (CC0), bundled, so it works offline. Search covers all of them.
  const PICKS = ('ubuntu debian fedora redhat rockylinux almalinux archlinux alpinelinux nixos linux apple raspberrypi '
    + 'docker kubernetes podman proxmox truenas synology unraid homeassistant nginx caddy traefikproxy cloudflare '
    + 'googlecloud digitalocean hetzner vercel nodedotjs python go rust php ruby openjdk dotnet deno bun '
    + 'mongodb postgresql mysql mariadb redis sqlite elasticsearch rabbitmq apachekafka grafana prometheus '
    + 'jenkins gitlab github gitea plex jellyfin nextcloud pihole wireguard tailscale ollama nvidia minecraft').split(' ');
  let look = null, ICONS = null, EMOJI = null;
  const loadJSON = async u => (await fetch(u)).json();
  function lookHTML() {
    const m = byId(look.id);
    if (!m) return close();
    const tabs = [['icons', 'Icons'], ['emoji', 'Emoji'], ['upload', 'Upload']];
    const q = look.q.trim().toLowerCase();
    let body = '';
    if (look.tab === 'icons') {
      if (!ICONS) body = '<div class="lk-empty">Loading icons…</div>';
      else {
        const hit = q ? ICONS.filter(i => i[0].includes(q.replace(/[^a-z0-9]/g, '')) || i[1].toLowerCase().includes(q) || i[4].toLowerCase().includes(q))
          .sort((a, b) => (b[1].toLowerCase().startsWith(q) - a[1].toLowerCase().startsWith(q)) || a[1].length - b[1].length).slice(0, 120)
          : PICKS.map(k => ICONS.find(i => i[0] === k)).filter(Boolean);
        body = (q ? '' : '<div class="lk-cap">Popular on servers</div>') + (hit.length ? `<div class="lk-grid">${hit.map(i => `<button class="lk-tile${m.icon?.slug === i[0] ? ' on' : ''}" data-s="${i[0]}" title="${esc(i[1])}" onclick="HuntViews.machines.useIcon(this.dataset.s)">${brand(i[2], i[3], 26)}<span>${esc(i[1])}</span></button>`).join('')}</div>`
          : `<div class="lk-empty">No icon called “${esc(look.q)}”. Try Emoji, or upload a picture.</div>`);
      }
    } else if (look.tab === 'emoji') {
      if (!EMOJI) body = '<div class="lk-empty">Loading emoji…</div>';
      else {
        const list = q ? EMOJI.filter(e => e[1].includes(q)) : EMOJI;
        const groups = [...new Set(list.map(e => e[2]))];
        body = list.length ? groups.map(g => `${q ? '' : `<div class="lk-cap">${esc(g)}</div>`}<div class="lk-emoji">${list.filter(e => e[2] === g).map(e => `<button title="${esc(e[1])}" data-e="${esc(e[0])}" onclick="HuntViews.machines.useEmoji(this.dataset.e)">${e[0]}</button>`).join('')}</div>`).join('')
          : `<div class="lk-empty">No emoji for “${esc(look.q)}”.</div>`;
      }
    } else {
      body = `<label class="lk-drop" ondragover="event.preventDefault();this.classList.add('over')" ondragleave="this.classList.remove('over')"
          ondrop="event.preventDefault();HuntViews.machines.usePicture(event.dataTransfer.files[0])">
        ${m.picture ? avatar(m, 72) : ICON.image}<b>Drop a picture here</b><span>or click to choose one. PNG, JPEG or WebP; it's resized to 256 px.</span>
        <input type="file" accept="image/png,image/jpeg,image/webp" onchange="HuntViews.machines.usePicture(this.files[0])"></label>`;
    }
    sheet('mlookSheet', `<div class="modal-header"><div class="modal-title">Icon for ${esc(m.name)}</div><button class="modal-close" aria-label="Close" onclick="HuntViews.machines.close()">&times;</button></div>
      <div class="lk-top"><div class="mseg" role="tablist">${tabs.map(([k, t]) => `<button role="tab" aria-selected="${look.tab === k}" class="${look.tab === k ? 'on' : ''}" onclick="HuntViews.machines.lookTab('${k}')">${t}</button>`).join('')}</div>
        ${look.tab === 'upload' ? '' : `<label class="lk-search">${ICON.search}<input name="lq" value="${esc(look.q)}" placeholder="${look.tab === 'icons' ? 'Search 3,400 brands: mongo, postgres, node…' : 'Search emoji: rocket, fire, cloud…'}" autocomplete="off" spellcheck="false" autofocus oninput="HuntViews.machines.lookFind(this.value)"></label>`}</div>
      <div class="lk-body">${body}</div>
      <div class="modal-footer lk-foot"><span class="dim small">${look.tab === 'icons' ? 'Brand icons from Simple Icons' : ''}</span><button class="hbtn ghost" onclick="HuntViews.machines.lookReset('${m.id}')">Use Default</button></div>`, true).classList.add('lk-overlay');
  }
  async function lookLoad() {
    const picker = look;
    if (picker?.tab === 'icons' && !ICONS) {
      const icons = await loadJSON('/vendor/icons.json').catch(() => []);
      if (look !== picker) return;
      ICONS = icons;
    }
    if (picker?.tab === 'emoji' && !EMOJI) {
      const emoji = await loadJSON('/vendor/emoji.json').catch(() => []);
      if (look !== picker) return;
      EMOJI = emoji;
    }
    if (look) lookHTML();
  }

  // ── One machine: a page with the same tabs as Hunt itself ───────
  const TABS = [
    ['overview', 'Home'], ['ports', 'Ports', 'ports'], ['sessions', 'Sessions'], ['containers', 'Containers', 'containers'], ['storage', 'Storage', 'system'],
    ['agents', 'Agents', 'processes'], ['processes', 'Processes', 'processes'], ['services', 'Services'], ['settings', 'Settings'],
  ];
  const navIcon = sel => document.querySelector(sel)?.outerHTML || '';
  const TAB_ICON = {
    overview: () => navIcon('#tabs [data-tab="home"] svg'), ports: () => navIcon('#tabs [data-tab="servers"] svg'),
    containers: () => navIcon('#tabs [data-tab="containers"] svg'), agents: () => navIcon('#tabs [data-tab="coding"] svg'), sessions: () => navIcon('#tabs [data-tab="sessions"] svg'), storage: () => navIcon('#tabs [data-tab="storage"] svg'),
    services: () => ICON.sliders, settings: () => navIcon('#settingsBtn svg'), processes: () => svg('<polyline points="22 12 18 12 15 21 9 3 6 12 2 12"/>'),
  };
  let mtab = 'overview';
  try { mtab = localStorage.getItem('hunt:machine-tab') || mtab; } catch {}
  const tabsOf = m => TABS.filter(([k, , need]) => k === 'services' ? (!m.snap?.host?.os || m.snap.host.os === 'linux') && m.snap?.services?.length : !need || m.scope?.[need]);

  const SEV = { critical: 'critical', warning: 'tidy', tidy: 'tidy', done: 'done' }; // reuse Home's colours and sections
  const SECTIONS = [['critical', 'Critical', 'Hurting this machine right now'], ['done', 'Just finished', 'Agents that wrapped up a turn'], ['tidy', 'Tidy up', 'Worth a look, nothing urgent']];
  const LABEL = { offline: 'offline', cpu: 'runaway CPU', mem: 'memory leak', crash: 'crash loop', disk: 'disk filling', pressure: 'out of memory', busy: 'CPU saturated', finished: 'agent finished', 'idle-agent': 'idle agent', stopped: 'stopped containers' };
  // Snoozed card ids -> until (ms), per viewer like Home's
  let snoozed = {};
  try { snoozed = JSON.parse(localStorage.getItem('hunt:machine-snooze')) || {}; } catch {}
  const live = m => (m.items || []).filter(i => !(snoozed[i.id] > Date.now()));
  function badge() {
    const tab = document.querySelector('#tabs [data-tab="machines"]');
    if (!tab) return;
    let critical = 0;
    const now = Date.now();
    for (const m of data().machines) for (const it of m.items || []) {
      if (it.severity === 'critical' && !(snoozed[it.id] > now)) critical++;
    }
    tab.dataset.alert = critical ? 'critical' : '';
    tab.title = `Machines${critical ? ` · ${critical} ${critical === 1 ? 'needs' : 'need'} you` : ''}  ${tab.dataset.kbd}`;
  }
  document.addEventListener('hunt:source', e => { if (e.detail === 'machines') badge(); });
  const agentName = name => ({ claude: 'Claude Code', codex: 'Codex', gemini: 'Gemini', aider: 'Aider', amp: 'Amp', opencode: 'OpenCode', 'cursor-agent': 'Cursor' })[name] || name;
  const logo = name => agentHTML(agentName(name), agentName(name));
  const snoozeBtn = (it, ms = 3600000, label = 'Snooze 1h') => `<button class="hbtn ghost" data-sid="${esc(it.id)}" onclick="HuntViews.machines.snooze(this.dataset.sid, ${ms})">${label}</button>`;
  function issue(m, it, dockerMount) {
    const s = it.subject || {};
    const card = (kicker, title, viz, actions = '', meta = '') => `<article data-key="${esc(it.id)}" class="hcard sev-${SEV[it.severity]}"><div class="hcard-main">
      <div class="hcard-kicker">${ICON.warn}<span>${kicker}</span>${it.since ? `<em>for ${dur((Date.now() - it.since) / 1000)}</em>` : ''}</div>
      <div class="hcard-title">${title}</div>${meta}<div class="hcard-actions">${actions}${snoozeBtn(it)}</div></div>${viz ? `<div class="hcard-viz">${viz}</div>` : ''}</article>`;
    const show = (mt, key) => `<button class="hbtn" data-mt="${mt}" data-key="${esc(key)}" onclick="HuntViews.machines.showIssue(this.dataset.mt, this.dataset.key)">${ICON.jump}Show in ${mt === 'processes' ? 'Processes' : 'Containers'}</button>`;
    const stop = (s.pid ? show('processes', `p:${s.pid}`) : '') + (m.scope?.actions ? actBtn(m, 'process-stop', pidStart(s), s.name, 'hbtn danger', `${ICON.stop}Stop`) : '');
    const line = (v, color, cap) => `<div class="hval">${v}</div>${sparkline(it.spark, { color, limit: it.type === 'cpu' ? 200 : undefined })}<div class="hcap">${cap}</div>`;
    switch (it.type) {
      case 'offline': return card('Not answering', `<b>${esc(m.name)}</b> last answered ${timeAgo(it.since)}`, '', `<span class="hcap">${esc(it.error || '')}</span>`);
      case 'cpu': return card('Runaway CPU', `<b>${esc(s.name)}</b> (${esc(s.user)}) is pinning ${(it.value / 100).toFixed(1)} cores`, line(`${Math.round(it.value)}<small>%</small>`, 'var(--red)', 'last 15 min · line at 2 cores'), stop);
      case 'mem': return card('Memory leak', `<b>${esc(s.name)}</b> keeps growing, +${formatMem(it.rate)} a minute`, line(formatMem(it.value), 'var(--red)', `${formatMem(it.from)} → ${formatMem(it.value)}`), stop);
      case 'crash': return card('Crash loop', `Container <b>${esc(s.name)}</b> keeps restarting`, `<div class="hval">${it.value || '?'}<small> restarts</small></div><div class="hdots">${Array.from({ length: Math.min(12, it.value || 1) }, (_, i) => `<i style="animation-delay:${90 * i}ms"></i>`).join('')}</div>`, show('containers', `c:${s.id}`) + (m.scope?.actions ? actBtn(m, 'container-stop', s.id, s.name, 'hbtn danger', `${ICON.stop}Stop it`) : ''), `<div class="hcard-meta"><span class="trunc">${esc(s.image || '')}</span><span class="trunc">${esc(it.status || '')}</span></div>`);
      case 'disk': {
        const reclaim = Object.values(m.snap?.dockerDisk || {}).reduce((n, b) => n + (b.reclaimable || 0), 0);
        return card(it.severity === 'critical' ? 'Disk almost full' : 'Disk filling up', `<b>${esc(s.mount)}</b> is ${Math.round(it.value)}% full, ${bytes(it.free)} left${reclaim && s.mount === dockerMount ? ` · ${bytes(reclaim)} reclaimable in Docker` : ''}`, `<div class="hval">${Math.round(it.value)}<small>%</small></div>`,
          `<button class="hbtn" data-v="${esc(s.mount)}" onclick="HuntMachineDisk.show('${m.id}', this.dataset.v)">${ICON.jump}See what fills it</button>`);
      }
      case 'pressure': return card('Out of memory', `Memory has been over 90% for 5 minutes`, line(`${Math.round(it.value)}<small>%</small>`, 'var(--red)', 'last 5 min'));
      case 'finished': return `<div data-key="${esc(it.id)}" class="hrow hdone sev-done${Date.now() - it.since < 120000 ? ' fresh' : ''}">
        <span class="hdone-ico">${logo(s.name)}<i>${ICON.check}</i></span><div class="hdone-main"><div class="hdone-top"><b>${esc(s.name)}</b><time>${timeAgo(it.since)}</time></div>
        <div class="hdone-meta">${esc(s.user)} · pid ${s.pid}</div></div><div class="hdone-actions"><span class="hdone-quiet">
        <button class="hibtn" title="Go to agents" aria-label="Go to agents" onclick="HuntViews.machines.showAgent(${s.pid})">${ICON.jump}</button>
        <button class="hibtn" title="Dismiss" aria-label="Dismiss" data-sid="${esc(it.id)}" onclick="HuntViews.machines.snooze(this.dataset.sid, 604800000)">${ICON.close}</button></span></div></div>`;
      case 'idle-agent': return card('Idle agent', `<b>${esc(s.name)}</b> (${esc(s.user)}) has done nothing for ${dur((Date.now() - it.since) / 1000)}, holding ${bytes(s.mem)}`, '', stop);
      case 'stopped': return card('Stopped containers', `${it.subjects.length} container${it.subjects.length > 1 ? 's are' : ' is'} not running: ${it.subjects.slice(0, 4).map(c => `<b>${esc(c.name)}</b>`).join(', ')}${it.subjects.length > 4 ? '…' : ''}`, '',
        `<button class="hbtn" onclick="HuntViews.machines.tab('containers')">Show them</button>`);
      case 'busy': return card('CPU saturated', `All cores have been over 90% busy for 5 minutes`, line(`${Math.round(it.value)}<small>%</small>`, 'var(--yellow)', 'last 5 min'));
    }
    return '';
  }

  function liveMetric(m, by, limit) {
    const s = m?.snap;
    if (!s) return null;
    const total = { cpu: (s.cpu?.usage || 0) * (s.host?.cores || 1), mem: (s.mem?.used || 0) / 1048576,
      ...netTotal(s), diskR: s.diskIO?.read, diskW: s.diskIO?.write };
    const groups = [];
    let count = 0;
    const value = row => by === 'net' ? row.rx + row.tx : row[by];
    function rank(row) {
      const v = value(row);
      if (!(v > 0)) return;
      count++;
      if (groups.length === limit && v <= value(groups[limit - 1])) return;
      let i = groups.length;
      while (i && v > value(groups[i - 1])) i--;
      groups.splice(i, 0, row);
      if (groups.length > limit) groups.pop();
    }
    if (by === 'net') {
      for (const c of s.containers || []) rank(c);
      for (let i = 0; i < groups.length; i++) {
        const c = groups[i];
        groups[i] = { key: 'c:' + c.id, kind: 'container', name: c.name, rx: c.rx, tx: c.tx };
      }
    } else if (by !== 'disk') {
      const names = new Map();
      for (const p of s.processes || []) {
        let g = names.get(p.name);
        if (!g) { g = { key: 'p:' + p.name, kind: 'process', name: p.name, cpu: 0, mem: 0, count: 0 }; names.set(p.name, g); }
        g.cpu += p.cpu; g.mem += p.mem / 1048576; g.count++;
      }
      for (const g of names.values()) rank(g);
    }
    return { by, groups, count, total, diskAvailable: !!s.diskIO, days: currentSettings.usageDays };
  }

  function overview(m, q, regions) {
    const s = m.snap, h = s?.host || {}, all = live(m), items = all.filter(i => i.severity !== 'done');
    const crit = items.filter(i => i.severity === 'critical').length;
    const sev = crit || m.status !== 'online' ? 'critical' : items.length ? 'tidy' : 'clear';
    const headline = crit ? `${crit} ${crit > 1 ? 'things need' : 'thing needs'} you` : items.length ? 'Nothing urgent' : m.status === 'online' ? 'All clear' : 'Not answering';
    const counts = new Map();
    for (const i of items) {
      const n = i.type === 'stopped' ? i.subjects.length : 1;
      counts.set(i.type, (counts.get(i.type) || 0) + n);
    }
    const sub = items.length ? [...counts].map(([type, n]) => {
      const label = { cpu: 'runaway', mem: 'leaking', crash: n === 1 ? 'crash' : 'crashes', disk: n === 1 ? 'disk filling' : 'disks filling',
        'idle-agent': n === 1 ? 'idle agent' : 'idle agents', stopped: 'stopped' }[type] || LABEL[type];
      return `${n} ${label}`;
    }).join(' · ')
      : s ? `Watching ${s.processes?.length || 0} processes${s.containers ? `, ${s.containers.length} containers` : ''} and ${s.disks?.length || 0} disk${s.disks?.length === 1 ? '' : 's'}.` : esc(m.error || '');
    const meter = (p, cache = 0) => `<div class="hmeter"><i style="width:${p.toFixed(1)}%;${p >= 90 ? 'background:var(--red)' : ''}"></i>${cache ? `<i class="hcache" style="width:${Math.min(cache, 100 - p).toFixed(1)}%"></i>` : ''}</div>`;
    const d = rootDisk(s), n = netTotal(s);
    const shown = q ? all.filter(i => matches(q, LABEL[i.type], i.type, JSON.stringify([i.subject, i.subjects]))) : all;
    setViewResult(shown.length, all.length);
    const dockerMount = s?.dockerDisk && (s.disks || []).reduce((best, d) =>
      d.mount.length > best.length && '/var/lib/docker/'.startsWith(d.mount.endsWith('/') ? d.mount : d.mount + '/') ? d.mount : best, '');
    const tile = metric => `data-metric="${metric}" role="button" tabindex="0" onclick="HuntViews.machines.metric('${metric}')" onkeydown="if(event.key==='Enter'||event.key===' '){event.preventDefault();this.click()}"`;
    const iface = (s?.net || []).find(i => i.addrs?.length) || s?.net?.[0];
    const networkFoot = [iface?.name, ...(iface?.addrs || []).map(a => a.split('/')[0])].filter(Boolean).join(' · ');
    const working = (m.agents || []).filter(a => a.state?.status === 'working').length;
    const vitals = s ? `<div class="hvitals">
      <div class="hvital" ${tile('cpu')}><label>CPU</label><div class="hv">${Math.round(s.cpu?.usage || 0)}<small>% of ${h.cores || '?'} cores</small></div>${meter(s.cpu?.usage || 0)}${sparkline(m.spark?.cpu, { color: 'var(--accent)', w: 120, h: 26 })}</div>
      <div class="hvital" ${tile('mem')}><label>Memory</label><div class="hv">${bytes(s.mem?.used || 0)}<small> / ${bytes(s.mem?.total || 0)}</small></div>${meter(pct(s.mem?.used, s.mem?.total), pct(s.mem?.cache || 0, s.mem?.total))}${s.mem?.cache != null ? `<div class="hcap">${bytes(s.mem.cache)} cache</div>` : ''}${sparkline(m.spark?.mem, { color: '#a78bfa', w: 120, h: 26 })}</div>
      <div class="hvital" ${tile('disk')}><label>Disk ${d ? esc(d.mount) : ''}</label><div class="hv">${d ? bytes(d.used) : '–'}<small>${d ? ` / ${bytes(d.total)}` : ''}</small></div>${meter(d ? pct(d.used, d.total) : 0)}<div class="hcap">${d ? `${bytes(d.total - d.used)} free` : ''}</div>${s.diskIO ? `<div class="hvital-foot">Read ${rate(s.diskIO.read)} · Write ${rate(s.diskIO.write)}</div>` : ''}</div>
      ${m.status === 'online' && m.scope?.processes && m.agents ? `<div class="hvital"><label>Agents</label><div class="hv">${m.agents.length}</div><div class="hagents"><span class="ast-working">${STATE_ICON.working}${working} working</span><span>${m.agents.length - working} idle</span></div></div>` : ''}
      <div class="hvital hnet" ${tile('net')}><label title="Total traffic across interfaces">Network</label><div class="hv"><span class="down">↓ ${rate(n.rx)}</span></div><div class="hcap">↑ ${rate(n.tx)}</div><div class="hnet-foot"><span class="trunc" title="${esc(networkFoot)}">${esc(networkFoot)}</span></div>${sparkline(m.spark?.rx, { color: 'var(--green)', w: 120, h: 26 })}</div>
    </div>` : '';
    return `<section class="hhero sev-${sev}">
        <div class="horb">${sev === 'clear' ? ICON.check.replace('width="13" height="13"', 'width="30" height="30"') : `<span>${crit || items.length || '!'}</span>`}</div>
        <div class="hhead"><h2>${headline}</h2><p>${sub}</p></div>${vitals}</section><div id="machinePanelSlot" data-live-slot></div>
      ${s?.version ? `<div class="magent-bar"><span>Agent</span>${agentLine(m)}</div>` : ''}
      ${SECTIONS.map(([sv, title, hint]) => {
        const list = shown.filter(it => SEV[it.severity] === sv);
        return list.length ? `<section class="hsec sev-${sv}"><header><h3>${title}</h3><span>${hint}</span></header><div class="${sv === 'done' ? 'hrows' : 'hgrid'}" ${regions.list(list.map(it => [it.id, issue(m, it, dockerMount)]).filter(([, html]) => html))}></div></section>` : '';
      }).join('')}
      ${(m.items || []).length > all.length ? `<div class="hfoot">${m.items.length - all.length} snoozed · <button class="link-btn" onclick="HuntViews.machines.snooze()">show them</button></div>` : ''}
      <div class="mcols2">
        ${s?.disks?.length ? `<section class="mgroup"><h4>Storage <button class="link-btn" onclick="HuntViews.machines.tab('storage')">What fills it</button></h4>${s.disks.map(d => `<div class="mdisk"><span class="trunc">${esc(d.mount)}</span><span class="hbar"><i style="width:${pct(d.used, d.total).toFixed(1)}%;background:${pct(d.used, d.total) > 90 ? 'var(--red)' : '#34d399'}"></i></span><em>${bytes(d.total - d.used)} free</em></div>`).join('')}</section>` : ''}
      </div>
      ${s?.errors?.length ? `<p class="hcap">Couldn't read: ${esc(s.errors.join('; '))}</p>` : ''}`;
  }

  // row buttons for a signed action; nothing when the machine is read-only
  // Machine data never goes inside inline JS: a process on a server can be named x');evil();('
  // and esc() quotes come back as quotes before an onclick runs. Values ride in data-*.
  const actBtn = (m, action, target, label, cls, content, title = '') => `<button class="${cls}" title="${esc(title)}" data-id="${m.id}" data-a="${action}"
    data-t="${esc(String(target ?? ''))}" data-l="${esc(String(label ?? ''))}" onclick="HuntViews.machines.act(this)">${content}</button>`;
  // the process as you saw it: a pid alone may belong to another one by the time you've touched the sensor
  const pidStart = p => p.start ? `${p.pid}:${p.start}` : p.pid;
  // The row's ⋯ menu, shown on hover, the same as every other Hunt table
  const canAct = m => m.scope?.actions && m.status === 'online';
  function rowMenu(id, items) {
    // it lands inside inline JS, and can hold a container's or stack's name: letters, digits and - only
    id = id.replace(/[^a-z0-9-]/gi, c => `_${c.charCodeAt(0)}_`);
    items = items.filter(Boolean).join('');
    return `<td class="actions-cell">${items ? `<button class="actions-trigger" aria-label="Actions" onclick="event.stopPropagation();toggleActionsMenu('${id}',this)">⋯</button><div class="actions-menu" id="menu-${id}">${items}</div>` : ''}</td>`;
  }
  // a signed action (asks for Touch ID), only when the machine allows actions
  const signed = (m, action, target, label, icon, text, cls = '') => canAct(m) ? actBtn(m, action, target, label, cls, `${icon}${text}<span class="mtid-hint">${ICON.finger}</span>`, `${text} ${label}: asks for Touch ID`) : '';
  const copyItem = (value, text) => `<button data-v="${esc(String(value))}" onclick="closeAllMenus();copyText(this.dataset.v, '${text}')">${ICON.copy}Copy ${text}</button>`;
  const matches = (q, ...f) => !q || q.split(/\s+/).every(w => f.join(' ').toLowerCase().includes(w));
  // Click a header to sort by it; again to flip. Numbers start biggest first.
  const msort = { ports: { k: 'port', dir: 1 } };
  const expanded = new Set();
  let agentFilter = 'all';
  const reloadable = /^(?:nginx|apache2|httpd|haproxy|gunicorn|uwsgi|php-fpm.*|sshd|caddy|postgres|rsyslogd|unicorn|puma)$/;
  // a time the machine reported, in this Mac's clock (ms)
  const here = (m, s) => (s - (m.clockAhead || 0)) * 1000;
  const age = (m, start) => start ? dur(Math.max(0, (Date.now() - here(m, start)) / 1000)).replace(/([mhd])$/, ' $1') : '—';
  function processRows(list) {
    const nodes = new Map(list.map(p => [p.pid, { ...p, children: [] }]));
    const roots = [];
    for (const p of nodes.values()) {
      const parent = p.ppid > 2 && nodes.get(p.ppid);
      if (parent && parent !== p) parent.children.push(p); else roots.push(p);
    }
    const seen = new Set();
    function total(p) {
      seen.add(p);
      p.children = p.children.filter(c => !seen.has(c));
      for (const c of p.children) { total(c); p.cpu += c.cpu; p.mem += c.mem; }
    }
    roots.forEach(total);
    for (const p of nodes.values()) if (!seen.has(p)) { roots.push(p); total(p); }
    const rows = [];
    function visit(p, depth) {
      rows.push({ ...p, depth });
      if (expanded.has(p.pid)) sorted(p.children).forEach(c => visit(c, depth + 1));
    }
    sorted(roots).forEach(p => visit(p, 0));
    return rows;
  }
  const val = (o, k) => k === 'net' ? (o.rx || 0) + (o.tx || 0) : o[k] ?? '';
  const sorted = list => {
    const st = msort[mtab];
    if (!st) return list;
    return [...list].sort((a, b) => {
      if (st.k === 'start') {
        if (!a.start || !b.start) return Number(!a.start) - Number(!b.start);
        return (b.start - a.start) * st.dir; // compare elapsed time
      }
      const x = val(a, st.k), y = val(b, st.k);
      return (typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y), undefined, { numeric: true })) * st.dir;
    });
  };
  const th = h => {
    if (!h[2]) return `<th class="${h[1] || ''}">${h[0]}</th>`;
    const st = msort[mtab], on = st?.k === h[2];
    return `<th class="${h[1] || ''} sortable ${on ? `sorted ${st.dir > 0 ? 'asc' : 'desc'}` : ''}" onclick="HuntViews.machines.sort('${h[2]}', ${h[1] === 'num'})">${h[0]}</th>`;
  };
  const table = (regions, head, rows, empty, cls = 'mtable') => rows.length ? `<div class="scroll"><table class="${cls}"><thead><tr>${head.map(th).join('')}</tr></thead><tbody ${regions.list(rows)}></tbody></table></div>`
    : emptyHero({ title: empty });

  // Pattern chips, the same ones the desktop tabs use: groups worth looking at together
  const stem = n => (String(n || '').toLowerCase().match(/^[a-z0-9]+/) || [''])[0];
  const MPAT = {
    processes: [p => p.name && { id: `n:${p.name}`, label: p.name, title: `${p.name} processes` },
      p => p.user && { id: `u:${p.user}`, label: `user ${p.user}`, title: `Run by ${p.user}`, min: 3 }],
    ports: [p => p.name && { id: `n:${p.name}`, label: p.name, title: `Ports ${p.name} listens on` }],
    containers: [c => c.project && { id: `p:${c.project}`, label: c.project, title: `Compose project ${c.project}` },
      c => stem(c.name).length >= 3 && { id: `s:${stem(c.name)}`, label: `${stem(c.name)}…`, title: `Containers named ${stem(c.name)}…`, min: 3 },
      c => c.image && { id: `i:${c.image}`, label: c.image.replace(/:[^:/]*$/, '').split('/').pop(), title: `Containers from ${c.image}`, min: 3 },
      c => c.state !== 'running' && { id: 'stopped', label: 'not running', title: 'Stopped or exited containers' }],
  };
  const MKEY = { processes: p => `p:${p.pid}`, ports: p => `o:${p.port}/${p.proto}`, containers: c => c.id };
  function chips(all) {
    const scope = `machines:${mtab}`, seen = new Set();
    // "book" as a project and as a name stem is one group, not two chips
    const groups = HuntPatterns.find(scope, all, MKEY[mtab], MPAT[mtab]).filter(g => !seen.has(g.keys.join()) && seen.add(g.keys.join()));
    const pick = list => HuntPatterns.filter(scope, list, MKEY[mtab]);
    return { pick, html: groups.length ? `<div class="patterns mpatterns">${HuntPatterns.html(scope, groups)}${HuntPatterns.on(scope) ? `<span class="subbar-count">${pick(all).length} of ${all.length}</span>` : ''}</div>` : '' };
  }

  // A button that opens a terminal over your SSH (docker exec, compose pull/up). Values ride in data-*.
  const termItem = (m, kind, target, icon, text) => `<button data-id="${m.id}" data-k="${kind}" data-t="${esc(target)}" onclick="HuntViews.machines.dockerTerm(this)">${icon}${text}</button>`;
  // Containers and Stacks sub-tabs with All/Running/Stopped, like the desktop Containers tab
  let csub = { tab: 'containers', filter: 'all' };
  try { csub = { ...csub, ...JSON.parse(localStorage.getItem('hunt:machine-ctr')) }; } catch {}
  const CSUB = {
    containers: ['Containers', svg('<rect x="2" y="7" width="20" height="13" rx="2"/><path d="M6 7V4h12v3"/><line x1="7" y1="11" x2="7" y2="16"/><line x1="12" y1="11" x2="12" y2="16"/><line x1="17" y1="11" x2="17" y2="16"/>')],
    stacks: ['Stacks', svg('<rect x="3" y="3" width="8" height="8" rx="1.5"/><rect x="13" y="3" width="8" height="8" rx="1.5"/><rect x="3" y="13" width="8" height="8" rx="1.5"/><rect x="13" y="13" width="8" height="8" rx="1.5"/>')],
  };
  const pctText = v => `${v < 10 ? v.toFixed(1) : Math.round(v)}%`;
  const runChip = '<span class="chip chip-live">running</span>';
  function stackList(containers) {
    const by = new Map();
    for (const c of containers) if (c.project) (by.get(c.project) || by.set(c.project, []).get(c.project)).push(c);
    return [...by].map(([name, list]) => {
      const run = list.filter(c => c.state === 'running');
      return { name, list, on: run.length, dir: list.find(c => c.dir)?.dir, cpu: run.reduce((n, c) => n + c.cpu, 0), mem: run.reduce((n, c) => n + c.mem, 0) };
    });
  }
  function stacksBody(m, stacks, q, regions) {
    const rows = stacks.filter(x => matches(q, x.name, x.dir, x.list.map(c => `${c.name} ${c.image}`).join(' '))).map(({ name, list, on, dir, cpu, mem }) =>
      ['s:' + name, `<tr data-key="s:${esc(name)}"><td class="col-name"><div class="stk-name"><b class="trunc">${esc(name)}</b>${dir ? `<span class="code trunc dim" title="${esc(dir)}">${esc(dir)}</span>` : ''}</div></td>
        <td><div class="stk-svcs">${list.map(c => `<span class="stk-svc ${c.state === 'running' ? 'on' : c.state === 'restarting' ? 'bad' : ''}" title="${esc(c.name)} · ${esc(c.image)}\n${esc(c.status)}"><i></i>${esc(c.service || c.name)}</span>`).join('')}</div>
          <span class="stk-count">${on}/${list.length} running</span></td>
        <td class="code">${on ? pctText(cpu) : '—'}</td><td class="code">${on ? bytes(mem) : '—'}</td><td>${on ? runChip : '<span class="code">stopped</span>'}</td>
        ${rowMenu(`ms-${name}`, [on < list.length && signed(m, 'stack-start', name, name, ICON.play, 'Start'), on && signed(m, 'stack-restart', name, name, ICON.redo, 'Restart'),
          dir && termItem(m, 'stack-update', name, ICON.update, 'Update (pull and up)'), dir && copyItem(dir, 'folder'),
          `<button data-v="${esc(name)}" onclick="closeAllMenus();HuntViews.machines.onlyStack(this.dataset.v)">${ICON.eye}Show its containers</button>`,
          on && signed(m, 'stack-stop', name, name, ICON.stop, 'Stop', 'danger')])}</tr>`]);
    return table(regions, [['Stack', '', 'name'], ['Services'], ['CPU', '', 'cpu'], ['Memory', '', 'mem'], ['Last ran', '', 'on'], ['']], rows, 'No Docker Compose stacks match.', 'ctr-table stk-table mstk');
  }
  function containerItems(m, c) {
    const on = c.state === 'running';
    return [on && termItem(m, 'container-shell', c.id, ICON.term, 'Open a shell'), !on && signed(m, 'container-start', c.id, c.name, ICON.play, 'Start'),
      on && signed(m, 'container-restart', c.id, c.name, ICON.redo, 'Restart'), copyItem(c.id.slice(0, 12), 'ID'), on && signed(m, 'container-stop', c.id, c.name, ICON.stop, 'Stop', 'danger')];
  }
  function containersBody(m, list, q, regions) {
    const rows = list.filter(c => matches(q, c.name, c.image, c.state, c.project)).map(c => {
      const on = c.state === 'running', sp = m.ctrSpark?.[c.id] || {};
      const name = c.project && c.name.startsWith(c.project) ? c.name.slice(c.project.length).replace(/^[-_]/, '') || c.name : c.name;
      const stat = (text, values, color, tip) => `<td><div class="ustat" title="${esc(tip)}"><span class="code">${text}</span>${sparkline(values, { color, w: 54, h: 18 })}</div></td>`;
      return ['c:' + c.id, `<tr data-key="c:${esc(c.id)}"><td class="col-name"><span class="path-cell"><span class="trunc" title="${esc(c.name)}\n${esc(c.status)}">${esc(name)}</span>${c.project ? `<span class="chip" title="Compose project">${esc(c.project)}</span>` : ''}</span></td>
        <td><span class="code trunc" title="${esc(c.image)}">${esc(c.image)}</span></td>
        ${on ? stat(pctText(c.cpu), sp.cpu, 'var(--accent)', `${c.cpu.toFixed(1)}% of one core`) + stat(bytes(c.mem), sp.mem, '#a78bfa', `${bytes(c.mem)}${c.limit ? ` of ${bytes(c.limit)} allowed` : ''}`)
          + `<td><div class="unet"><span class="code${c.rx < 1 ? ' zero' : ''}">↓ ${rate(c.rx)}</span><span class="code${c.tx < 1 ? ' zero' : ''}">↑ ${rate(c.tx)}</span></div></td>` : '<td><span class="code">—</span></td>'.repeat(3)}
        <td title="${esc(c.status)}">${on ? runChip : `<span class="code">${esc(c.state)}</span>`}</td>
        ${rowMenu(`mc-${c.id.slice(0, 12)}`, containerItems(m, c))}</tr>`];
    });
    return table(regions, [['Name', '', 'name'], ['Image', '', 'image'], ['CPU', '', 'cpu'], ['Memory', '', 'mem'], ['Network', '', 'net'], ['Last ran', '', 'state'], ['']], rows, 'No containers match.', 'ctr-table mctr');
  }
  function reachableBind(addr, host) {
    const bare = s => (s || '').replace(/^\[|\]$/g, '').toLowerCase();
    const bind = bare(addr), target = bare(host);
    if (!bind || bind === '0.0.0.0' || bind === '::' || bind === target) return true;
    const hostname = !target.includes(':') && !/^\d+(?:\.\d+){3}$/.test(target);
    return hostname && bind !== '::1' && !bind.startsWith('127.');
  }
  const probeTitle = up => up ? 'healthy' : up === false ? 'Not reachable from this Mac' : 'Awaiting check';
  let checks = null, pinWrites = Promise.resolve();
  function stopPortChecks() {
    if (checks) { clearTimeout(checks.timer); checks.controller.abort(); }
    checks = null;
  }
  function visiblePortMachine() {
    return Hunt.tab === 'machines' && mtab === 'ports' && !document.hidden && document.hasFocus() && openId && byId(openId)?.status === 'online' && openId;
  }
  function syncPortChecks() {
    const id = visiblePortMachine();
    if (checks && checks.id !== id) stopPortChecks();
    if (!id || checks) return;
    const run = checks = { id, results: new Map(), controller: new AbortController() };
    const active = () => checks === run && visiblePortMachine() === id;
    async function scan() {
      if (!active()) return;
      const m = byId(id), listeners = m.snap?.ports || [];
      const canProbe = p => p.proto === 'tcp' && reachableBind(p.addr, m.host);
      const ports = [...new Set(listeners.filter(p => canProbe(p) && m.portPins?.includes(`${p.port}/tcp`)).map(p => p.port))];
      async function worker() {
        while (active() && ports.length) {
          const port = ports.shift(), machine = byId(id), current = machine.snap?.ports;
          if (!machine.portPins?.includes(`${port}/tcp`)) continue;
          if (current !== listeners && !current?.some(p => p.port === port && canProbe(p))) continue;
          const r = await fetch('/api/sources/machines/portHealth', { method: 'POST', signal: run.controller.signal, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id, port }) })
            .then(r => r.ok ? r.json() : null).catch(() => null);
          if (!active()) return;
          const up = r?.up === true;
          run.results.set(port, up);
          const dot = view.querySelector(`[data-machine-port="${port}"]`);
          if (dot) { dot.className = 'health-dot ' + (up ? 'healthy' : 'unknown'); dot.title = probeTitle(up); }
        }
      }
      const next = Date.now() + 15000;
      await Promise.all(Array.from({ length: Math.min(8, ports.length) }, worker));
      if (active()) run.timer = setTimeout(scan, Math.max(0, next - Date.now()));
    }
    scan();
  }
  window.addEventListener('blur', stopPortChecks);
  window.addEventListener('focus', syncPortChecks);
  document.addEventListener('visibilitychange', syncPortChecks);

  function tabBody(m, q, regions) {
    const s = m.snap;
    if (mtab === 'overview') return overview(m, q, regions);
    if (mtab === 'settings') return settingsHTML(m);
    if (mtab === 'sessions') return termHTML(m, regions);
    if (!s) return emptyHero({ title: 'No snapshot yet', text: m.error || 'Waiting for the machine to share its first snapshot.' });
    if (mtab === 'processes') {
      if (!s.processes?.length) return emptyHero({ title: 'No processes shared', text: 'Check that the agent is sharing processes on this server.' });
      const ports = new Map();
      for (const p of s.ports || []) if (p.pid) {
        if (!ports.has(p.pid)) ports.set(p.pid, new Set());
        ports.get(p.pid).add(p.port);
      }
      const names = new Map(s.processes.map(p => [p.pid, p.name]));
      const ch = chips(s.processes);
      const list = processRows(ch.pick(s.processes).filter(p => matches(q, p.name, p.user, p.pid, [...(ports.get(p.pid) || [])].join(' '))));
      const started = list.some(p => p.start);
      const max = Math.max(100, ...list.map(p => p.cpu));
      const rows = list.map(p => ['p:' + p.pid, `<tr class="${expanded.has(p.pid) ? 'is-open' : ''}" data-key="p:${p.pid}"><td style="padding-left:${8 + p.depth * 12}px">${p.children.length ? `<button class="app-twisty" aria-label="Toggle child processes" aria-expanded="${expanded.has(p.pid)}" onclick="HuntViews.machines.toggleProcess(${p.pid})">›</button>` : ''}<b>${esc(p.name)}</b> ${[...(ports.get(p.pid) || [])].map(port => `<span class="chip">:${port}</span>`).join(' ')}</td><td>${esc(p.user)}</td><td class="num dim">${p.pid}</td>
        <td class="num"><span class="mcpu"><span class="mcpubar"><i style="width:${(p.cpu / max * 100).toFixed(1)}%"></i></span>${p.cpu.toFixed(1)}%</span></td>
        <td class="mspark">${sparkline(m.procSpark?.[p.pid], { color: 'var(--accent)', w: 80, h: 20 })}</td><td class="num code ${p.mem >= 1073741824 ? 'hot' : ''}">${bytes(p.mem)}</td>${started ? `<td class="num">${age(m, p.start)}</td>` : ''}${rowMenu(`mp-${p.pid}`, [copyItem(p.pid, 'PID'), reloadable.test(p.name) && names.get(p.ppid) !== p.name && signed(m, 'process-hup', pidStart(p), p.name, ICON.redo, 'Send reload signal (SIGHUP)'), signed(m, 'process-stop', pidStart(p), p.name, ICON.stop, 'Stop'), signed(m, 'process-kill', pidStart(p), p.name, ICON.close, 'Force quit', 'danger')])}</tr>`, p.ppid]);
      return ch.html + table(regions, [['Process', '', 'name'], ['User', '', 'user'], ['PID', 'num', 'pid'], ['CPU', 'num', 'cpu'], ['Last 15 min'], ['Memory', 'num', 'mem'], ...(started ? [['Started', 'num', 'start']] : []), ['']], rows, 'No processes match') + '<p class="hcap mnote">Top CPU and memory users plus coding agents, refreshed every 3 seconds.</p>';
    }
    if (mtab === 'storage') return '<div id="machineDisk" data-live-slot></div>'; // machine-disk.js
    if (mtab === 'services') {
      const rows = sorted(s.services.filter(v => matches(q, v.name))).map(v => ['service:' + v.name, `<tr data-key="service:${esc(v.name)}"><td><b>${esc(v.name)}</b></td><td class="num">${pctText(v.cpu)}</td><td class="num">${bytes(v.mem)}</td><td class="num">${v.pids}</td></tr>`]);
      return table(regions, [['Service', '', 'name'], ['CPU', 'num', 'cpu'], ['Memory', 'num', 'mem'], ['Processes', 'num', 'pids']], rows, 'No services match') + '<p class="hcap mnote">Systemd units in system.slice.</p>';
    }
    if (mtab === 'agents') {
      if (!m.agents?.length) return emptyHero({ tab: 'coding', title: 'No coding agents running', text: 'Start an agent in a terminal on this server and enable process sharing.', hints: [['Claude Code', 'claude'], ['Codex', 'codex'], ['Gemini', 'gemini']] });
      const filters = `<div class="subbar"><div class="seg">${['all', 'working', 'idle'].map(k => `<button class="${k === agentFilter ? 'active' : ''}" onclick="HuntViews.machines.filterAgents('${k}')">${k[0].toUpperCase() + k.slice(1)}</button>`).join('')}</div></div>`;
      const list = sorted(m.agents).filter(a => (agentFilter === 'all' || a.state.status === agentFilter) && matches(q, a.name, a.user, a.pid, a.state.status));
      const started = list.some(a => a.start);
      const rows = list.map(a => ['g:' + a.pid, `<tr data-key="g:${a.pid}">
        <td class="col-name"><span class="path-cell">${logo(a.name)}<b>${esc(a.name)}</b></span></td><td>${agentStateHTML(a.state)}</td><td>${esc(a.user)}</td><td class="code dim">${a.pid}</td>
        <td><div class="ustat"><span class="code">${pctText(a.cpu)}</span>${sparkline(m.procSpark?.[a.pid], { color: 'var(--accent)', w: 54, h: 18 })}</div></td><td class="code">${bytes(a.mem)}</td>${started ? `<td class="num">${age(m, a.start)}</td>` : ''}
        ${rowMenu(`mg-${a.pid}`, [`<button onclick="closeAllMenus();HuntViews.machines.tab('sessions')">${ICON.term}Find its session</button>`, copyItem(a.pid, 'PID'),
          signed(m, 'process-stop', pidStart(a), a.name, ICON.stop, 'Stop'), signed(m, 'process-kill', pidStart(a), a.name, ICON.close, 'Force quit', 'danger')])}</tr>`]);
      return filters + table(regions, [['Agent', '', 'name'], ['State'], ['User', '', 'user'], ['PID', '', 'pid'], ['CPU', '', 'cpu'], ['Memory', '', 'mem'], ...(started ? [['Running for', 'num', 'start']] : []), ['']], rows,
        'No agents match.', 'mtable magents') + '<p class="hcap mnote">Working means it\'s using CPU. Over SSH Hunt can\'t tell when one is waiting on you.</p>';
    }
    if (mtab === 'ports') {
      const publishers = new Map();
      const endpoint = (proto, port, addr) => `${proto}/${port}/${addr === '0.0.0.0' || addr === '::' ? '' : addr || ''}`;
      for (const c of s.containers || []) for (const port of c.ports || []) {
        const key = endpoint(port.type, port.publicPort, port.ip);
        // Only offer actions for a unique publisher.
        publishers.set(key, publishers.has(key) && publishers.get(key) !== c ? null : c);
      }
      const groups = new Map(), pins = m.portPins || [];
      for (const p of s.ports || []) {
        const key = `${p.port}/${p.proto}`;
        if (!groups.has(key)) groups.set(key, []);
        groups.get(key).push(p);
      }
      const common = { 22: 'SSH', 53: 'DNS', 80: 'HTTP', 443: 'HTTPS', 6443: 'Kubernetes API', 10250: 'kubelet' };
      const ports = [...groups].map(([key, group]) => {
        const p = group.find(x => x.name) || group[0];
        const owners = [...new Map(group.filter(x => x.pid).map(x => [x.pid, x])).values()].sort((a, b) => a.pid - b.pid);
        const containers = new Set(group.map(x => !x.pid && publishers.get(endpoint(x.proto, x.port, x.addr))));
        const container = containers.size === 1 && [...containers][0];
        const addrs = [...new Set(group.map(x => x.addr || ''))].sort();
        const unit = [...new Set(group.map(x => x.unit).filter(Boolean))].join(', ');
        const user = [...new Set(group.map(x => x.user).filter(Boolean))].join(', ');
        const names = [...new Set(group.map(x => x.name).filter(Boolean))].join(', ');
        return { ...p, key, unit, user, addrs, addr: addrs.join(' '), container, pinned: pins.includes(key),
          owners, pid: owners[0]?.pid, cpu: owners.reduce((n, x) => n + (x.cpu || 0), 0), mem: owners.reduce((n, x) => n + (x.mem || 0), 0),
          name: names || container?.name || unit || common[p.port] || '—',
          search: group.map(x => [x.pid, x.name, x.addr, x.unit].join(' ')).join(' ') };
      }).sort((a, b) => a.port - b.port);
      const ch = chips(ports);
      const rows = sorted(ch.pick(ports)).filter(p => matches(q, p.port, p.name, p.user, p.unit, p.search))
        .sort((a, b) => b.pinned - a.pinned).map((p, i) => {
          const host = m.host.includes(':') && !m.host.startsWith('[') ? `[${m.host}]` : m.host;
          const address = `${host}:${p.port}`, url = esc('http://' + address), tcp = p.proto === 'tcp';
          const reachable = tcp && p.addrs.some(addr => reachableBind(addr, m.host));
          const probe = reachable && p.pinned;
          const up = probe && checks?.id === m.id ? checks.results.get(p.port) : undefined;
          const title = !p.pinned ? 'Pin to check it from this Mac' : !reachable ? 'Only reachable on the machine' : probeTitle(up);
          const key = Object.keys(runtimeDefs).find(k => runtimeDefs[k].commands?.some(cmd => p.name.toLowerCase().startsWith(cmd.toLowerCase())));
          const rt = runtimeDefs[key], label = rt && p.name.toLowerCase() === key ? rt.name : p.name;
          return [MKEY.ports(p), `<tr data-key="${esc(MKEY.ports(p))}"><td><button class="fav-btn ${p.pinned ? 'is-fav' : ''}" data-key="${esc(p.key)}" aria-label="${p.pinned ? 'Unpin' : 'Pin'} port ${p.port}" onclick="HuntViews.machines.pinPort(this.dataset.key)">${p.pinned ? '★' : '☆'}</button></td>
            <td>${tcp ? `<span class="health-dot ${up ? 'healthy' : 'unknown'}" title="${title}" ${probe ? `data-machine-port="${p.port}"` : ''}></span>${reachable ? `<a class="code port-link" href="${url}" target="_blank">${p.port}</a>` : `<span class="code">${p.port}</span>`}` : `<span class="code">${p.port} UDP</span>`}</td>
            <td>${p.owners.map(x => `<span class="pid-copy" onclick="copyText('${x.pid}', 'PID')">${x.pid}</span>`).join(', ') || '—'}</td>
            <td class="started">${p.owners.map(x => x.start ? `<span title="${new Date(here(m, x.start)).toLocaleString()}">${timeAgo(here(m, x.start))}</span>` : '—').join(', ') || '—'}</td>
            <td><span class="proc">${runtimeIconHTML(key, rt?.color || '#6b7280', rt?.icon || p.name[0])}<span class="proc-name">${esc(label)}</span></span></td>
            <td>${p.addrs.filter(a => a && a !== '::' && a !== '0.0.0.0').map(a => `<span class="chip">${esc(a)}</span>`).join(' ')}</td><td>${esc(p.user)}</td>
            <td class="usage-cell ${cpuClass(p.cpu || 0)}">${p.pid ? pctText(p.cpu || 0) : '—'}</td><td class="usage-cell">${p.pid ? `<span class="usage-bar ${p.mem > 2147483648 ? 'hot' : ''}" style="width:${usageBarWidth(p.mem / 1048576)}"></span>${bytes(p.mem || 0)}` : '—'}</td>
            ${rowMenu(`mo-${p.port}-${i}`, [reachable && `<button data-u="${url}" onclick="closeAllMenus();window.open(this.dataset.u)">${ICON.jump}Open in browser</button>`,
              copyItem(address, 'address'), reachable && `<button onclick="openPhone(${p.port}, null, '${m.id}')">${ICON.net}Open on phone</button>`,
              ...(p.container ? containerItems(m, p.container) : []), ...p.owners.flatMap(x => {
                const who = p.owners.length > 1 ? ` PID ${x.pid}` : '';
                return [signed(m, 'process-stop', pidStart(x), x.name || p.name, ICON.stop, 'Stop' + who),
                  signed(m, 'process-kill', pidStart(x), x.name || p.name, ICON.close, 'Force quit' + who, 'danger')];
              })])}</tr>`, p.pinned];
        });
      const pub = ports.filter(p => p.addrs.some(a => a !== '::1' && !a.startsWith('127.'))).length;
      return `<div class="subbar-count">${ports.length} listening · ${pub} public · ${ports.filter(p => p.pinned).length} pinned</div>` + ch.html +
        table(regions, [['', 'fav-col'], ['Port', '', 'port'], ['PID', 'num', 'pid'], ['Started', 'num', 'start'], ['Process', '', 'name'], ['Address', '', 'addr'], ['User', '', 'user'], ['CPU', 'num', 'cpu'], ['MEM', 'num', 'mem'], ['']], rows, 'Nothing listening matches');
    }
    if (mtab === 'containers') {
      if (!s.containers?.length) return emptyHero({ title: 'No containers to show', text: (s.errors || []).find(e => /docker/i.test(e)) || 'Check that Docker is installed, has containers, and the agent belongs to the docker group.' });
      const stacks = stackList(s.containers), sub = csub.tab === 'stacks' && stacks.length ? 'stacks' : 'containers', f = csub.filter;
      const ch = chips(s.containers);
      const keep = x => f === 'all' || (f === 'running') === (sub === 'stacks' ? x.on > 0 : x.state === 'running');
      const bar = `<div class="subbar">${stacks.length ? `<div class="subtabs" role="tablist">${Object.entries(CSUB).map(([k, [l, icon]]) => `<button role="tab" aria-selected="${k === sub}" aria-label="${l}" title="${l}" onclick="HuntViews.machines.csub('tab', '${k}')">${icon}<span class="tab-label">${l}</span></button>`).join('')}</div>` : ''}
        <div class="seg">${[['all', 'All'], ['running', 'Running'], ['stopped', 'Stopped']].map(([k, l]) => `<button class="${k === f ? 'active' : ''}" onclick="HuntViews.machines.csub('filter', '${k}')">${l}</button>`).join('')}</div>
        ${sub === 'containers' ? ch.html.replace('patterns mpatterns', 'patterns') : ''}</div>`;
      return bar + (sub === 'stacks' ? stacksBody(m, sorted(stacks.filter(keep)), q, regions) : containersBody(m, sorted(ch.pick(s.containers)).filter(keep), q, regions));
    }
    return '';
  }

  // Terminal: your own SSH from this Mac, in Hunt's terminal. The agent plays no part.
  function termHTML(m, regions) {
    const x = muxes[m.id] || {};
    const rows = (x.sessions || []).map(t => [JSON.stringify([t.mux, t.name]), `<button class="mrowbtn" data-id="${m.id}" data-mux="${esc(t.mux)}" data-s="${esc(t.name)}" onclick="HuntViews.machines.attach(this.dataset.id, this.dataset.mux, this.dataset.s)">
      <span class="mmux">${esc(t.mux)}</span><b>${esc(t.name)}</b><em>${t.windows} window${t.windows > 1 ? 's' : ''}${t.attached ? ' · attached elsewhere' : ''}</em><span class="link">Attach ›</span></button>`]);
    return `<section class="mgroup"><h4>Sessions <button class="link-btn" onclick="HuntViews.machines.sessions('${m.id}')">Refresh</button></h4>
        <div class="mlist">${x.loading ? '<div class="mlistrow hcap">Looking for tmux and zellij sessions…</div>' : x.error ? `<div class="mlistrow hcap">${esc(x.error)}</div>`
          : rows.length ? `<div ${regions.list(rows)}></div>` : (x.sessions ? '<div class="mlistrow hcap">No tmux or zellij sessions</div>' : '')}
          ${(h => `<button class="mrowbtn" onclick="HuntViews.machines.shell('${m.id}')" title="${h.title}"><span class="mmux">ssh</span><b>New shell</b><em>${esc(m.ssh || m.host)}${h.why}</em><span class="link">Open ›</span></button>`)(shellHint(m))}</div></section>
      <section class="mgroup"><h4>Connect as</h4><div class="mlist"><label class="mlistrow"><input name="ssh" class="minline" value="${esc(m.ssh || '')}" placeholder="${esc(m.host)}" spellcheck="false"
        onchange="HuntViews.machines.customize('${m.id}', {ssh: this.value.trim()}, this).then(() => HuntViews.machines.sessions('${m.id}'))"></label></div>
        <p class="hcap mnote">Your own SSH from this Mac: user@host or a name from ~/.ssh/config. The agent can't open shells, so it can't be turned into one.</p></section>`;
  }

  function securityHTML(m) {
    const s = m.scope || {};
    const shared = SCOPES.filter(([k]) => s[k] && k !== 'actions').map(([, l]) => l).join(', ') || 'nothing';
    const layers = [
      [ICON.key, 'Paired to this Mac only', 'Its key and this Mac\'s are pinned to each other', true],
      [ICON.lock, 'Encrypted both ways', 'TLS 1.3, both sides prove who they are', true],
      [ICON.net, m.networks === 'any' ? 'Reachable from any network' : 'Private networks only', m.networks === 'any' ? 'Only this Mac\'s key gets in, but the port is open everywhere' : 'LAN and Tailscale; others dropped before TLS', m.networks !== 'any'],
      [ICON.eye, 'Shares ' + shared, 'Only root on the machine can change this', true],
      s.actions ? [ICON.finger, 'Actions need Touch ID', 'Signed in this Mac\'s Secure Enclave, checked by the machine', true] : [ICON.hand, 'Read-only', 'It can\'t stop anything', true],
    ];
    const lit = layers.filter(l => l[3]).length;
    return `<section class="mgroup"><h4>Security</h4><div class="mlist msec">
      <div class="mshield-big">${[0, 1, 2, 3, 4].map(i => `<i class="${i < lit ? 'on' : ''}"></i>`).join('')}${ICON.shield.replace(/width="14" height="14"/, 'width="30" height="30"')}<b>${lit}/5</b></div>
      <ul>${layers.map(([ic, t, d, ok]) => `<li class="${ok ? 'ok' : 'warn'}">${ok ? ICON.check : ICON.warn}<div><b>${esc(t)}</b><span>${esc(d)}</span></div></li>`).join('')}</ul></div></section>`;
  }

  const updateRequests = new Map();
  function compareAgentVersions(installed, latest) {
    const release = /^v?\d+(?:\.\d+)*$/;
    if (typeof installed !== 'string' || typeof latest !== 'string' || !release.test(installed) || !release.test(latest)) return null;
    const parts = v => v.replace(/^v/, '').split('.').map(BigInt);
    const a = parts(installed), b = parts(latest);
    for (let i = 0; i < Math.max(a.length, b.length); i++) {
      const x = a[i] ?? 0n, y = b[i] ?? 0n;
      if (x !== y) return x < y ? -1 : 1;
    }
    return 0;
  }

  // Older agents did not advertise their installed binary name.
  const agentBinary = m => m.snap && !m.snap.huntAgent ? HuntMigration.previousAgentBinary : 'hunt-agent';
  function agentCommands(m, action) {
    const names = m.snap ? [agentBinary(m)] : ['hunt-agent', HuntMigration.previousAgentBinary];
    return names.map(bin => `sudo /usr/local/bin/${bin} ${action}`);
  }
  // A legacy install has to be reinstalled under Hunt's name, which also brings it up to date.
  const updateCommand = m => m.snap?.legacyInstall ? m.reinstallCommand : agentCommands(m, 'update')[0];
  // Hunt can ask the agent itself, once; if that didn't work, SSH shows why.
  const canSignUpdate = m => m.snap?.updater && !m.snap.legacyInstall && canAct(m) && updateRequests.get(m.id)?.phase !== 'failed'
    && compareAgentVersions(m.snap.version, data().latestAgentVersion) === -1;

  // Update requests by machine. phase: sign (Touch ID is up), terminal (SSH is open),
  // wait (until the new version reports in), failed.
  const UPDATE_WAIT = 180000;
  let updateTimer;
  function settleUpdates() {
    clearTimeout(updateTimer);
    let next = Infinity;
    for (const [id, r] of updateRequests) {
      const m = byId(id), s = m?.snap;
      if (!m) { updateRequests.delete(id); continue; }
      if (r.phase === 'terminal' || r.phase === 'sign') continue;
      const order = compareAgentVersions(s?.version, r.targetVersion), reached = order === null ? r.move : order >= 0;
      if (s && m.status === 'online' && reached && !(r.move && s.legacyInstall)) {
        updateRequests.delete(id);
        if (!r.exit) showToast(`${m.name}: agent updated to v${s.version}`, 'success');
      } else if (r.phase === 'wait') {
        const left = r.startedAt + UPDATE_WAIT - Date.now();
        if (left <= 0) r.phase = 'failed'; else next = Math.min(next, left);
      }
    }
    if (next < Infinity) updateTimer = setTimeout(render, next);
  }
  function agentLine(m) {
    const s = m.snap;
    if (!s?.version) return '';
    const latest = data().latestAgentVersion, order = compareAgentVersions(s.version, latest), phase = updateRequests.get(m.id)?.phase;
    const busy = { sign: 'Waiting for Touch ID…', terminal: 'Updating in the terminal…', wait: 'Updating…' }[phase];
    const online = m.status === 'online', due = order === -1 || s.legacyInstall;
    let state = '', button = '';
    if (busy) state = `<span class="magent-busy">${ICON.redo}${busy}</span>`;
    else if (due) {
      const what = phase === 'failed' ? 'The update didn\'t finish' : order === -1 ? `v${esc(latest.replace(/^v/, ''))} is available` : 'Installed under Hunt\'s old name, needs a one-time update';
      state = `<span${phase === 'failed' ? ` class="magent-failed">${ICON.warn}` : '>'}${what}${online ? '' : '. Bring the machine online to update it.'}</span>`;
      if (online) {
        const why = canSignUpdate(m) ? 'Asks for Touch ID' : 'Runs over SSH in Hunt\'s terminal, where sudo may ask for a password';
        button = `<button class="hbtn primary" title="${why}" onclick="HuntViews.machines.updateAgent('${m.id}')">${ICON.update}Update agent</button>`;
      }
    } else if (order === 0) state = `<span class="magent-ok">${ICON.check}Up to date</span>`;
    return `<div class="magent"><b>v${esc(s.version)}</b><span class="magent-state" role="status">${state}</span>${button}</div>`;
  }

  // Signing in is the one thing Hunt can't guess: ask here, then carry on with the update
  function updateSheet(m) {
    const r = reach[m.id]?.reason, failed = updateRequests.get(m.id)?.phase === 'failed';
    const why = failed ? 'The last try didn\'t finish. Run it over SSH to see what the machine says.'
      : r ? `${esc(r)}. Check how Hunt signs in to ${esc(m.name)}.` : `Hunt updates this agent over SSH, and SSH isn't set up for ${esc(m.name)} yet.`;
    updating = m.id;
    const el = sheet('mupdSheet', `
      <div class="modal-header"><div class="modal-title">Update agent on ${esc(m.name)}</div><button class="modal-close" aria-label="Close" onclick="HuntViews.machines.close()">&times;</button></div>
      <p class="msub">${why}</p>
      <form onsubmit="event.preventDefault();HuntViews.machines.updateAs('${m.id}', this)">
        <label class="mfield"><span>Connect as</span><input name="ssh" value="${esc(m.ssh || '')}" placeholder="user@${esc(m.host)}" spellcheck="false" autocomplete="off" autocapitalize="off">
          <small>Use user@host or a ~/.ssh/config name. Hunt remembers it for this machine.</small></label>
        <p class="msub">The update runs in Hunt's terminal. If sudo asks, type that machine's password there. Hunt never saves it.</p>
        <div class="modal-footer"><button type="button" class="hbtn ghost" onclick="HuntViews.machines.copyUpdate('${m.id}')">${ICON.copy}Copy command instead</button>
          <button class="btn-primary">Update agent</button></div>
      </form>`, true);
    el.querySelector('[name="ssh"]').focus();
  }
  function updateOverSsh(m) {
    const request = { phase: 'terminal', targetVersion: data().latestAgentVersion, move: !!m.snap?.legacyInstall };
    updateRequests.set(m.id, request);
    openSession({ id: m.id, kind: 'agent-update' }, `Update agent on ${m.name}`, 'machines', code => {
      if (updateRequests.get(m.id) !== request) return;
      if (code === null) updateRequests.delete(m.id);
      else if (code) Object.assign(request, { phase: 'failed', exit: code }); // a new version doesn't make this a success
      else Object.assign(request, { phase: 'wait', startedAt: Date.now() });
      render();
    });
    render();
  }

  function settingsHTML(m) {
    const s = m.snap, h = s?.host || {};
    const ips = (s?.net || []).flatMap(i => (i.addrs || []).filter(a => !a.startsWith('fe80')).map(a => `${esc(a.split('/')[0])} <em>${esc(i.name)}</em>`));
    const about = [['System', h.distro], ['Kernel', h.kernel && `${h.kernel} · ${h.arch}`], ['Processor', h.cpuModel && `${h.cpuModel} · ${h.cores} cores`],
      ['Memory', h.memTotal && bytes(h.memTotal)], ['Runs on', { bare: 'Hardware', vm: 'Virtual machine', container: 'Container' }[h.virt]], ['Model', h.model],
      ['Up for', s && dur(s.uptime)]].filter(([, v]) => v);
    return `${about.length ? `<section class="mgroup"><h4>About</h4><dl class="mfacts">${about.map(([k, v]) => `<dt>${k}</dt><dd>${esc(String(v))}</dd>`).join('')}${s?.version ? `<dt>Agent</dt><dd>${agentLine(m)}</dd>` : ''}${ips.length ? `<dt>Addresses</dt><dd>${ips.join('<br>')}</dd>` : ''}</dl></section>` : ''}
      <div class="mcols2"><div>
      <section class="mgroup"><h4>Appearance</h4><div class="mlist">
        <div class="mlistrow mlook"><button class="mdpic" title="Change icon" onclick="HuntViews.machines.lookOpen('${m.id}')">${avatar(m, 56)}<i>${ICON.edit}</i></button>
          <div><input name="mname" class="minline big" value="${esc(m.name)}" maxlength="40" onchange="HuntViews.machines.customize('${m.id}', {name: this.value}, this)">
          <span class="hcap"><button class="link-btn" onclick="HuntViews.machines.lookOpen('${m.id}')">Change icon</button>${m.picture || m.icon || m.emoji ? ` · <button class="link-btn" onclick="HuntViews.machines.lookReset('${m.id}')">Use default</button>` : ''}</span></div></div>
        <div class="mlistrow"><span>Colour</span><span class="mswatches">${COLORS.map(c => `<button class="mswatch${c === m.color ? ' on' : ''}" style="background:${c}" aria-label="${c}" onclick="HuntViews.machines.customize('${m.id}', {color: '${c}'})"></button>`).join('')}</span></div>
      </div></section>
      <section class="mgroup"><h4>Connection</h4><div class="mlist">
        <div class="mlistrow"><span>Address</span><span class="dim mono">${esc(m.host)}:${m.port}</span></div>
        <div class="mlistrow"><span>Paired</span><span class="dim">${m.pairedAt ? new Date(m.pairedAt).toLocaleDateString() : '–'}</span></div>
        <label class="mlistrow"><span>SSH target</span><input class="minline right mono" value="${esc(m.ssh || '')}" placeholder="Automatic" onchange="HuntViews.machines.customize('${m.id}', {ssh: this.value.trim()}, this)"></label>
        <label class="mlistrow"><span>Pair again</span><input name="repair" class="minline right mono" placeholder="code from ${agentCommands(m, 'pair').join(' or ')}" spellcheck="false"><button class="link-btn" onclick="HuntViews.machines.repair('${m.id}')">Pair</button></label>
      </div></section>
      <section class="mgroup"><div class="mlist"><button class="mrowbtn danger" onclick="HuntViews.machines.remove('${m.id}')">${ICON.trash}<b>Remove from Hunt</b></button></div></section>
    </div><div>${securityHTML(m)}</div></div>`;
  }

  // advisory only: the button always works, a known problem just shows next to it
  function shellHint(m) {
    const why = reach[m.id]?.reason, ssh = `ssh ${esc(m.ssh || m.host)}`;
    return { why: why ? ` · ${esc(why)}` : '', title: why ? `${esc(why)}: ${ssh} may not connect` : `${ssh} in Hunt` };
  }
  function shellBtn(m) {
    const h = shellHint(m);
    return `<button class="btn-primary mshell" onclick="HuntViews.machines.shell('${m.id}')" title="${h.title}">${ICON.term}Open Shell${h.why}</button>`;
  }

  function page(m, regions) {
    const s = m.snap, h = s?.host, q = searchInput.value.trim().toLowerCase();
    const tabs = tabsOf(m);
    if (!tabs.some(([k]) => k === mtab)) mtab = 'overview';
    const count = { overview: live(m).filter(i => i.severity !== 'done').length || '', processes: s?.processes?.length, agents: m.agents?.length, services: s?.services?.length, ports: new Set((s?.ports || []).map(p => `${p.port}/${p.proto}`)).size, containers: s?.containers?.length };
    return `<div class="mpage" style="--mc:${m.color}">
      <header class="mphead">
        <button class="mback" onclick="HuntViews.machines.back()" title="All machines  Esc">${ICON.back}Machines</button>
        <div class="mpid">${avatar(m, 44)}<div class="mtitle"><b>${esc(m.name)}</b><span>${esc(h?.hostname || m.host)}${h?.distro ? ` · ${esc(h.distro)}` : ''}${s ? ` · up ${dur(s.uptime)}` : ''}</span></div>${statusPill(m)}</div>
        ${shellBtn(m)}
      </header>
      ${m.status === 'untrusted' ? `<div class="malert">${ICON.warn}<div><b>This machine's key changed.</b> Hunt stopped talking to it. If you reinstalled the agent, run ${agentCommands(m, 'pair').map(cmd => `<code>${cmd}</code>`).join(' or ')} there and paste the code in Settings. If you didn't, someone may be posing as it.</div></div>` : ''}
      <nav class="subtabs mtabs" role="tablist">${tabs.map(([k, l], i) => `<button role="tab" aria-selected="${k === mtab}" aria-label="${l}" title="${l}${count[k] ? ` · ${count[k]}` : ''}" onclick="HuntViews.machines.tab('${k}')">${TAB_ICON[k]()}<span class="tab-label">${l}</span>${count[k] ? `<span class="${k === 'overview' ? 'malertn' : 'mcount'}">${count[k]}</span>` : ''}</button>`).join('')}</nav>
      <div class="mpbody">${tabBody(m, q, regions)}</div>
    </div>`;
  }

  // pictures are resized here to 256 px, so the agent data never carries big images
  function resize(file) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.onload = () => {
        const c = document.createElement('canvas'), k = Math.min(1, 256 / Math.max(img.width, img.height));
        c.width = Math.round(img.width * k); c.height = Math.round(img.height * k);
        c.getContext('2d').drawImage(img, 0, 0, c.width, c.height);
        URL.revokeObjectURL(img.src);
        resolve(c.toDataURL('image/png'));
      };
      img.onerror = reject;
      img.src = URL.createObjectURL(file);
    });
  }

  HuntViews.machines = {
    exportRows() {
      if (openId) return null; // a machine's page: its tables export like any other
      const list = data().machines || [];
      return { cols: ['Name', 'Host', 'Status', 'OS', 'CPU %', 'Memory used', 'Memory total', 'Uptime', 'Agent'],
        rows: list.map(m => { const s = m.snap || {}; return [m.name, m.port && m.port !== 7337 ? `${m.host}:${m.port}` : m.host, m.status, s.host?.distro || '', s.cpu ? Math.round(s.cpu.usage) : '',
          s.mem ? bytes(s.mem.used) : '', s.mem ? bytes(s.mem.total) : '', s.uptime ? dur(s.uptime) : '', s.version || '']; }) };
    },
    render, close, stopPortChecks,
    leave() {
      stopPortChecks(); this.panel?.suspend(); close();
      muxes = {}; ICONS = EMOJI = null;
      clearTimeout(updateTimer);
    },
    release() { this.panel?.release(); expanded.clear(); },
    pinPort(key) {
      const id = openId;
      pinWrites = pinWrites.then(async () => {
        const m = byId(id);
        if (!m) return;
        const r = await sourceAction('machines', 'pinPort', { id, key, pinned: !m.portPins?.includes(key) });
        if (r && byId(id)) byId(id).portPins = r.portPins;
        if (Hunt.tab === 'machines' && openId === id) render();
      });
    },
    snooze(id, ms) {
      if (id) snoozed[id] = Date.now() + ms; else snoozed = {};
      for (const [k, t] of Object.entries(snoozed)) if (t < Date.now()) delete snoozed[k];
      try { localStorage.setItem('hunt:machine-snooze', JSON.stringify(snoozed)); } catch {}
      badge(); render();
    },
    metric(k) {
      if (!this.panel) this.panel = vitalsPanel({
        visible: () => Hunt.tab === 'machines' && mtab === 'overview' && !!openId,
        stamp: () => { const m = byId(openId); return m && `${m.lastSeen}/${m.status}/${canAct(m)}/${currentSettings.usageDays}`; },
        procs: g => (byId(openId)?.snap?.processes || []).filter(p => p.name === g.name).map(p => ({ ...p, mem: p.mem / 1048576 })),
        cores: () => byId(openId)?.snap?.host?.cores || 1,
        mount: el => { const slot = document.getElementById('machinePanelSlot'); if (slot && el.parentNode !== slot) slot.append(el); },
        read: (by, mins, limit) => mins === 'live' ? liveMetric(byId(openId), by, limit) : sourceAction('machines', 'usage', { id: openId, by, mins }),
        stop: p => signed(byId(openId), 'process-stop', pidStart(p), p.name, ICON.stop, 'Stop'),
      });
      this.panel.tile(k);
    },
    toggleProcess(pid) { if (!expanded.delete(pid)) expanded.add(pid); render(); },
    filterAgents(k) { agentFilter = k; render(); },
    showIssue(tab, key) {
      searchInput.value = '';
      if (tab === 'processes') {
        const parents = new Map((byId(openId)?.snap?.processes || []).map(p => [p.pid, p.ppid]));
        let pid = Number(key.slice(2));
        while (parents.has(pid)) {
          const parent = parents.get(pid);
          if (!(parent > 2)) break;
          parents.delete(pid);
          if (parents.has(parent)) expanded.add(parent);
          pid = parent;
        }
      }
      revealRow('machines', key, '', () => this.tab(tab));
    },
    showAgent(pid) { agentFilter = 'all'; searchInput.value = ''; revealRow('machines', `g:${pid}`, '', () => this.tab('agents')); },
    sort(k, num) { const st = msort[mtab]; msort[mtab] = { k, dir: st?.k === k ? -st.dir : num ? -1 : 1 }; render(); },
    open(id) { this.panel?.close(); muxes = {}; reach = {}; expanded.clear(); agentFilter = 'all'; openId = id; searchInput.value = ''; window.scrollTo(0, 0); render(); },
    back() { this.panel?.close(); openId = null; searchInput.value = ''; render(); },
    tab(k) {
      this.panel?.close(); mtab = k;
      try { localStorage.setItem('hunt:machine-tab', k); } catch {}
      render();
    },
    async sessions(id) {
      if (Hunt.tab !== 'machines' || openId !== id) return;
      const pending = muxes[id] = { ...muxes[id], loading: true };
      render();
      const r = await sourceAction('machines', 'sessions', { id });
      if (muxes[id] !== pending) return;
      muxes[id] = r ? { sessions: r.sessions, error: r.error } : { error: 'Couldn\'t list sessions' };
      render();
    },
    async sshCheck(id) {
      if (reach[id]) return;
      const pending = reach[id] = { loading: true };
      const r = await sourceAction('machines', 'sshCheck', { id }, () => {});
      if (reach[id] !== pending) return; // the target changed meanwhile
      reach[id] = { reason: r ? r.reason : null };
      if (Hunt.tab === 'machines' && openId === id) render();
    },
    dockerTerm(btn) {
      closeAllMenus();
      const m = byId(btn.dataset.id), k = btn.dataset.k, t = btn.dataset.t;
      if (!m) return;
      const c = m.snap?.containers?.find(x => x.id === t);
      openSession({ id: m.id, kind: k, target: t }, k === 'stack-update' ? `Update ${t} on ${m.name}` : `${c?.name || t.slice(0, 12)} on ${m.name}`, 'machines');
    },
    shell(id) { const m = byId(id); if (m) openSession({ id }, `${m.name} shell`, 'machines'); },
    attach(id, mux, session) { const m = byId(id); if (m) openSession({ id, mux, session }, `${session} on ${m.name}`, 'machines'); },
    openAdd(id) {
      adding = { id: id || null, step: 0, host: '', name: '', port: '7337', preset: 'watch', scope: { ...PRESETS[0][4] }, networks: 'private' };
      renderAdd();
      if (id && byId(id)?.status === 'pending') this.previewTarget(id);
      const form = adding;
      if (!id) sourceAction('machines', 'nearby').then(r => {
        if (!form || adding !== form) return;
        found = r?.found || [];
        if (adding.step === 0) renderAdd();
      });
    },
    set(k, v) {
      adding[k] = v;
      if (k === 'preset' && v !== 'custom') adding.scope = { ...PRESETS.find(p => p[0] === v)[4] };
      if (k === 'host') { const b = document.querySelector('#maddSheet .modal-footer .btn-primary'); if (b) b.disabled = !v.trim(); return; }
      if (k !== 'ssh' && k !== 'name' && k !== 'port') renderAdd();
    },
    scope(k, on) { adding.scope[k] = on; renderAdd(); },
    pickHost(host, name) { Object.assign(adding, { host, name: adding.name || name }); renderAdd(); },
    next() { if (adding.host.trim()) { adding.step = 1; renderAdd(); } },
    back1() { adding.step = 0; renderAdd(); },
    onlyStack(name) { csub.tab = 'containers'; this.csub('filter', 'all'); searchInput.value = name; searchInput.dispatchEvent(new Event('input')); },
    csub(k, v) { csub[k] = v; try { localStorage.setItem('hunt:machine-ctr', JSON.stringify(csub)); } catch {} render(); },
    tourGo(i) { adding.tour = i; renderAdd(); },
    lookOpen(id) { look = { id, tab: 'icons', q: '' }; lookHTML(); lookLoad(); },
    lookTab(tab) { look.tab = tab; look.q = ''; lookHTML(); lookLoad(); },
    lookFind(q) { look.q = q; lookHTML(); },
    async useIcon(slug) {
      const i = ICONS.find(x => x[0] === slug), id = look.id;
      if (i && await sourceAction('machines', 'customize', { id, icon: { slug: i[0], title: i[1], hex: i[2], path: i[3] } })) {
        Object.assign(byId(id), { icon: { slug: i[0], title: i[1], hex: i[2], path: i[3] }, emoji: '', picture: null }); close(); render();
      }
    },
    async useEmoji(e) {
      const id = look.id;
      if (await sourceAction('machines', 'customize', { id, emoji: e })) { Object.assign(byId(id), { emoji: e, icon: null, picture: null }); close(); render(); }
    },
    async usePicture(file) { const id = look.id; close(); await HuntViews.machines.pic(id, file); },
    async lookReset(id) {
      const m = byId(id);
      if (m.picture) await HuntViews.machines.pic(id, null);
      if (await sourceAction('machines', 'customize', { id, icon: null, emoji: '' })) { Object.assign(m, { emoji: '', icon: null, picture: null }); close(); render(); }
    },
    cmd: id => byId(id)?.command || '',
    async create() {
      const f = adding, el = document.getElementById('maddSheet');
      const scope = Object.fromEntries(SCOPES.map(([k]) => [k, !!f.scope[k]]));
      const r = await sourceAction('machines', 'add', { host: f.host.trim(), name: f.name.trim(), port: f.port, scope, networks: f.networks });
      if (!r) return;
      // show the command right away; the next scan fills in the waiting state
      Hunt.sourceData.machines.machines.push({ id: r.id, name: f.name.trim() || defaultName(f.host.trim()), host: f.host.trim(), port: +f.port, color: COLORS[0], status: 'pending', command: r.command, scope, networks: f.networks });
      if (adding !== f) return;
      adding = { id: r.id, how: 'ssh', tour: null };
      el?.remove();
      renderAdd();
      this.previewTarget(r.id);
    },
    async confirm(id, matches, keyCode) {
      const result = await sourceAction('machines', 'confirm', { id, matches, keyCode });
      if (!result) return;
      if (!matches) { close(); showToast('Forgot it. Add the machine again to start over.'); }
      else { const m = byId(id); if (m) m.status = 'online'; renderAdd(); }
      render();
    },
    async previewTarget(id) {
      const f = adding, r = await sourceAction('machines', 'sshTarget', { id });
      if (adding === f) { f.target = r?.target || byId(id)?.host; renderAdd(); }
    },
    async ssh(id) {
      const m = byId(id);
      if (!m) return;
      const f = adding, ssh = (f.ssh ?? m.ssh ?? '').trim();
      if (ssh !== (m.ssh || '')) {
        if (!await sourceAction('machines', 'customize', { id, ssh })) return;
        m.ssh = ssh;
        delete reach[id];
      }
      if (adding === f) openSession({ id }, `Install on ${m.name}`, 'machines');
    },
    async act(btn) {
      closeAllMenus();
      const { id, a: action, t: target, l: label } = btn.dataset;
      btn.classList.add('busy');
      const r = await sourceAction('machines', 'act', { id, action, target, label });
      btn.classList.remove('busy');
      if (r) showToast(`Done: ${label}`, 'success');
    },
    // One button, three ways: signed by Touch ID, over SSH, or ask how to sign in first
    async updateAgent(id) {
      const m = byId(id), last = updateRequests.get(id);
      if (m?.status !== 'online' || last && last.phase !== 'failed') return;
      if (canSignUpdate(m)) {
        const request = { phase: 'sign', targetVersion: data().latestAgentVersion };
        updateRequests.set(id, request);
        render();
        let error;
        if (await sourceAction('machines', 'act', { id, action: 'agent-update', target: '', label: '' }, e => { error = e; showToast(e, 'warn'); })) Object.assign(request, { phase: 'wait', startedAt: Date.now() });
        else if (/^(Cancelled|Touch ID wasn't confirmed)/.test(error)) updateRequests.delete(id);
        else request.phase = 'failed'; // next click goes over SSH
        return render();
      }
      if (last || reach[id]?.reason) return updateSheet(m);
      if (!m.ssh) { // a name in ~/.ssh/config is as good as one set here
        const r = await sourceAction('machines', 'sshTarget', { id }, () => {});
        if (Hunt.tab !== 'machines' || openId !== id || updateRequests.has(id) || !byId(id)) return;
        if (!r || r.target === m.host) return updateSheet(m);
      }
      updateOverSsh(m);
    },
    async updateAs(id, form) {
      const m = byId(id), button = form.querySelector('.btn-primary');
      if (!m || button.disabled) return;
      const ssh = form.elements.ssh.value.trim(); // empty: your ssh config or Mac user name decides
      if (ssh !== (m.ssh || '')) {
        button.disabled = true;
        const saved = await sourceAction('machines', 'customize', { id, ssh });
        button.disabled = false;
        if (!saved) return;
        delete reach[id];
      }
      const now = byId(id);
      if (!now) return close();
      now.ssh = ssh;
      if (updating !== id) return; // closed meanwhile
      close();
      updateOverSsh(now);
    },
    copyUpdate(id) {
      const m = byId(id), cmd = m?.status === 'online' && updateCommand(m);
      if (cmd) copyText(cmd, 'Command'); else showToast('Bring the machine online first, the command is made for it', 'warn');
    },
    async customize(id, patch, input) {
      const submitted = input?.value;
      if (await sourceAction('machines', 'customize', { id, ...patch })) { Object.assign(byId(id), patch); if ('ssh' in patch) delete reach[id]; }
      else if (input && input.value === submitted) input.value = input.getAttribute('value');
      render();
    },
    async pic(id, file) {
      const dataUrl = file ? await resize(file).catch(() => null) : null;
      if (file && !dataUrl) return showToast('That picture couldn\'t be read', 'warn');
      if (await sourceAction('machines', 'picture', { id, dataUrl })) { Object.assign(byId(id), dataUrl ? { picture: Date.now(), icon: null, emoji: '' } : { picture: null }); render(); }
    },
    async repair(id) {
      const token = view.querySelector('[name="repair"]')?.value || '';
      if (await sourceAction('machines', 'repair', { id, token })) { const f = view.querySelector('[name="repair"]'); if (f) f.value = ''; showToast('Pairing again: Hunt will check in a few seconds'); }
    },
    async remove(id) {
      const m = byId(id);
      if (!m || !await confirmDialog(`Remove ${m.name}?`, `Hunt forgets it and its key. The agent keeps running there until you run ${agentCommands(m, 'uninstall').join(' or ')} on it.`, 'Remove')) return;
      if (await sourceAction('machines', 'remove', { id })) { close(); openId = null; render(); showToast(`Removed ${m.name}`); }
    },
  };
})();
