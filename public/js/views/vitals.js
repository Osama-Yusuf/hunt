// Home's CPU, Memory, Disk and Network panels: what's using each, grouped by dev server, coding
// agent or app (home source action "top"), refreshed every 2 s while open and Home is in view. Rows
// retain their nodes between readings and hold their order while the pointer is over the list.
// A period other than Live ranks by the average over it, from the usage history (action "usage").
function vitalsPanel(source) {
  const EVERY = 2000, EVERY_PAST = 30000, SHOWN = 10;
  const PERIODS = [['live', 'Live'], [5, '5 min'], [60, '1 hour'], [1440, '24 hours'], [10080, '7 days']];
  const periodKey = source ? 'hunt:machine-vitals-period' : 'hunt:vitals-period';
  const V = source ? 'HuntViews.machines.panel' : 'HuntViews.vitals';
  let period = 'live';
  try { period = JSON.parse(localStorage.getItem(periodKey)) ?? 'live'; } catch {}
  if (!PERIODS.some(p => p[0] === period)) period = 'live';
  const live = () => period === 'live';
  const rate = n => { const u = ['B', 'KB', 'MB', 'GB']; let i = 0; while (n >= 1000 && i < 3) { n /= 1000; i++; } return `${n < 10 && i ? n.toFixed(1) : Math.round(n)} ${u[i]}/s`; };
  const METRIC = {
    cpu: { label: 'CPU', of: g => g.cpu, show: v => `${v >= 10 ? Math.round(v) : v.toFixed(1)}%`, color: 'var(--usage-color, var(--accent))' },
    mem: { label: 'Memory', of: g => g.mem, show: v => formatMem(v), color: 'var(--usage-color, var(--accent))' },
    disk: { label: 'Disk', of: g => g.diskR + g.diskW, show: v => rate(v), color: 'var(--yellow)', io: ['diskR', 'diskW', 'read', 'written'] },
    net: { label: 'Network', of: g => g.rx + g.tx, show: v => rate(v), color: 'var(--green)', io: ['rx', 'tx', 'received', 'sent'] },
  };
  const svg = paths => viewIcon(paths, 15, '', 1.9);
  const GLYPH = {
    process: svg('<path d="m5 8 4 4-4 4"/><path d="M12 17h7"/>'),
    system: svg('<path d="M12 3 4 7v6c0 4 3.5 7 8 8 4.5-1 8-4 8-8V7z"/>'),
    rest: svg('<circle cx="6" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="18" cy="12" r="1.2"/>'),
    chev: svg('<path d="m9 6 6 6-6 6"/>'),
    close: svg('<path d="M6 6l12 12M18 6 6 18"/>'),
  };

  let open = null, data = null, timer = null, inflight = null, hover = false, all = false;
  const expanded = new Set(), hist = new Map();
  let suspended = false;
  let order = [], generation = 0, lastSample;
  let el = null;
  const events = Live.listeners();
  function panelElement() {
    if (!el) {
      el = document.createElement('section');
      el.className = 'hpanel';
    }
    if (suspended || !el.parentNode) {
      events.clear();
      events.on(el, 'pointerenter', () => { hover = true; });
      events.on(el, 'pointerleave', () => { hover = false; });
      events.on(document, 'keydown', e => { if (e.key === 'Escape' && homeShown() && !document.querySelector('.actions-menu.open, #floatingMenu.open')) close(); });
      events.on(document, 'visibilitychange', () => { if (!document.hidden) poll(); });
    }
    return el;
  }

  // a string for an inline handler: JSON quoting, then HTML escaping for the attribute
  const js = v => esc(JSON.stringify(String(v)));
  const homeShown = () => (source ? source.visible() : Hunt.tab === 'home') && !document.hidden;
  const value = g => METRIC[open].of(g);

  async function poll() {
    clearTimeout(timer);
    if (!open || suspended || !homeShown() || inflight) return;
    const request = inflight = {};
    const by = open, at = period, seq = generation;
    const r = source ? await source.read(by, at, all ? Infinity : SHOWN) : await fetch(`/api/sources/home/${live() ? 'top' : 'usage'}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ by, mins: period }) })
      .then(x => x.ok ? x.json() : null).catch(() => null);
    if (inflight !== request) return;
    inflight = null;
    // switched while it loaded: ask again for what's shown now, rather than wait a whole interval
    if (seq !== generation || open !== by || period !== at) return poll();
    if (!homeShown()) return;
    if (source && period === 10080 && r && r.days !== 7) { period = 1440; return poll(); }
    if (source && live() && !r) { data = null; render(); }
    if (r) { data = r; if (live()) remember(); render(); }
    if (!open || (source && live())) return;
    timer = setTimeout(poll, live() ? EVERY : EVERY_PAST);
    keep();
  }
  // nettop stops 10 s after the last ask; a past Network view asks often enough to keep it recording
  let keepT;
  function keep() {
    clearTimeout(keepT);
    if (source || open !== 'net' || live() || !homeShown() || data?.on === false) return;
    fetch('/api/sources/home/netKeep', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' }).catch(() => {});
    keepT = setTimeout(keep, 5000);
  }
  // the last minute of each group, for its sparkline
  function remember() {
    const seen = new Set();
    for (const g of data.groups) {
      seen.add(g.key);
      if (!hist.has(g.key)) hist.set(g.key, []);
      const samples = hist.get(g.key);
      samples.push(value(g));
      if (samples.length > 30) samples.shift();
    }
    for (const key of hist.keys()) if (!seen.has(key)) hist.delete(key);
  }

  function icon(g) {
    // a period's app may not run now: its icon comes from the running copy, if any
    const pid = g.pid ?? (g.kind === 'app' && (Hunt.sourceData.apps?.apps || []).find(a => a.path === g.path)?.pid);
    if (g.kind === 'app' && g.hasIcon && pid) return `<img class="tp-icon" src="/api/app-icon/${esc(pid)}" alt="">`;
    if (g.kind === 'server') return `<span class="tp-icon">${runtimeIconHTML(g.runtime, g.runtimeColor, '', 18)}</span>`;
    if (g.kind === 'agent') return `<span class="tp-icon">${agentHTML(g.agent, g.agent)}</span>`;
    return `<span class="tp-icon tp-glyph">${GLYPH[g.kind === 'process' && macOS(g.path) ? 'system' : g.kind] || GLYPH.process}</span>`;
  }
  // Apple's own services that run as you (exchangenotesd, linkd): macOS restarts them anyway
  const macOS = p => /^\/(System|usr|bin|sbin|Library\/Apple)\/|^\/private\/var\/run\/com\.apple\./.test(p || '');
  function sub(g) {
    if (source && g.kind === 'rest') return 'Other usage on this machine';
    const n = g.count > 1 ? `${g.count} processes` : '';
    const parts = {
      server: [g.ports?.map(p => ':' + p).join(' '), g.cwd ? tildify(g.cwd) : 'dev server'],
      agent: [g.agent, g.cwd && tildify(g.cwd)],
      app: ['app'],
      process: [macOS(g.path) ? 'macOS, running as you' : g.path?.startsWith('/') ? tildify(g.path.replace(/\/[^/]*$/, '')) : ''],
      system: ['macOS'],
      rest: ['the kernel, and processes that started and ended between two readings'],
    }[g.kind] || [];
    // the busiest minute, so a short burst isn't hidden by the average
    const peak = !live() && g.peak > value(g) * 1.2 ? `busiest minute ${METRIC[open].show(g.peak)}` : '';
    return [...parts, live() ? n : '', peak].filter(Boolean).join(' · ');
  }

  const item = (label, onclick, cls = '') => `<button class="${cls}" onclick="${onclick}">${label}</button>`;
  function menu(g) {
    if (source || !live()) return '<span></span>'; // a period's groups are who, not which processes now
    const name = js(g.name), key = js(g.key);
    const list = {
      app: [item('Show', `${V}.app('show','${g.pid}')`), g.path && item('Show in Finder', `${V}.app('reveal','${g.pid}')`),
        '<div class="actions-divider"></div>', item('Quit', `${V}.app('quit','${g.pid}',${name},${g.startedAt ?? 'null'})`, 'danger'), item('Force quit', `${V}.app('forceQuit','${g.pid}',${name},${g.startedAt ?? 'null'})`, 'danger')],
      server: [g.ports?.length && item('Open in browser', `window.open('http://localhost:${g.ports[0]}')`),
        tabShown('servers') && item('Show in Ports', `revealRow('servers','${g.pid}:',${name})`),
        '<div class="actions-divider"></div>', item('Stop', `${V}.kill('${g.pid}',false,${name})`, 'danger')],
      agent: [HuntViews.coding?.canJump(g.pid) && item('Jump to it', `HuntViews.coding.jump('${g.pid}')`),
        tabShown('coding') && item('Show in Coding agents', `revealRow('coding','g:${g.pid}',${name})`),
        '<div class="actions-divider"></div>', item('Stop', `${V}.stopAgent('${g.pid}',${name},${g.startedAt ?? 'null'})`, 'danger')],
      process: [g.path?.startsWith('/') && item('Show in Finder', `${V}.reveal('${g.pid}')`),
        item(`Copy PID${g.count > 1 ? 's' : ''}`, `copyText('${g.pids.join(' ')}','PID')`),
        '<div class="actions-divider"></div>', item(g.count > 1 ? `Quit all ${g.count}` : 'Quit', `${V}.killGroup(${key},false)`, 'danger'),
        item('Force quit', `${V}.killGroup(${key},true)`, 'danger')],
      system: [item('Copy name', `copyText(${name},'Name')`), item('Copy PID', `copyText('${g.pid}','PID')`)],
    }[g.kind];
    const items = (list || []).filter(Boolean).join('');
    const id = 'tp-' + g.key.replace(/[^\w-]/g, '_');
    return items ? `<button class="actions-trigger" aria-label="Actions" onclick="event.stopPropagation();toggleActionsMenu('${id}',this)">⋯</button><div class="actions-menu" id="menu-${id}">${items}</div>` : '<span></span>';
  }

  // a group's processes hold their order under the pointer too, so Quit stays on its row
  const held = (prev, list, id) => { if (!hover || !prev) return list; const at = x => { const i = prev.indexOf(id(x)); return i < 0 ? 1e9 : i; }; return [...list].sort((a, b) => at(a) - at(b)); };
  function renderProcs(parent, g) {
    const m = METRIC[open];
    const previous = [...parent.children].map(node => node._liveKey);
    const list = held(previous, source ? source.procs(g) : g.procs, p => p.pid);
    const rows = list.map(p => [p.pid, `<div class="tp-proc"><code>${esc(p.pid)}</code><span class="trunc">${esc(p.name)}</span>
      <em>${m.show(m.of(p))}</em><span>${source ? source.stop(p) : p.mine && g.kind !== 'system' ? `<button onclick="HuntViews.vitals.kill('${p.pid}',false,${js(p.name)},${p.started ?? 'null'})" title="SIGTERM: ask it to stop">Quit</button><button class="danger" onclick="HuntViews.vitals.kill('${p.pid}',true,${js(p.name)},${p.started ?? 'null'})" title="SIGKILL: stop it now">Force</button>` : ''}</span></div>`]);
    if (g.count > list.length) rows.push(['more', `<div class="tp-more">and ${g.count - list.length} more</div>`]);
    Live.reconcile(parent, rows, Live.markup);
  }

  function summary() {
    if (source) {
      if (!data || (!live() && !data.covered)) return '';
      const t = data.total, suffix = live() ? '' : ' on average';
      if (open === 'cpu') return `<b>${Math.round(t.cpu / source.cores())}%</b> of ${source.cores()} cores busy${suffix}`;
      if (open === 'mem') return `<b>${formatMem(t.mem)}</b> in use${suffix}`;
      if (open === 'disk') return data.diskAvailable ? `Read <b>${rate(t.diskR)}</b> · Write <b>${rate(t.diskW)}</b>${suffix}` : '';
      return `↓ <b>${rate(t.rx)}</b> · ↑ <b>${rate(t.tx)}</b>${suffix}`;
    }
    const v = Hunt.sourceData.home?.vitals || {}, mc = v.machine || {};
    if (!live()) {
      const t = data?.total || {};
      if (!data?.groups?.length) return '';
      if (open === 'cpu') return `<b>${Math.round(t.cpu / (v.cores || 1))}%</b> of ${v.cores} cores busy on average`;
      if (open === 'mem') return 'Average of each minute';
      if (open === 'disk') return `<b>${rate(t.diskR + t.diskW)}</b> on average · read ${rate(t.diskR)} · write ${rate(t.diskW)}`;
      return `<b>↓ ${rate(t.rx)}</b> · <b>↑ ${rate(t.tx)}</b> whole Mac, on average`;
    }
    // the list's own window (kernel included), so the header and the rows add up
    const cpu = data?.total ? data.total.cpu / (v.cores || 1) : mc.cpu;
    if (open === 'cpu') return cpu == null ? '' : `<b>${Math.round(cpu)}%</b> of ${v.cores} cores busy`;
    if (open === 'mem') return mc.mem == null ? '' : `<b>${formatMem(mc.mem)}</b> of ${formatMem(v.totalMem || 0)} in use`;
    // every process, not just the groups listed
    const [a, b] = METRIC[open].io, r = data?.total?.[a] || 0, w = data?.total?.[b] || 0;
    return open === 'net' ? `<b>↓ ${rate(r)}</b> · <b>↑ ${rate(w)}</b>` : `<b>${rate(r + w)}</b> · read ${rate(r)} · write ${rate(w)}`;
  }
  const NOTE = {
    cpu: '% of one core, like Activity Monitor. Grouped by what started it: a dev server or agent owns everything it launched.',
    mem: 'Memory like Activity Monitor. macOS processes show resident memory: macOS doesn\'t share their exact footprint.',
    disk: 'Reads and writes by your processes. macOS doesn\'t share other users\' disk use, so its own services aren\'t listed.',
    net: 'Traffic on every interface but loopback, so not Hunt talking to your dev servers. From macOS\'s nettop, which runs only while this is open.',
  };

  // how much of the period is recorded, said plainly
  const span = s => s >= 5400 ? `${Math.round(s / 3600)} h` : `${Math.round(s / 60)} min`;
  function coverage() {
    if (live() || !(source ? data?.covered : data?.groups?.length)) return '';
    const of = PERIODS.find(p => p[0] === period)[1];
    const gap = data.covered < period * 60 * 0.9 ? `Recorded ${span(data.covered)} of the last ${of}: Hunt records only while it runs. ` : '';
    const net = !source && open === 'net' ? `Per-app traffic covers ${span(data.netCovered)}, the time this view was open; the total above is the whole Mac. ` : '';
    return gap + net;
  }
  function empty(m) {
    if (!data || data.by !== open) return 'Measuring…';
    if (source && open === 'disk' && (live() || data.covered)) return data.diskAvailable ? 'Per-process disk usage is unavailable remotely.' : 'This agent does not report disk I/O.';
    if (live()) return `Nothing is using the ${m.label === 'CPU' ? 'CPU' : m.label.toLowerCase()} right now.`;
    if (!data.on) return 'App usage isn\'t being recorded. <button class="link-btn" onclick="HuntViews.vitals.settings()">Turn it on in Settings</button>';
    if (!source && open === 'net' && !data.netCovered) return '<span class="tp-rec"><i></i>Recording per-app traffic now.</span> The first minute shows up here in about 2 minutes, and it keeps recording while this view is open. <button class="link-btn" onclick="HuntViews.vitals.period(\'live\')">Watch it live</button>';
    return data.covered ? `Nothing used the ${m.label === 'CPU' ? 'CPU' : m.label.toLowerCase()} in this period.` : 'Nothing recorded yet. Hunt records once a minute: check back in a couple of minutes.';
  }

  function render() {
    if (!open || suspended) return;
    const m = METRIC[open];
    const groups = data?.by === open ? data.groups : [];
    let gs = source ? groups.slice(0, all ? groups.length : SHOWN) : groups.filter(g => value(g) > 0);
    // hold the order under the pointer: values move, rows don't
    gs = held(order, gs, g => g.key);
    order = gs.map(g => g.key);
    const list = source || all ? gs : gs.slice(0, SHOWN);
    if (source && data && open !== 'disk' && (live() || data.covered)) {
      const rest = { key: 'rest', kind: 'rest', name: 'Rest' };
      for (const f of open === 'net' ? ['rx','tx'] : [open]) rest[f] = Math.max(0, (data.total[f] || 0) - list.reduce((n,g) => n + g[f], 0));
      if (value(rest)) list.push(rest);
    }
    const max = list.reduce((n,g) => Math.max(n, value(g)), 1e-9);
    const count = source && live() ? data?.count || 0 : groups.length;
    const available = source ? count : gs.length;
    const more = data?.count > available ? `Show top ${available} of ${data.count}` : `Show all ${available}`;
    el.className = `hpanel by-${open}`;
    const details = new Map();
    const regions = Live.regions();
    regions.render(el, `
      <header class="tp-head">
        <div class="subtabs" role="tablist">${Object.entries(METRIC).map(([k, x]) => `<button role="tab" aria-selected="${k === open}" onclick="${V}.show('${k}')">${x.label}</button>`).join('')}</div>
        <span class="tp-sum">${summary()}</span>
        <span class="tp-periods" role="radiogroup" aria-label="Period">${PERIODS.filter(([p]) => p !== 10080 || data?.days === 7 || period === 10080)
          .map(([p, label]) => `<button role="radio" aria-checked="${p === period}" onclick="${V}.period(${JSON.stringify(p).replace(/"/g, "'")})" title="${p === 'live' ? (source ? 'Latest machine snapshot' : 'The last 2 seconds, refreshed every 2') : `Average over the last ${label}, from the usage history`}">${p === 'live' ? '<i></i>' : ''}${label}</button>`).join('')}</span>
        <button class="tp-x" title="Close (Esc)" onclick="${V}.close()">${GLYPH.close}</button>
      </header>
      ${!source && open === 'disk' ? space() : ''}
      ${!data || data.by !== open || !list.length ? `<div class="tp-empty">${empty(m)}</div>` : `
      <div class="tp-list" ${regions.list(list.flatMap(g => {
        const v = value(g), w = (v / max * 100).toFixed(1), isOpen = expanded.has(g.key);
        const row = `<div class="tp-row kind-${g.kind}${isOpen ? ' is-open' : ''}" data-key="${esc(g.key)}">
          <button class="tp-main" ${live() && (!source || g.kind === 'process') ? `onclick="${V}.toggle(${js(g.key)})" title="${isOpen ? 'Hide' : 'Show'} its processes"` : 'tabindex="-1"'}>
            <span class="tp-chev">${live() && (!source || g.kind === 'process') && (g.count > 1 || g.kind !== 'rest') ? GLYPH.chev : ''}</span>${icon(g)}
            <span class="tp-name"><b class="trunc">${esc(g.name)}</b><small class="trunc">${esc(sub(g))}</small></span>
          </button>
          <span class="tp-bar"><i style="width:${w}%"></i></span>
          <span class="tp-spark">${sparkline(live() ? hist.get(g.key) : g.spark, { color: m.color, w: 72, h: 22 })}</span>
          <span class="tp-val">${m.io ? `<span title="${m.io[2]}">↓ ${rate(g[m.io[0]])}</span> <span title="${m.io[3]}">↑ ${rate(g[m.io[1]])}</span>` : m.show(v)}</span>
          ${menu(g)}
        </div>`;
        const rows = [['group:' + g.key, row]];
        if (live() && isOpen && g.kind !== 'rest') {
          const key = 'procs:' + g.key;
          rows.push([key, '<div class="tp-procs" data-live-slot></div>']);
          details.set(key, g);
        }
        return rows;
      }))}></div>
      ${available > SHOWN ? `<button class="link-btn tp-all" onclick="${V}.all()">${all ? 'Show fewer' : more}</button>` : ''}`}
      <p class="tp-note">${coverage()}${source ? ({ cpu: 'CPU is shown per core, grouped by process name.', mem: 'Resident memory by process name.', net: 'Traffic by container across all interfaces.' }[open] || '') : NOTE[open]}</p>`);
    for (const parent of el.querySelectorAll('.tp-procs')) renderProcs(parent, details.get(parent._liveKey));
    lit();
  }
  // Disk: what fills it (the Storage tab's last scan) above who's reading and writing now
  let spaceAt = 0, spaceKids = null;
  function space() {
    const st = Hunt.sourceData.storage || {}, d = st.disk, at = st.scan?.at;
    if (at && at !== spaceAt) {
      spaceAt = at;
      const seq = generation;
      sourceAction('storage', 'tree', { path: st.home, depth: 1 }).then(t => {
        if (generation !== seq || spaceAt !== at) return;
        spaceKids = t?.kids || null;
        if (open === 'disk') render();
      });
    }
    const go = `<button class="hbtn" onclick="huntCommand('tab-storage')">Open Storage</button>`;
    if (!d?.total) return '';
    const used = d.total - d.free;
    if (!at || !spaceKids) return `<div class="tp-space"><div class="tp-space-line"><span><b>${gb(d.free)}</b> free of ${gb(d.total)}</span><span class="tp-space-hint">Scan in Storage to see which folders fill it</span>${go}</div></div>`;
    const kids = spaceKids.filter(k => k.rest == null).slice(0, 6), HUE = [212, 152, 268, 32, 340, 188];
    const homeSize = spaceKids.reduce((a, k) => a + k.s, 0);
    return `<div class="tp-space">
      <div class="tp-space-bar" title="Your home folder: ${gb(homeSize)} of ${gb(used)} used">${kids.map((k, i) => `<i style="flex:${k.s};background:hsl(${HUE[i]} 65% 58%)" title="${esc(k.n)} · ${gb(k.s)}"></i>`).join('')}<i class="rest" style="flex:${Math.max(0, used - kids.reduce((a, k) => a + k.s, 0))}" title="Everything else"></i><i class="free" style="flex:${d.free}" title="Free · ${gb(d.free)}"></i></div>
      <div class="tp-space-line">${kids.map((k, i) => `<span><i style="background:hsl(${HUE[i]} 65% 58%)"></i>${esc(k.n)} <b>${gb(k.s)}</b></span>`).join('')}
        <span class="tp-space-free"><b>${gb(d.free)}</b> free</span>${st.clean ? `<span class="tp-space-clean">${gb(st.clean)} safe to clean</span>` : ''}${go}</div>
    </div>`;
  }
  const gb = b => b >= 1e12 ? `${(b / 1e12).toFixed(1)} TB` : b >= 1e9 ? `${b >= 1e11 ? Math.round(b / 1e9) : (b / 1e9).toFixed(1)} GB` : `${Math.round(b / 1e6)} MB`;
  const tiles = () => document.querySelectorAll(source ? '#machinesView .hvital[data-metric]' : '#homeView .hvital[data-metric]');
  const lit = () => tiles().forEach(t => t.classList.toggle('is-open', t.dataset.metric === open));

  function show(metric) {
    if (open === metric) return;
    open = metric; data = null; all = false;
    hist.clear();
    expanded.clear();
    panelElement().replaceChildren(); // while still suspended, so it re-adds the listeners
    suspended = false;
    if (source) { source.mount(el); lastSample = source.stamp(); } else HuntViews.home.render();
    render();
    poll();
  }
  function suspend() {
    generation++; lastSample = undefined;
    suspended = true; hover = false; inflight = null;
    clearTimeout(timer); clearTimeout(keepT);
    events.clear();
    if (!spaceKids) spaceAt = 0; // retry a disk listing interrupted by leave
  }
  function release() {
    el?.remove(); el = data = null;
    hist.clear(); order = []; expanded.clear();
    spaceKids = null; spaceAt = 0;
  }
  function resume() {
    if (!suspended) return;
    suspended = false;
    render(); poll();
  }
  function close() {
    suspend();
    release();
    open = null;
    tiles().forEach(t => t.classList.remove('is-open'));
  }
  const after = ok => {
    if (ok && open && !suspended) { clearTimeout(timer); timer = setTimeout(poll, 400); }
  };
  return {
    get isOpen() { return !!open; },
    refresh() {
      if (!open || !source.visible()) return;
      source.mount(panelElement()); lit();
      if (suspended) { lastSample = source.stamp(); resume(); return; }
      const stamp = source.stamp();
      if (live() && stamp !== lastSample) { lastSample = stamp; poll(); }
    },
    show, close, suspend, release,
    period(p) {
      if (p === period) return;
      period = p; data = null; all = false; order = [];
      try { localStorage.setItem(periodKey, JSON.stringify(p)); } catch {}
      render(); poll();
    },
    settings() { document.getElementById('settingsBtn').click(); document.querySelector('#settingsNav [data-pane=history]')?.click(); },
    toggle: key => { expanded.has(key) ? expanded.delete(key) : expanded.add(key); render(); },
    tile: metric => open === metric ? close() : show(metric),
    all: () => { all = !all; if (source && live()) poll(); else render(); },
    // The slot survives live updates. Remount once on return to Home.
    mount() {
      const slot = document.getElementById('hpanelSlot');
      if (!slot || !open) return;
      if (panelElement().parentNode !== slot) slot.append(el);
      else if (!suspended) return;
      resume();
      lit();
      keep(); // back on Home: recording resumes now, not at the next half-minute poll
    },
    async app(action, pid, name, started) {
      closeAllMenus();
      if (action === 'forceQuit' && !await confirmDialog(`Force quit ${name}?`, 'Unsaved work is lost.', 'Force quit')) return;
      after(await sourceAction('apps', action, { pid, started }));
    },
    async reveal(pid) { closeAllMenus(); await sourceAction('home', 'reveal', { pid }); },
    async kill(pid, force, name, started) {
      closeAllMenus();
      if (!await confirmDialog(`${force ? 'Force quit' : 'Quit'} ${name}?`, `PID ${pid}`, force ? 'Force quit' : 'Quit')) return;
      after(await sourceAction('home', 'kill', { pid, force, started }));
    },
    async killGroup(key, force) {
      closeAllMenus();
      const g = data?.groups.find(x => x.key === key);
      if (!g) return;
      const pids = g.pids;
      if (!await confirmDialog(`${force ? 'Force quit' : 'Quit'} ${g.count > 1 ? `${g.count} ${g.name} processes` : g.name}?`, `PID${pids.length > 1 ? 's' : ''} ${pids.join(', ')}`, force ? 'Force quit' : 'Quit')) return;
      let ok = 0;
      for (const [i, pid] of pids.entries()) if (await sourceAction('home', 'kill', { pid, force, started: g.starts[i] })) ok++;
      showToast(ok === pids.length ? `Stopped ${g.name}` : `Stopped ${ok} of ${pids.length}`, ok === pids.length ? undefined : 'warn');
      after(ok);
    },
    async stopAgent(pid, name, startedAt) {
      closeAllMenus();
      if (!await confirmDialog(`Stop ${name}?`, `PID ${pid}`, 'Stop')) return;
      after(await sourceAction('coding', 'stop', { pid, startedAt }));
    },
  };
}
HuntViews.vitals = vitalsPanel();
