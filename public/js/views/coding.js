// Agents tab. Jump shows the owning terminal. Open here attaches to a multiplexer.
(function () {
  const view = document.getElementById('codingView');
  const svg = (paths, size = 14) => viewIcon(paths, size);
  const ICON = {
    jump: svg('<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>'),
    copy: svg('<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>'),
    code: svg('<polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/>'),
    term: svg('<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>'),
    stop: svg('<rect x="5" y="5" width="14" height="14" rx="2"/>'),
    force: svg('<circle cx="12" cy="12" r="10"/><line x1="15" y1="9" x2="9" y2="15"/><line x1="9" y1="9" x2="15" y2="15"/>'),
  };
  const STATE_ALL = svg('<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/>', 16);
  const FILTERS = [['all', 'All'], ['working', 'Working'], ['needs-you', 'Needs you'], ['idle', 'Idle'], ['worktrees', 'Worktrees']];
  const WT_ICON = svg('<circle cx="6" cy="5" r="2.2"/><circle cx="6" cy="19" r="2.2"/><circle cx="18" cy="7" r="2.2"/><path d="M6 7.2v9.6"/><path d="M18 9.2c0 5-6 3.8-11 7.6"/>', 13);
  let filter = 'all';
  try { filter = localStorage.getItem('hunt:coding-filter') || 'all'; } catch {}

  const data = () => Hunt.sourceData.coding || { agents: [] };
  const RANK = { 'needs-you': 3, working: 2, idle: 1 };
  // needs you first, then working, then most recently changed
  const order = (a, b) => (RANK[b.state?.status] || 0) - (RANK[a.state?.status] || 0) || (b.state?.since || b.startedAt || 0) - (a.state?.since || a.startedAt || 0);
  // Click a header to sort by it, again to flip; State goes back to the default order
  let sort = null;
  try { sort = JSON.parse(localStorage.getItem('hunt:coding-sort')); } catch {}
  const COLS = { name: a => a.name, folder: a => a.cwd || '', ports: a => a.ports[0] ?? Infinity, mem: a => a.memMB, started: a => a.startedAt || 0 };
  const sorter = () => {
    const get = sort && COLS[sort.k];
    if (!get) return order;
    return (a, b) => { const x = get(a), y = get(b); return (typeof x === 'number' ? x - y : String(x).localeCompare(String(y), undefined, { numeric: true })) * sort.dir || order(a, b); };
  };
  const th = (label, k, cls = '', num = false) => {
    const on = k === 'state' ? !sort : sort?.k === k;
    return `<th class="${cls} sortable ${on ? `sorted ${k === 'state' ? 'desc' : sort.dir > 0 ? 'asc' : 'desc'}` : ''}" onclick="HuntViews.coding.sort('${k}', ${num})">${label}</th>`;
  };
  const hit = (q, a) => !q || q.split(/\s+/).every(w => [a.name, a.agent, a.cwd, a.branch, a.pid, whereText(a), a.state?.status, ...a.ports].join(' ').toLowerCase().includes(w));
  const muxLabel = m => Hunt.sourceData.sessions?.muxes?.find(x => x.mux === m)?.label || m;

  function whereText(a) {
    const w = a.where || {};
    if (w.mux) return `${muxLabel(w.mux)} ${w.name}`;
    if (w.app) return w.app;
    if (w.background) return 'background';
    return 'no terminal';
  }
  const attachable = new Set(['tmux', 'herdr', 'zellij', 'screen']);
  const canOpenHere = a => !!a?.where?.id && attachable.has(a.where.mux);
  function canJump(a) {
    const w = a?.where;
    if (w?.mux) return canOpenHere(a) || (w.mux === 'rex' && !!w.id);
    return !!w?.app;
  }

  // Pattern chips (HuntPatterns in js/selection.js)
  const PATTERNS = [
    a => ({ id: `agent:${a.agent}`, label: a.agent, title: `${a.agent} sessions` }),
    a => a.cwd && { id: `cwd:${a.cwd}`, label: a.cwd.split('/').pop(), title: `Agents in ${a.cwd}` },
    a => a.where?.mux && { id: `mux:${a.where.mux}`, label: `in ${muxLabel(a.where.mux)}`, title: `Running in ${muxLabel(a.where.mux)}` },
    a => a.where?.app && { id: `app:${a.where.app}`, label: `in ${a.where.app}`, title: `Running in ${a.where.app}` },
    a => !canJump(a) && !a.where?.background && { id: 'loose', label: 'no terminal', title: 'Not in any terminal: often leftovers' },
  ];

  function rowHTML(a) {
    const menu = [
      canJump(a) && `<button onclick="HuntViews.coding.jump('${a.pid}')">${ICON.jump}Jump to it</button>`,
      canOpenHere(a) && `<button onclick="HuntViews.coding.openHere('${a.pid}')">${ICON.term}Open here</button>`,
      a.cwd && `<button onclick="openEditor(this.dataset.path)" data-path="${esc(a.cwd)}">${ICON.code}Open in ${esc(editorName())}</button>`,
      a.sessionId && `<button onclick="copyText(this.dataset.v, 'Resume command')" data-v="${esc(`cd ${HuntRow.shq(a.cwd)} && claude --resume ${HuntRow.shq(a.sessionId)}`)}">${ICON.copy}Copy resume command</button>`,
      '<div class="actions-divider"></div>',
      `<button class="danger" onclick="HuntViews.coding.stop('${a.pid}', false)">${ICON.stop}Stop</button>`,
      `<button class="danger" onclick="HuntViews.coding.stop('${a.pid}', true)">${ICON.force}Force stop</button>`,
    ].filter(Boolean).join('');
    return `<tr data-key="g:${a.pid}">
      <td class="col-name"><span class="path-cell">${agentHTML(a.agent, a.agent)}${canJump(a)
        ? `<button class="link-btn trunc" onclick="HuntViews.coding.jump('${a.pid}')" title="Jump to it: ${esc(whereText(a))}">${esc(a.name)}</button>`
        : `<span class="trunc" title="${esc(whereText(a))}">${esc(a.name)}</span>`}</span></td>
      <td>${a.state ? agentStateHTML(a.state) : `<span class="code" title="${esc(a.agent)} doesn't report what it's doing">—</span>`}</td>
      <td class="col-path"><span class="path-cell">${a.cwd
        ? pathChip(a.cwd) : '<span class="code">—</span>'}${branchChip(a.branch)}</span></td>
      <td>${a.ports.map(p => `<a href="http://localhost:${p}" target="_blank" class="code port-link">${p}</a>`).join(' ') || '<span class="code">—</span>'}</td>
      <td class="code col-user" title="${a.processes} process${a.processes > 1 ? 'es' : ''} incl. what it started">${formatMem(a.memMB)}</td>
      <td class="col-user">${a.startedAt ? `<span title="${new Date(a.startedAt).toLocaleString()}">${timeAgo(a.startedAt)}</span>` : '—'}</td>
      <td class="actions-cell" style="text-align:right;"><button class="actions-trigger" onclick="event.stopPropagation();toggleActionsMenu('cod-${a.pid}',this)">⋯</button><div class="actions-menu" id="menu-cod-${a.pid}">${menu}</div></td>
    </tr>`;
  }

  // Plan limits (src-tauri/src/sources/limits.rs): per tool its logo and a ring per window, % used inside.
  // Plan, window and reset live in the tooltips so the strip fits beside the filters.
  function limitsHTML() {
    const tools = Hunt.sourceData.limits?.tools || [];
    if (!tools.length) return '';
    const left = ms => { const m = Math.max(0, Math.round(ms / 60000)); return m < 60 ? `${m}m` : m < 2880 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${Math.floor(m / 1440)}d`; };
    const C = 2 * Math.PI * 15;
    const ring = (t, l) => {
      const used = Math.max(0, Math.min(100, l.used)), lvl = used >= 95 ? 'bad' : used >= 80 ? 'warn' : '';
      const tip = `${t.tool}${t.plan ? ` ${t.plan}` : ''} · ${l.label}\n${Math.round(used)}% used${l.resetsAt ? `, resets in ${left(l.resetsAt - Date.now())} (${new Date(l.resetsAt).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' })})` : ''}`;
      return `<div class="pring ${lvl}" title="${esc(tip)}"><svg viewBox="0 0 36 36"><circle cx="18" cy="18" r="15"/><circle cx="18" cy="18" r="15" stroke-dasharray="${(C * used / 100).toFixed(2)} ${C.toFixed(2)}"/></svg><b>${Math.round(used)}<small>%</small></b></div>`;
    };
    return `<div class="plimits">${tools.map(t => {
      const logo = AGENT_ICONS[t.tool];
      const who = `${t.tool}${t.plan ? ` ${t.plan}` : ''}${t.stale ? ' · from its last session, it updates when it runs' : ''}`;
      return `<section class="plimit ${t.stale ? 'stale' : ''}">
        <span class="plimit-logo" title="${esc(who)}" style="color:${logo?.color || 'var(--text)'}">${logo ? `<svg viewBox="0 0 24 24" width="15" height="15" fill="currentColor"><path d="${logo.d}"/></svg>` : esc(t.tool)}</span>
        ${t.error && !t.limits.length ? `<span class="plimit-err" title="${esc(t.error)}">—</span>` : t.limits.map(l => ring(t, l)).join('')}</section>`;
    }).join('')}</div>`;
  }

  // ── Worktrees: what agents (and you) left in git worktrees, and what removing each would lose ──
  const MAX_CACHED_ITEMS = 256; // worktrees plus their listed ignored paths
  let wt = null, wtAt = 0, wtBusy = false, wtFailed = false, wtGeneration = 0;
  const dropWt = () => { wt = null; wtAt = 0; }; // together, or nothing asks for a new list
  async function loadWt(fresh) {
    if (wtBusy || Hunt.tab !== 'coding') return;
    const current = wtGeneration;
    wtBusy = true;
    const r = await sourceAction('coding', 'worktrees', { fresh: !!fresh });
    if (wtGeneration !== current) return;
    wtBusy = false;
    wtAt = Date.now(); // a failed read waits its turn too, or render would ask again at once
    wtFailed = !r;
    if (r) wt = r.worktrees;
    if (filter === 'worktrees') render();
  }
  const wtName = w => w.path.slice(w.path.lastIndexOf('/') + 1);
  const canRemove = w => !['running', 'changes'].includes(w.state) && !w.loose && !w.locked;
  const plural = (n, s) => `${n} ${s}${n === 1 ? '' : 's'}`;
  const WT_STATE = { running: 'Agent in it', changes: 'Changes', merged: 'In main', stale: 'Stale', active: 'Active' };
  function wtWhat(w) {
    if (w.state === 'running') return 'Something is working in it';
    if (w.state === 'changes') return w.keep?.length ? `Ignored files git would delete: ${w.keep.slice(0, 3).join(', ')}${w.keep.length > 3 ? '…' : ''}` : `${plural(w.changes, 'uncommitted change')}`;
    if (w.pr) return `PR merged into ${w.base.replace(/^origin\//, '')}`;
    if (w.ahead == null) return `Can't compare it with ${w.base}`;
    if (!w.ahead) return `Everything in it is in ${w.base}`;
    return `${plural(w.ahead, 'commit')} not in ${w.base}${w.loose ? ', on no branch' : w.branch ? `, kept on ${w.branch}` : ''}`;
  }
  function wtWhy(w) {
    return w.state === 'running' ? 'Something is working in it' : w.state === 'changes' ? (w.keep?.length ? `Move these out first, git would delete them: ${w.keep.join(', ')}` : 'Commit or discard its changes first') : w.locked ? "It's locked"
      : w.loose ? "Its commits aren't on any branch: make one in it first, or they'd be lost" : '';
  }
  function worktreesHTML(q, regions) {
    if (!wt) return wtFailed && !wtBusy ? '<div class="empty-view">Couldn\'t list worktrees. <button class="link-btn" onclick="HuntViews.coding.wtRefresh()">Try again</button></div>' : '<div class="empty-view">Looking for worktrees…</div>';
    const list = wt.filter(w => !q || `${w.path} ${w.branch || ''}`.toLowerCase().includes(q));
    if (!wt.length) return emptyHero({ title: 'No worktrees', text: 'When an agent works in a git worktree, it shows up here with what removing it would lose.', hints: [['Claude Code', 'claude --worktree'], ['git', 'git worktree add']] });
    if (!list.length) return emptyMatch('worktrees');
    const done = list.filter(w => w.state === 'merged' && canRemove(w));
    const repos = [...new Set(list.map(w => w.repo))];
    return `<div class="wt-bar"><span>${plural(list.length, 'worktree')} in ${plural(repos.length, 'repo')}</span>
        <button class="hbtn" onclick="HuntViews.coding.wtRefresh()">Refresh</button>
        ${done.length ? `<button class="hbtn wt-all" onclick="HuntViews.coding.wtRemoveMerged()">Remove ${done.length} already in main</button>` : ''}</div>
      <div class="scroll"><table class="coding-table wt-table"><tbody ${regions.list(repos.flatMap(r => [
        ['repo:' + r, `<tr class="wt-repo"><td colspan="4">${esc(tildify(r))}</td></tr>`],
        ...list.filter(w => w.repo === r).map(w => [w.path, `<tr>
          <td class="wt-name"><b title="${esc(w.path)}">${esc(wtName(w))}</b><span>${esc(w.branch || `detached at ${w.head}`)}</span></td>
          <td><span class="wt-st wt-${w.state}">${WT_STATE[w.state]}</span></td>
          <td class="wt-what">${esc(wtWhat(w))}<span>${w.last ? esc(timeAgo(w.last)) : ''}</span></td>
          <td class="wt-acts">${canRemove(w) ? `<button class="hbtn" data-path="${esc(w.path)}" onclick="HuntViews.coding.wtRemove(this.dataset.path)">Remove</button>` : `<button class="hbtn" disabled title="${esc(wtWhy(w))}">Remove</button>`}</td>
        </tr>`]),
      ]))}></tbody></table></div>`;
  }
  // every removal reviewed first, as in Storage: what goes, what stays, the command
  function reviewWt(plan) {
    if (!plan.length || sheetOpen()) return;
    const ov = document.createElement('div');
    ov.className = 'st-review-ov';
    ov.innerHTML = `<div class="st-review un-review" role="dialog" aria-modal="true" aria-label="Remove worktrees">
      <div class="un-rv-head"><span class="un-ico un-ico-none">${WT_ICON}</span><div><h3>Remove ${plan.length === 1 ? 'this worktree' : plural(plan.length, 'worktree')}</h3><span>The folders go. Branches and commits stay in the repo</span></div><b class="un-rv-total"></b></div>
      <div class="st-plan bin-plan wt-plan"><ul>${plan.map(w => `<li data-path="${esc(w.path)}"><i class="bin-sw wt-sw-${w.state}"></i>
        <span class="bin-rv"><b>${esc(wtName(w))} <em>${esc(w.branch || 'detached')}</em></b><span title="${esc(w.path)}">${esc(tildify(w.path))}</span><span>${esc(wtWhat(w))}</span></span><span></span><span></span></li>`).join('')}</ul></div>
      <p class="st-fine">Runs <code>git worktree remove &lt;folder&gt;</code> for each, without --force. Hunt checked each has no changes and no ignored files that a build doesn't make again; node_modules and build output go with it.</p>
      <div class="st-review-btns"><button class="hbtn" id="wtCancel">Cancel</button><button class="un-danger" id="wtGo">Remove ${plan.length === 1 ? 'it' : plan.length}</button></div>
    </div>`;
    document.body.appendChild(ov);
    requestAnimationFrame(() => ov.classList.add('in'));
    const $ = s => ov.querySelector(s);
    const close = () => { if (ov.dataset.running) return; ov.classList.remove('in'); setTimeout(() => ov.remove(), 200); document.removeEventListener('keydown', key); };
    const key = e => { if (e.key === 'Escape') close(); };
    document.addEventListener('keydown', key);
    ov.addEventListener('click', e => { if (e.target === ov) close(); });
    $('#wtCancel').onclick = close;
    $('#wtGo').onclick = async () => {
      ov.dataset.running = '1';
      $('.st-review-btns').innerHTML = '<span class="st-running">Removing…</span>';
      let failed = 0;
      for (const w of plan) {
        const li = ov.querySelector(`li[data-path="${CSS.escape(w.path)}"]`);
        if (await sourceAction('coding', 'worktreeRemove', { path: w.path })) li?.classList.add('done'); else { li?.classList.add('failed'); failed++; }
      }
      delete ov.dataset.running;
      $('.un-rv-head h3').textContent = failed ? `${plan.length - failed} removed` : 'Removed';
      $('.st-review-btns').innerHTML = `${failed ? `<span class="st-fail">${failed} stayed</span>` : ''}<button class="st-go" id="wtDone">Done</button>`;
      $('#wtDone').onclick = close; $('#wtDone').focus();
      wtGeneration++;
      dropWt();
      wtBusy = false;
      loadWt(true);
    };
    $('#wtGo').focus();
  }

  function render() {
    if (Hunt.tab !== 'coding') return;
    const d = data();
    const q = searchInput.value.trim().toLowerCase();
    const count = k => d.agents.filter(a => a.state?.status === k).length;
    document.getElementById('viewStats').html = `
      <div class="stat"><span class="stat-value">${d.agents.length}</span><span class="stat-label">agents</span></div>
      ${count('working') ? `<div class="stat"><span class="status-dot working"></span><span class="stat-value">${count('working')}</span><span class="stat-label">working</span></div>` : ''}
      ${count('needs-you') ? `<div class="stat"><span class="status-dot warn"></span><span class="stat-value">${count('needs-you')}</span><span class="stat-label">need you</span></div>` : ''}`;
    const f = FILTERS.some(([k]) => k === filter) ? filter : 'all';
    if (f === 'worktrees' && !wtBusy && Date.now() - wtAt > 30_000) loadWt();
    const base = d.agents.filter(a => f === 'all' || a.state?.status === f);
    const patterns = HuntPatterns.find('coding', base, a => `g:${a.pid}`, PATTERNS);
    const list = HuntPatterns.filter('coding', base.filter(a => hit(q, a)), a => `g:${a.pid}`).sort(sorter());
    setViewResult(list.length, base.length);
    const regions = Live.regions();
    regions.render(view, `
      <div class="subbar">
        <div class="subtabs" role="tablist">${FILTERS.map(([k, label], i) => `<button role="tab" aria-selected="${k === f}" aria-label="${label}" title="${label}${k === 'all' ? ` \u00B7 ${d.agents.length}` : k === 'worktrees' ? (wt ? ` \u00B7 ${wt.length}` : '') : ` \u00B7 ${count(k)}`}  \u2325${i + 1}" onclick="HuntViews.coding.setFilter('${k}')">${k === 'all' ? STATE_ALL : k === 'worktrees' ? WT_ICON : STATE_ICON[k]}<span class="tab-label">${label}</span></button>`).join('')}</div>
        ${patterns.length ? `<div class="patterns">${HuntPatterns.html('coding', patterns)}</div>` : ''}
        ${limitsHTML()}
      </div>
      ${f === 'worktrees' ? worktreesHTML(q, regions) : list.length ? `<div class="scroll"><table class="coding-table">
        <thead><tr>${th('Agent', 'name')}${th('State', 'state')}${th('Folder', 'folder')}${th('Ports', 'ports', '', true)}${th('Memory', 'mem', 'col-user', true)}${th('Started', 'started', 'col-user', true)}<th></th></tr></thead>
        <tbody ${regions.list(list.map(a => [a.pid, rowHTML(a)]))}></tbody>
      </table></div>` : !Hunt.sourceData.coding ? '<div class="empty-view">Looking for agents…</div>' : q ? emptyMatch('agents') : f !== 'all' ? emptyMatch('agents', 'Show all', "HuntViews.coding.setFilter('all')")
        : emptyHero({ title: 'No coding agents running', text: 'Start one in any terminal and it shows up here with its folder, branch, ports and whether it needs you.', hints: [['Claude Code', 'claude'], ['Codex', 'codex'], ['Gemini', 'gemini']] })}`);
  }

  const byPid = pid => data().agents.find(a => a.pid === pid);

  function jump(pid) {
    closeAllMenus();
    const a = byPid(pid);
    if (!a) return;
    sourceAction('coding', 'focus', { pid }).then(r => { window.rexHint?.(r); if (r?.here) openHere(pid); });
  }
  // a multiplexer pane, opened in Hunt's own terminal
  function openHere(pid) {
    closeAllMenus();
    const w = byPid(String(pid))?.where;
    if (w?.mux) openSession({ mux: w.mux, id: w.id, target: w.target }, `${muxLabel(w.mux)} · ${w.name}`);
  }

  async function stopMany(list, force) {
    const what = list.length === 1 ? `${list[0].agent} "${list[0].name}"` : `${list.length} agents`;
    const busy = list.filter(a => a.state?.status === 'working').length;
    if (!await confirmDialog(`${force ? 'Force stop' : 'Stop'} ${what}?`, (busy ? `${busy} of them ${busy > 1 ? 'are' : 'is'} working right now. ` : '') + 'Claude Code sessions can be resumed later with claude --resume.', force ? 'Force stop' : 'Stop')) return false;
    let n = 0;
    for (const a of list) if (await sourceAction('coding', 'stop', { pid: a.pid, force, startedAt: a.startedAt })) n++;
    showToast(`Stopped ${n} agent${n === 1 ? '' : 's'}`);
    return true;
  }

  HuntViews.coding = {
    render, jump, openHere,
    leave() {
      wtGeneration++;
      if (wtBusy || (wt && wt.reduce((n, w) => n + 1 + (w.keep?.length || 0), 0) > MAX_CACHED_ITEMS)) dropWt();
      wtBusy = false;
    },
    canOpenHere: pid => canOpenHere(byPid(String(pid))),
    canJump: pid => { const a = byPid(String(pid)) || byPid(+pid); return !!a && canJump(a); },
    sort(k, num) {
      sort = k === 'state' ? null : { k, dir: sort?.k === k ? -sort.dir : num ? -1 : 1 };
      try { localStorage.setItem('hunt:coding-sort', JSON.stringify(sort)); } catch {}
      render();
    },
    setFilter(k) { filter = k; try { localStorage.setItem('hunt:coding-filter', k); } catch {} render(); },
    wtRefresh: () => loadWt(true),
    wtRemove(path) { const w = wt?.find(x => x.path === path); if (w) reviewWt([w]); },
    wtRemoveMerged() { reviewWt((wt || []).filter(w => w.state === 'merged' && canRemove(w))); },
    stop(pid, force) { closeAllMenus(); const a = byPid(pid); if (a) stopMany([a], force); },
    // selection (js/selection.js)
    pick(key) {
      const a = byPid(key.slice(2));
      return a && { kind: 'agent', name: `${a.agent} ${a.name}`, ref: a.where?.mux === 'tmux' ? a.where.id : '', mux: a.where?.mux, cwd: a.cwd, raw: a, facts: {
        agent: a.agent, pid: a.pid, state: a.state ? `${a.state.status}${a.state.since ? ' since ' + timeAgo(a.state.since) : ''}` : 'unknown',
        folder: a.cwd, 'git branch': a.branch, where: whereText(a), ports: a.ports.join(', '),
        memory: formatMem(a.memMB), processes: a.processes, started: a.startedAt ? timeAgo(a.startedAt) : '', 'claude session id': a.sessionId,
      } };
    },
    bulk(items) {
      return [{ label: `Stop ${items.length}`, danger: true, run: () => stopMany(items.map(i => i.raw), false) }];
    },
  };
})();
