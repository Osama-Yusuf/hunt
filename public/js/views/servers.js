// Dashboard globals: $, Hunt, HuntPatterns, Live, agentNames, checkNotifications,
// chipsHTML, collapsedGroups, contextLine, countEl, cpuClass, currentSettings, editorName,
// emptyHero, emptyMatch, emptyStateEl, esc, formatMem, groupBy, groupingDepth, isAnyMenuOpen,
// killPids, lastInfo, notifiedPorts, notify, notifyReady, pathChip, processCell,
// refreshExport, refreshPortsView, resultInfo, runtimeDefs, runtimeFilter, runtimeIconHTML,
// runtimePills, saveView, searchInput, sortColumn, sortDirection, tableBody, tildify, timeAgo,
// usageBarWidth.
// The dashboard shares the port snapshot and wires the toolbar controls.
let allPorts = [], portsLoaded = false;
const GROUP_MODES = ['none', 'project', 'session'];

(function () {
  Hunt.portCount = () => portsLoaded ? allPorts.length : undefined;
  let healthMap = {};

  // ── Filter & sort ────────────────────────────────────────────────
  const NUMERIC_COLUMNS = new Set(['port', 'pid', 'cpu', 'memMB', 'startedAt']);

  // Pattern chips (HuntPatterns in js/selection.js): one folder's servers, one agent's,
  // orphans, idle ones, everything in one tmux session
  const SERVER_PATTERNS = [
    p => hasProject(p) && { id: `dir:${p.scriptPath}`, label: p.scriptPath.replace(/\/$/, '').split('/').pop(), title: `Servers from ${tildify(p.scriptPath)}` },
    p => p.launcher?.name && { id: `by:${p.launcher.name}`, label: p.launcher.name, title: `Started by ${p.launcher.name}` },
    p => p.tmux?.target && { id: `tmux:${p.tmux.target.split(':')[0]}`, label: `tmux ${p.tmux.target.split(':')[0]}`, title: `In tmux session ${p.tmux.target.split(':')[0]}` },
    p => p.orphan && { id: 'orphan', label: 'orphaned', title: 'Servers whose terminal or agent session is gone' },
    p => p.idle && { id: 'idle', label: 'idle', title: 'Servers with no CPU activity' },
  ];
  let patternSig = '';
  function renderServerPatterns() {
    const found = HuntPatterns.find('servers', allPorts, rowKey, SERVER_PATTERNS);
    const html = HuntPatterns.html('servers', found);
    if (html === patternSig) return;
    patternSig = html;
    $('serverPatterns').querySelector('.patterns').innerHTML = html;
  }

  function getFilteredAndSortedPorts() {
    const term = searchInput.value.toLowerCase();
    const rtFilter = runtimeFilter.value;

    let filtered = allPorts.filter(p => {
      const matchesSearch = !term ||
        String(p.port || '').includes(term) ||
        String(p.pid || '').toLowerCase().includes(term) ||
        String(p.user || '').toLowerCase().includes(term) ||
        String(p.command || '').toLowerCase().includes(term) ||
        String(p.runtimeName || '').toLowerCase().includes(term) ||
        String(p.scriptPath || '').toLowerCase().includes(term) ||
        [p.appName, p.procName, p.branch, p.launcher?.name, p.tmux && 'tmux ' + p.tmux.target].some(v => String(v || '').toLowerCase().includes(term)) ||
        (term === 'orphan' && p.orphan) || (term === 'idle' && p.idle);

      const matchesRuntime = rtFilter === 'all' || p.runtime === rtFilter;
      return matchesSearch && matchesRuntime;
    });
    filtered = HuntPatterns.filter('servers', filtered, rowKey);

    // Favorites first, then sort
    filtered.sort((a, b) => {
      if (a.favorite && !b.favorite) return -1;
      if (!a.favorite && b.favorite) return 1;

      let aVal = a[sortColumn];
      let bVal = b[sortColumn];
      if (NUMERIC_COLUMNS.has(sortColumn)) {
        aVal = parseFloat(aVal) || 0;
        bVal = parseFloat(bVal) || 0;
        return sortDirection === 'asc' ? aVal - bVal : bVal - aVal;
      }
      aVal = String(aVal || '').toLowerCase();
      bVal = String(bVal || '').toLowerCase();
      if (aVal < bVal) return sortDirection === 'asc' ? -1 : 1;
      if (aVal > bVal) return sortDirection === 'asc' ? 1 : -1;
      return 0;
    });

    return filtered;
  }

  let lastFiltersKey = '';
  const filterOptions = new Map();
  function updateFilters() {
    const runtimes = new Map();
    allPorts.forEach(p => runtimes.set(p.runtime, (runtimes.get(p.runtime) || 0) + 1));
    const label = rt => `${runtimeDefs[rt]?.name || rt} (${runtimes.get(rt)})`;
    const key = [...runtimes.keys()].sort().join(',');
    // counts change in place, so an open menu stays open
    if (key === lastFiltersKey) {
      for (const [rt, opt] of filterOptions) if (opt.textContent !== label(rt)) opt.textContent = label(rt);
      return;
    }
    lastFiltersKey = key;

    const cur = runtimeFilter.value;
    runtimeFilter.innerHTML = '<option value="all">All Runtimes</option>';
    filterOptions.clear();
    [...runtimes.keys()].sort().forEach(rt => {
      const opt = document.createElement('option');
      opt.value = rt;
      opt.textContent = label(rt);
      filterOptions.set(rt, opt);
      runtimeFilter.appendChild(opt);
    });
    if (cur !== 'all' && runtimes.has(cur)) runtimeFilter.value = cur;
  }

  let lastPillsKey = '';
  // Same folder, different (unrelated) processes -> probably a second dev server by mistake.
  // Two started from Hunt are two commands of one project, like a Procfile's web and api
  function markDuplicates() {
    const byPath = {};
    allPorts.forEach(p => { p.dupOf = []; if (hasProject(p)) (byPath[p.scriptPath] ||= []).push(p); });
    // parent/child (cluster master + worker) is one server, not a duplicate
    const related = (a, b) => a.pid === b.pid || a.ppid === b.pid || b.ppid === a.pid;
    Object.values(byPath).forEach(list => list.forEach(a => {
      a.dupOf = list.filter(b => !related(a, b) && !(a.run && b.run)).map(b => ({ port: b.port, pid: b.pid }));
    }));
  }

  const announcedDups = new Set();
  function announceDuplicates() {
    const now = new Set();
    allPorts.forEach(p => {
      if (!p.dupOf.length) return;
      now.add(p.scriptPath);
      if (notifyReady && !announcedDups.has(p.scriptPath)) {
        const ports = [p.port, ...p.dupOf.map(d => d.port)].sort((a, b) => a - b).map(x => ':' + x).join(', ');
        if (currentSettings.notifications) notify('Duplicate dev server', `${p.scriptPath.split('/').slice(-2).join('/')} is running on ${ports}`);
      }
    });
    announcedDups.clear(); now.forEach(k => announcedDups.add(k));
  }

  function updateIdle() {
    const idle = allPorts.filter(p => p.idle);
    const btn = $('idleBtn');
    btn.style.display = idle.length ? '' : 'none';
    Live.text(btn, `${idle.length} idle`);
  }

  function updateOrphans() {
    const orphans = allPorts.filter(p => p.orphan);
    const btn = $('orphanBtn');
    btn.style.display = orphans.length ? '' : 'none';
    Live.text(btn, `${orphans.length} orphaned`);
  }

  function updateRuntimePills() {
    const counts = {};
    allPorts.forEach(p => { counts[p.runtime] = (counts[p.runtime] || 0) + 1; });
    const key = Object.entries(counts).sort((a, b) => b[1] - a[1]).map(([r, c]) => `${r}:${c}`).join(',');
    if (key === lastPillsKey) return; // no change
    lastPillsKey = key;
    runtimePills.innerHTML = '';
    Object.entries(counts).sort((a, b) => b[1] - a[1]).slice(0, 2).forEach(([rt, count]) => {
      const color = runtimeDefs[rt]?.color || '#6b7280';
      const name = runtimeDefs[rt]?.name || rt;
      const pill = document.createElement('span');
      pill.className = 'runtime-pill';
      pill.style.cssText = `background:${color}18;color:${color};border:1px solid ${color}40;`;
      pill.title = `${count} ${name}`;
      pill.innerHTML = `${runtimeIconHTML(rt, color, runtimeDefs[rt]?.icon, 12)}<span class="pill-count">${count}</span>`;
      runtimePills.appendChild(pill);
    });
    const rest = Object.entries(counts).sort((x, y) => y[1] - x[1]).slice(2);
    if (rest.length) {
      const more = document.createElement('span');
      more.className = 'runtime-pill runtime-more';
      more.textContent = `+${rest.length}`;
      more.title = rest.map(([rt, c]) => `${c} ${runtimeDefs[rt]?.name || rt}`).join('\n');
      runtimePills.appendChild(more);
    }
  }

  // ── Render (reconciliation — only patch what changed) ─────────────

  function rowKey(p) { return `${p.pid}:${p.port}`; }

  // CPU and memory are placeholders here; renderPortRow writes the real values into the .usage-cell tds
  function rowHTML(p) {
    const health = healthMap[p.port] || 'checking';
    const uid = `${p.pid}-${p.port}`;
    return `
        <td><button class="fav-btn ${p.favorite ? 'is-fav' : ''}" onclick="toggleFavorite(${p.port}, ${p.favorite})" title="${p.favorite ? 'Unpin' : 'Pin to top'}">${p.favorite ? '\u2605' : '\u2606'}</button></td>
        <td><span class="health-dot ${health}" data-port="${p.port}" title="${health}"></span>${p.port
            ? `<a href="http://localhost:${p.port}" target="_blank" class="code port-link" title="Open in browser">${p.port}</a>`
            : '<span class="code">&mdash;</span>'
          }</td>
        <td><span class="pid-copy" onclick="navigator.clipboard.writeText('${p.pid}');showToast('PID ${p.pid} copied')" title="Click to copy PID">${p.pid}</span></td>
        <td class="col-user">${p.startedAt
            ? `<span class="trunc started" title="${new Date(p.startedAt).toLocaleString()}">${timeAgo(p.startedAt)}</span>`
            : '<span class="code">\u2014</span>'}</td>
        <td class="col-cmd">${processCell(p)}</td>
        <td class="col-path"><span class="path-cell">${hasProject(p)
            ? pathChip(p.scriptPath, 'oncontextmenu="event.preventDefault();openTerminal(this.dataset.path)"', 'Click to copy \u00B7 Right-click to open terminal')
            : `<span class="app-name trunc" title="No project directory${p.appName ? ', owned by ' + esc(p.appName) : ''}">${esc(p.appName || '\u2014')}</span>`
          }${chipsHTML(p)}</span></td>
        <td class="usage-cell">0.0%</td>
        <td class="usage-cell">
          <span class="usage-bar"></span>0 MB
        </td>
        <td class="actions-cell" style="text-align:right;">
          <button class="actions-trigger" onclick="event.stopPropagation();toggleActionsMenu('${uid}',this)">
            \u22EF
          </button>
          <div class="actions-menu" id="menu-${uid}">
            ${hasProject(p) ? `<button onclick="openEditor(this.dataset.path)" data-path="${esc(p.scriptPath)}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>
              Open in ${esc(editorName())}
            </button>` : ''}
            ${p.github && p.branch ? `<button onclick="window.open(this.dataset.url)" data-url="${esc(p.github + '/tree/' + p.branch.split('/').map(encodeURIComponent).join('/'))}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><line x1="6" y1="3" x2="6" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/></svg>
              Open branch on GitHub
            </button>` : ''}
            ${p.tmux ? `<button onclick="attachTmux(this.dataset.session, this.dataset.target)" data-session="${esc(p.tmux.session)}" data-target="${esc(p.tmux.target)}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="4" width="18" height="16" rx="2"/><line x1="12" y1="4" x2="12" y2="20"/><line x1="12" y1="12" x2="21" y2="12"/></svg>
              Open tmux pane
            </button>` : ''}
            <button onclick="${p.run ? `HuntRuns.log(${js(p.run)})` : `openLogs('${p.pid}', ${p.port})`}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><line x1="8" y1="6" x2="21" y2="6"/><line x1="8" y1="12" x2="21" y2="12"/><line x1="8" y1="18" x2="21" y2="18"/><line x1="3" y1="6" x2="3.01" y2="6"/><line x1="3" y1="12" x2="3.01" y2="12"/><line x1="3" y1="18" x2="3.01" y2="18"/></svg>
              View logs
            </button>
            <div class="actions-divider"></div>
            <button onclick="copyText('http://localhost:${p.port}', 'URL')">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>
              Copy URL
            </button>
            <button onclick="openPhone(${p.port}, '${p.pid}')">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="6" y="2" width="12" height="20" rx="2.5"/><line x1="11" y1="18" x2="13" y2="18"/></svg>
              Open on your phone
            </button>
            <button onclick="copyText(this.dataset.ctx, 'Context')" data-ctx="${esc(contextLine(p))}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>
              Copy context for agent
            </button>
            <button onclick="${p.run ? `HuntRuns.again(${js(p.run)},'restart')` : `restartProcess('${p.pid}', ${p.startedAt ?? 'null'})`}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polyline points="23 4 23 10 17 10"/><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"/></svg>
              ${p.run ? 'Restart' : 'Restart (SIGHUP)'}
            </button>
            <div class="actions-divider"></div>
            <button class="danger" onclick="${p.run ? `HuntRuns.stop(${js(p.run)})` : `killProcess('${p.pid}', ${p.startedAt ?? 'null'})`}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><line x1="15" y1="9" x2="9" y2="15"/><line x1="9" y1="9" x2="15" y2="15"/></svg>
              ${p.run ? 'Stop server' : 'Kill process'}
            </button>
          </div>
        </td>`;
  }

  function hasProject(p) { return !!p.scriptPath && p.scriptPath !== '/'; }

  function renderPortRow(tr, p) {
    // Only inputs to the controls, labels and chips can invalidate the row shell.
    const signature = JSON.stringify([p.favorite, p.command, p.procName, p.user, p.exePath, p.appName,
      p.runtime, p.runtimeName, p.runtimeIcon, p.runtimeColor, p.version, p.scriptPath, p.branch,
      p.github, p.launcher, p.tmux, p.orphan, p.run, p.dupOf, p.startedAt, p.idle,
      p.idle && [p.lastActive, timeAgo(p.lastActive)], editorName(),
      p.launcher?.kind === 'agent' && agentNames(a => a.pid == p.launcher.pid)[0]]);
    if (tr._signature !== signature) {
      tr.html = rowHTML(p);
      tr._signature = signature;
    }
    tr.classList.toggle('is-favorite', !!p.favorite);
    const health = healthMap[p.port] || 'checking';
    const dot = tr.querySelector('.health-dot');
    Live.attr(dot, 'class', 'health-dot ' + health);
    Live.attr(dot, 'title', health);
    if (p.startedAt) Live.text(tr.querySelector('.started'), timeAgo(p.startedAt));
    const [cpuCell, memCell] = tr.querySelectorAll('.usage-cell');
    const cpu = p.cpu || 0, mb = p.memMB || 0, mem = formatMem(mb);
    Live.attr(cpuCell, 'class', 'usage-cell ' + cpuClass(cpu));
    Live.attr(cpuCell, 'title', `CPU: ${cpu}%`);
    Live.text(cpuCell, cpu.toFixed(1) + '%');
    Live.attr(memCell, 'title', 'Memory: ' + mem);
    const bar = memCell.firstElementChild;
    bar.classList.toggle('hot', mb > 2048);
    const width = usageBarWidth(mb);
    if (bar.style.width !== width) bar.style.width = width;
    if (memCell.lastChild.data !== mem) memCell.lastChild.data = mem;
  }

  function groupKeyFor(p) {
    if (groupBy === 'session') return sessionKey(p);
    return hasProject(p) ? getGroupKey(p.scriptPath, groupingDepth) : (p.appName || 'Unknown');
  }

  // One group per agent process: everything a single Claude/Codex session spawned
  function sessionKey(p) {
    const l = p.launcher;
    if (p.run) return 'Started from Hunt';
    if (l?.kind === 'agent') {
      const where = l.cwd ? l.cwd.split('/').slice(-2).join('/') : '';
      return `${l.name}${where ? ' \u00B7 ' + where : ''} \u00B7 pid ${l.pid}`;
    }
    if (l?.kind === 'app') return `Started from ${l.name}`;
    if (p.tmux) return `tmux \u00B7 ${p.tmux.session}`;
    return p.orphan ? 'Orphaned (session gone)' : 'No agent';
  }

  function getGroupKey(scriptPath, depth) {
    if (!scriptPath || scriptPath === '/') return 'Unknown';
    const parts = scriptPath.replace(/\/$/, '').split('/');
    if (parts.length > depth) {
      return parts.slice(0, parts.length - depth).join('/');
    }
    return scriptPath;
  }

  let portLayout = '';

  function renderTable() {
    if (Hunt.tab !== 'servers' || !portsLoaded) return;
    Live.text(countEl, allPorts.length);
    updateTransient();
    updateFilters();
    updateRuntimePills();
    updateOrphans();
    updateIdle();
    queueMicrotask(refreshExport);
    renderServerPatterns();
    window.HuntRuns?.render();
    const filtered = getFilteredAndSortedPorts();

    const filtering = searchInput.value || runtimeFilter.value !== 'all' || HuntPatterns.on('servers');
    const killBtn = $('killFilteredBtn');
    killBtn.style.display = filtering && filtered.length ? '' : 'none';
    Live.text(killBtn, `\u2715 Kill ${filtered.length} matching`);

    Live.text(resultInfo, filtered.length !== allPorts.length ? `Showing ${filtered.length} of ${allPorts.length}` : '');

    if (filtered.length === 0) {
      emptyStateEl.style.display = 'block';
      emptyStateEl.html = (searchInput.value || runtimeFilter.value !== 'all') ? emptyMatch('processes')
        : emptyHero({ tab: 'servers', title: 'Nothing listening yet', text: 'Start a dev server and it shows up here within 2 seconds, with its project, runtime and port.',
          hints: [['Node', 'npm run dev'], ['Python', 'python3 -m http.server'], ['Rust', 'cargo run']], act: ['Start a server', 'HuntRuns.open()'] });
      if (tableBody.children.length > 0) {
        tableBody.innerHTML = '';
        portLayout = '';
      }
      return;
    }

    emptyStateEl.style.display = 'none';

    const groups = new Map();
    for (const p of filtered) {
      const group = groupBy === 'none' ? '' : groupKeyFor(p);
      if (!groups.has(group)) groups.set(group, []);
      groups.get(group).push(p);
    }
    // a process listening on two ports has two rows but uses its CPU and memory once
    const total = (ports, col) => [...new Map(ports.map(p => [p.pid, p[col] || 0])).values()].reduce((sum, v) => sum + v, 0);
    const grouped = [...groups].map(([name, ports]) => ({
      name, ports, cpu: total(ports, 'cpu'), memMB: total(ports, 'memMB'),
    }));
    const metricSort = sortColumn === 'cpu' || sortColumn === 'memMB';
    grouped.sort((a, b) => metricSort ? (sortDirection === 'asc' ? 1 : -1) * (a[sortColumn] - b[sortColumn]) : a.name.localeCompare(b.name));
    const entries = [];
    for (const group of grouped) {
      if (groupBy !== 'none') entries.push(['gap:' + group.name, group], ['g:' + group.name, group]);
      for (const p of group.ports) {
        const rankGroup = JSON.stringify([group.name, !!p.favorite, metricSort ? null : p[sortColumn]]);
        entries.push([rowKey(p), p, rankGroup]);
      }
    }
    // Follow live rankings except while the pointer is over a row.
    const layout = JSON.stringify([sortColumn, sortDirection, groupBy]);
    const holdOrder = layout === portLayout && tableBody.matches(':hover');
    portLayout = layout;

    Live.reconcile(tableBody, entries, (tr, item, key) => {
      if (key.startsWith('gap:')) return tr || Live.markup(null, '<tr class="group-gap"><td colspan="9"></td></tr>');
      if (key.startsWith('g:')) {
        const { name, ports, cpu, memMB } = item;
        if (!tr) tr = Live.markup(null, `<tr data-key="${esc(key)}" class="group-row"><td colspan="9">
            <div class="group-header ${collapsedGroups.has(name) ? 'collapsed' : ''}" onclick="toggleGroup(this)">
              <span class="group-chevron">▼</span><span class="group-name trunc" title="${esc(name)}">${esc(name.startsWith('/') ? tildify(name) : name)}</span>
              <span class="group-count">${ports.length}</span><span class="group-usage">${cpu.toFixed(1)}% CPU · ${formatMem(memMB)}</span>
              <button class="group-kill" onclick="event.stopPropagation();killGroup(this)" title="Kill all ${ports.length} in this group">✕</button>
            </div></td></tr>`);
        tr.firstElementChild.firstElementChild.classList.toggle('collapsed', collapsedGroups.has(name));
        Live.text(tr.querySelector('.group-count'), ports.length);
        Live.text(tr.querySelector('.group-usage'), `${cpu.toFixed(1)}% CPU · ${formatMem(memMB)}`);
        Live.attr(tr.querySelector('.group-kill'), 'title', `Kill all ${ports.length} in this group`);
        return tr;
      }
      if (!tr) { tr = document.createElement('tr'); tr.dataset.key = key; }
      const display = groupBy !== 'none' && collapsedGroups.has(groupKeyFor(item)) ? 'none' : '';
      if (tr.style.display !== display) tr.style.display = display;
      renderPortRow(tr, item);
      return tr;
    }, holdOrder);
  }

  function toggleGroup(headerEl) {
    const tr = headerEl.closest('tr');
    const group = tr.dataset.key.slice(2);
    const collapsed = headerEl.classList.toggle('collapsed');
    if (collapsed) collapsedGroups.add(group); else collapsedGroups.delete(group);
    saveView();
    let next = tr.nextElementSibling;
    while (next && !next.classList.contains('group-gap') && !next.querySelector('.group-header')) {
      next.style.display = collapsed ? 'none' : '';
      next = next.nextElementSibling;
    }
  }

  // ── Short-lived listeners ────────────────────────────────────────
  // The server hides listeners that didn't survive 2 scans and reports them here.
  let transientLog = [];

  function updateTransient() {
    const btn = $('transientBtn');
    const recent = transientLog;
    btn.style.display = recent.length ? '' : 'none';
    Live.text(btn, `${recent.length} short-lived`);
    const lines = recent.slice(0, 12).map(t =>
      `:${t.port}  ${t.procName || t.command}  pid ${t.pid}${t.launcher ? '  via ' + t.launcher.name : ''}  ${timeAgo(t.at)}`);
    btn.dataset.tip = `Listeners that lived under a few seconds (last 10 min), hidden from the table:\n${lines.join('\n')}`
      + (recent.length > 12 ? `\n+${recent.length - 12} more` : '');
  }

  // ── Load ports ───────────────────────────────────────────────────
  function handlePortsData(data, fromWS) {
    if (Hunt.tab === 'servers' && isAnyMenuOpen()) return;

    allPorts = data.ports || [];
    portsLoaded = true;
    healthMap = Object.fromEntries(allPorts.map(p => [p.port, p.health]));
    transientLog = data.transient || [];
    Hunt.runs = data.runs || []; // js/views/runs.js
    markDuplicates();
    announceDuplicates();

    // Only check notifications on WebSocket updates (not initial HTTP load)
    if (fromWS) checkNotifications(data.hidden);

    if (Hunt.tab === 'servers') refreshPortsView();
  }

  async function loadPorts(force) {
    try {
      const res = await fetch('/api/ports');
      const data = await res.json();
      handlePortsData(data, false);
      // After first successful load, seed the notified set and enable notifications
      if (!notifyReady) {
        notifiedPorts = new Set(allPorts.map(p => p.port));
        allPorts.forEach(p => { lastInfo[p.port] = p; });
        notifyReady = true;
      }
    } catch (err) {
      console.error('Failed to load ports', err);
    }
  }

  // ── Group by (Servers): sub-tabs like Containers', ⌥1–3 (js/keys.js) ──
  function setGroupBy(mode, render = true) {
    groupBy = mode;
    $('groupTabs').querySelectorAll('[data-g]').forEach(b => b.setAttribute('aria-selected', b.dataset.g === mode));
    tableBody.closest('.scroll').classList.toggle('grouped', mode !== 'none');
    saveView();
    portLayout = '';
    if (render) renderTable();
  }
  // Selection (js/selection.js) asks each tab what a row is and what it can do to many
  HuntViews.servers = {
    render: renderTable,
    release() {
      if (portsLoaded) tableBody.replaceChildren();
      runtimePills.replaceChildren();
      $('serverPatterns').querySelector('.patterns').replaceChildren();
      patternSig = lastPillsKey = '';
      emptyStateEl.replaceChildren();
      portLayout = '';
    },
    pick(key) {
      const p = allPorts.find(x => rowKey(x) === key);
      return p && { kind: 'server', name: `:${p.port} ${p.procName || p.runtimeName}`, ref: String(p.pid), cwd: hasProject(p) ? p.scriptPath : '', raw: p, facts: {
        port: p.port, pid: p.pid, command: p.command, runtime: `${p.runtimeName}${p.version ? ' ' + p.version : ''}`, folder: p.scriptPath,
        'git branch': p.branch, cpu: `${(p.cpu || 0).toFixed(1)}%`, memory: formatMem(p.memMB || 0), started: p.startedAt ? timeAgo(p.startedAt) : '',
        health: healthMap[p.port], idle: p.idle ? 'yes, no CPU activity' : '', orphan: p.orphan ? 'yes, its parent process exited' : '',
        'started by': p.launcher?.name, 'tmux pane': p.tmux?.target, 'also running from this folder': p.dupOf?.map(d => ':' + d.port).join(' '),
      } };
    },
    bulk(items) {
      const pids = [...new Set(items.map(i => i.raw.pid))];
      return [{ label: `Kill ${pids.length}`, danger: true, run: () => killPids(items.map(i => i.raw), `Kill ${pids.length} process${pids.length > 1 ? 'es' : ''}?`) }];
    },
  };

  Object.assign(window, { getFilteredAndSortedPorts, groupKeyFor, setGroupBy, toggleGroup, renderTable, handlePortsData, loadPorts });
})();
