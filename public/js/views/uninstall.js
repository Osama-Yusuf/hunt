// Storage → Apps (sources/uninstall.rs): every installed app with its size, when it was last
// opened and what it left in ~/Library. Uninstall shows each path first; the app and the
// leftovers you keep picked go to the Trash, so Put Back undoes it.
(function () {
  let list = null, loading = false, err = '', sandbox = true, el = null;
  let visit = 0, listedAt = 0;
  const CACHE_MS = 5 * 60_000, MAX_CACHED_ITEMS = 1024; // apps plus their leftovers
  let sort = 'size';
  try { sort = localStorage.getItem('hunt:uninstall-sort') || 'size'; } catch {}
  const DAY = 864e5;
  const tilde = p => window.tildify ? tildify(p) : p;
  const leftSize = a => a.left.filter(l => l.sure).reduce((s, l) => s + l.size, 0);
  // caches, logs and window state: the only thing taken from an app that stays, unless you pick more
  const cache = l => l.sure && l.kind === 'cache';
  const cacheSize = a => a.left.filter(cache).reduce((s, l) => s + l.size, 0);
  const KIND = {
    cache: ['Rebuilds itself', 'Caches and logs: the app makes them again'],
    settings: ['Settings and sign-ins', 'Preferences, cookies and open windows: it starts like new and you sign in again'],
    data: ['Its data', 'What it made or keeps for you: documents, recordings, keys, databases, profiles. It may exist nowhere else'],
  };
  const svg = (paths, size = 14) => viewIcon(paths, size);
  const I = {
    trash: svg('<polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6m5 0V4a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v2"/>'),
    app: svg('<rect x="3" y="3" width="18" height="18" rx="5"/><path d="M8 12h8M12 8v8"/>', 22),
    check: svg('<polyline points="20 6 9 17 4 12"/>', 12),
    broom: svg('<path d="M14 4l6 6M4 20l7-7m-2-2l4 4-3 5-6-6 5-3z"/>'),
    lock: svg('<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>', 12),
  };
  const SORTS = [['size', 'Size', (a, b) => b.size + leftSize(b) - a.size - leftSize(a)], ['left', 'Leftovers', (a, b) => leftSize(b) - leftSize(a)],
    ['used', 'Last opened', (a, b) => (a.used || 0) - (b.used || 0)], ['name', 'Name', (a, b) => a.name.localeCompare(b.name)]];

  function used(a) {
    if (!a.used) return ['Never opened', 'stale', 'Spotlight has no record of it being opened'];
    const d = Math.floor((Date.now() - a.used) / DAY);
    const t = new Date(a.used).toLocaleString();
    if (d < 1) return ['Opened today', '', t];
    if (d < 60) return [`Opened ${d} day${d > 1 ? 's' : ''} ago`, '', t];
    const m = Math.round(d / 30);
    return [m < 24 ? `Not opened in ${m} months` : `Not opened in ${Math.round(d / 365)} years`, 'stale', t];
  }
  const icon = a => a.icon ? `<img class="un-ico" src="/api/bundle-icon/${encodeURIComponent(a.id)}" alt="" onerror="this.replaceWith(Object.assign(document.createElement('span'),{className:'un-ico un-ico-none',innerHTML:this.dataset.f}))" data-f="${esc(I.app)}">` : `<span class="un-ico un-ico-none">${I.app}</span>`;

  function trimCache() {
    if (list && list.reduce((n, a) => n + 1 + a.left.length, 0) > MAX_CACHED_ITEMS) list = null;
  }

  async function load(force) {
    if (!el || loading || (list && !force)) return;
    loading = true; err = ''; paint();
    const r = await sourceAction('storage', 'apps');
    loading = false;
    if (r) {
      // The previous server can see the replacement bundle while it is running.
      list = r.apps.filter(app => app.bid !== 'com.hunt.desktop');
      listedAt = Date.now();
      sandbox = r.sandbox;
    } else if (!list) err = "Couldn't list your apps";
    if (el) paint(); else trimCache();
  }

  function paint() {
    if (!el) return;
    if (!list) {
      el.html = err ? emptyHero({ title: err, text: 'Try again in a moment.', act: ['Try again', 'HuntUninstall.reload()'] })
        : `<div class="un-loading"><span class="un-spin"></span><b>Sizing your apps…</b><span>Each app and what it keeps in your Library</span></div>`;
      return;
    }
    const q = (document.getElementById('searchInput')?.value || '').trim().toLowerCase();
    const shown = list.filter(a => !q || `${a.name} ${a.bid}`.toLowerCase().includes(q)).sort(SORTS.find(s => s[0] === sort)[2]);
    const total = list.reduce((s, a) => s + a.size, 0), left = list.reduce((s, a) => s + leftSize(a), 0);
    const max = Math.max(1, ...shown.map(a => a.size + leftSize(a)));
    el.html = `
      <div class="un-head">
        <div class="un-sum"><b>${list.length} app${list.length === 1 ? '' : 's'}</b> take${list.length === 1 ? 's' : ''} ${fmtBytes(total)}<span> · plus ${fmtBytes(left)} they keep in your Library</span></div>
        <div class="tp-periods" role="radiogroup" aria-label="Sort">${SORTS.map(([k, l]) => `<button role="radio" aria-checked="${k === sort}" data-un="sort" data-v="${k}">${l}</button>`).join('')}</div>
        ${list.some(a => !a.protected && cacheSize(a)) ? `<button class="hbtn un-all" data-un="all" title="Every app's caches and logs, in one go: they rebuild themselves. Settings, open windows and data are never in it, and the apps stay.">${I.broom}<span>Clean all caches</span></button>` : ''}
        <button class="hbtn un-refresh" data-un="reload" title="List again"${loading ? ' disabled' : ''}>${loading ? 'Listing…' : 'Refresh'}</button>
      </div>
      ${sandbox ? '' : fdaNote()}
      ${shown.length ? `<div class="un-list">${shown.map(a => {
        const [u, tone, tip] = used(a), ls = leftSize(a);
        return `<div class="un-row" data-id="${esc(a.id)}">
          ${icon(a)}
          <div class="un-name"><b>${esc(a.name)}</b><span>${a.version ? `${esc(a.version)} · ` : ''}${esc(a.bid)}</span>
            <i class="un-bar" title="${fmtBytes(a.size)} app${ls ? `, ${fmtBytes(ls)} leftovers` : ''}"><i style="width:${(a.size / max * 100).toFixed(2)}%"></i><i class="l" style="width:${(ls / max * 100).toFixed(2)}%"></i></i></div>
          <span class="un-used ${tone}" title="${esc(tip)}">${a.pid != null ? '<em class="un-open">Open now</em>' : esc(u)}</span>
          <span class="un-size"><b>${fmtBytes(a.size + ls)}</b><span>${ls ? `${fmtBytes(ls)} leftovers` : a.left.length ? 'maybe some leftovers' : 'no leftovers'}</span></span>
          <span class="un-acts">${a.left.length && !a.protected ? `<button class="hbtn un-clean" data-un="clean" data-v="${esc(a.id)}" aria-label="Clean what ${esc(a.name)} left" title="Its caches and logs, picked for you; settings and data only if you pick them. The app stays.">Clean</button>` : ''}
          <button class="un-go" data-un="review" data-v="${esc(a.id)}" aria-label="Uninstall ${esc(a.name)}"${a.protected ? ' disabled title="Part of macOS: System Integrity Protection keeps it"' : ''}>${I.trash}<span>Uninstall</span></button></span>
        </div>`;
      }).join('')}</div>` : q ? emptyMatch('apps') : '<div class="empty-view">No apps found.</div>'}`;
  }


  // Full Disk Access: macOS only applies a grant after Hunt restarts, and an ad-hoc signed build
  // loses it on every reinstall, so once you've been to Settings this says how to finish
  function fdaNote() {
    let asked = false; try { asked = !!localStorage.getItem('hunt:storage-fda'); } catch {}
    return asked
      ? `<div class="un-note">${I.lock}<span>Turned on Full Disk Access already? macOS applies it once Hunt restarts. Still off after that: remove Hunt from the list in Settings and add it again.</span><button class="linkish" data-act="fda">Open Settings</button><button class="hbtn un-relaunch" data-un="relaunch">Restart Hunt</button></div>`
      : `<div class="un-note">${I.lock}<span>Sandboxed apps keep most of their data in Containers, which macOS hides from Hunt. Give it Full Disk Access to include those.</span><button class="linkish" data-act="fda">Open Settings</button></div>`;
  }
  async function fdaCheck() {
    if (!list) return;
    const current = visit;
    const r = await sourceAction('storage', 'fdaNow');
    if (current !== visit) return;
    // changed: list again; same: repaint anyway, so the note catches up with a trip to Settings
    if (r && r.fda !== sandbox) load(true); else paint();
  }

  // only: just what it left, the app stays
  function review(id, only) {
    const a = list?.find(x => x.id === id);
    if (!a || sheetOpen()) return;
    // data is never picked for you: an app's own files may be the only copy (an uninstall takes its settings too)
    const picks = new Set(a.left.filter(l => only ? cache(l) : l.sure && ['cache', 'settings'].includes(l.kind)).map(l => l.path));
    const ov = document.createElement('div');
    ov.className = 'st-review-ov';
    const leftSum = () => a.left.filter(l => picks.has(l.path)).reduce((s, l) => s + l.size, 0);
    const sum = () => (only ? 0 : a.size) + leftSum();
    const li = l => `<li data-path="${esc(l.path)}"><input type="checkbox" data-unpick="${esc(l.path)}" ${picks.has(l.path) ? 'checked' : ''} aria-label="Include ${esc(tilde(l.path))}">
      <span class="un-lp"><span class="st-plan-p" title="${esc(l.path)}">${esc(tilde(l.path))}</span>${l.sure ? '' : `<em>${esc(l.why)}</em>`}</span><b>${fmtBytes(l.size)}</b></li>`;
    const maybe = a.left.filter(l => !l.sure);
    ov.innerHTML = `<div class="st-review un-review" role="dialog" aria-modal="true" aria-label="${only ? `Clean what ${esc(a.name)} left` : `Uninstall ${esc(a.name)}`}">
      <div class="un-rv-head">${icon(a)}<div><h3>${only ? `Clean what ${esc(a.name)} left` : `Uninstall ${esc(a.name)}`}</h3><span>${a.version ? `${esc(a.version)} · ` : ''}${esc(a.bid)}</span></div><b class="un-rv-total" id="unTotal">${fmtBytes(sum())}</b></div>
      <div class="un-open-bar" id="unOpen" hidden></div>
      ${a.admin && !only ? `<div class="un-admin">${I.lock}<span>macOS owns this one (installed from the App Store or by the system), so Finder moves it and asks for your password, the same as dragging it to the Trash.</span></div>` : ''}
      <div class="st-plan">
        ${only ? '' : `<div><div class="st-plan-h">${I.trash}<b>The app</b><span>Moved to the Trash</span><em>${fmtBytes(a.size)}</em></div>
          <ul><li class="un-lock"><span class="un-lk" title="Always included">${I.lock}</span><span class="un-lp"><span class="st-plan-p" title="${esc(a.path)}">${esc(tilde(a.path))}</span></span><b>${fmtBytes(a.size)}</b></li></ul></div>`}
        ${['cache', 'settings', 'data'].map(k => { const l = a.left.filter(x => x.sure && x.kind === k); return l.length ? `<div class="un-k-${k}"><div class="st-plan-h">${k === 'data' ? I.lock : I.trash}<b>${KIND[k][0]}</b><span>${KIND[k][1]}</span><em></em></div>${k === 'data' ? `<p class="un-warn">Not picked. Only include it if you are sure${reviewer() ? `: ask ${esc(reviewer().label)} to look inside first` : ''}.</p>` : ''}<ul>${l.map(li).join('')}</ul></div>` : ''; }).join('')}
        ${maybe.length ? `<div><div class="st-plan-h">${I.trash}<b>Might be its</b><span>Not picked: each says why it might be, check before you include it</span><em></em></div><ul>${maybe.map(li).join('')}</ul></div>` : ''}
        ${a.left.length ? '' : '<p class="st-fine">It left nothing in your Library that Hunt can tie to it.</p>'}
      </div>
      <p class="st-fine">${only ? `${esc(a.name)} stays installed and starts fresh: settings and sign-ins it kept here are gone. ` : ''}Everything goes to the Trash: Put Back undoes it, and the space comes back when you empty it. Only what's listed and picked is touched.</p>
      <div class="st-review-btns">${askBtn()}<button class="hbtn" id="unCancel">Cancel</button><button class="${only ? 'st-go' : 'un-danger'}" id="unGo">${only ? 'Clean' : 'Uninstall'}</button></div>
    </div>`;
    document.body.appendChild(ov);
    requestAnimationFrame(() => ov.classList.add('in'));
    const $ = s => ov.querySelector(s);
    const busy = () => !!ov.dataset.running;
    const close = () => { if (busy()) return; ov.classList.remove('in'); setTimeout(() => ov.remove(), 200); document.removeEventListener('keydown', key); el?.querySelector(`.un-go[data-v="${CSS.escape(a.id)}"]`)?.focus(); };
    const key = e => { if (e.key === 'Escape') close(); };
    document.addEventListener('keydown', key);
    ov.addEventListener('click', e => { if (e.target === ov) close(); });
    $('#unCancel').onclick = close;
    const paintGo = () => {
      if (!$('#unGo')) return; // a run ended: Close/Done replaced the buttons
      $('#unTotal').textContent = fmtBytes(sum()); $('#unGo').textContent = `${only ? 'Clean' : 'Uninstall'} · ${fmtBytes(sum())}`;
      $('#unGo').disabled = a.pid != null || (only && !picks.size);
    };
    // open right now: macOS can't trash a running app cleanly, so Quit comes first
    const paintOpen = () => {
      const bar = $('#unOpen'), open = a.pid != null;
      bar.hidden = !open;
      paintGo();
      if (open) { bar.innerHTML = `<span>${esc(a.name)} is open. Quit it first.</span><button class="hbtn" id="unQuit">Quit ${esc(a.name)}</button>`;
        $('#unQuit').onclick = async () => {
          $('#unQuit').disabled = true; $('#unQuit').textContent = 'Quitting…';
          // the pid fresh from the bundle id, so a reused pid never closes some other app
          a.pid = (await sourceAction('storage', 'appOpen', { id: a.id }))?.pid ?? null;
          if (a.pid != null) await sourceAction('apps', 'quit', { pid: a.pid });
          // it may ask to save first: wait for it to go, up to 10s
          for (let i = 0; i < 20 && a.pid != null; i++) { await new Promise(r => setTimeout(r, 500)); a.pid = (await sourceAction('storage', 'appOpen', { id: a.id }))?.pid ?? null; }
          paintOpen(); paint();
        }; }
    };
    paintOpen();
    ov.addEventListener('change', e => { const p = e.target.dataset.unpick; if (p == null) return; e.target.checked ? picks.add(p) : picks.delete(p); paintGo(); });
    const run = async keep => {
      ov.dataset.running = '1';
      ov.querySelectorAll('input').forEach(i => i.disabled = true);
      $('.st-review-btns').innerHTML = '<span class="st-running">Moving to the Trash…</span>';
      const r = await sourceAction('storage', 'uninstall', { id: a.id, picks: [...picks], keepApp: keep });
      delete ov.dataset.running;
      if (!r) {
        $('.st-review-btns').innerHTML = '<button class="hbtn" id="unClose">Close</button>'; $('#unClose').onclick = close;
        a.pid = (await sourceAction('storage', 'appOpen', { id: a.id }))?.pid ?? null; // "Quit X first": it opened since the list
        paintOpen(); return;
      }
      const moved = new Set(r.moved.map(m => m.path)), failed = new Map(r.failed.map(f => [f.path, f.error]));
      ov.querySelectorAll('li').forEach(x => {
        const p = x.dataset.path;
        if (x.classList.contains('un-lock') ? !keep : moved.has(p)) x.classList.add('done');
        else if (failed.has(p)) { x.classList.add('failed'); x.title = failed.get(p); }
        else x.classList.add('kept');
      });
      const freed = r.size + r.moved.reduce((s, m) => s + m.size, 0);
      $('.un-rv-head h3').textContent = keep ? `${a.name}'s leftovers are in the Trash` : `${a.name} is in the Trash`;
      $('#unTotal').textContent = fmtBytes(freed);
      $('.st-review-btns').innerHTML = `${r.failed.length ? `<span class="st-fail">${r.failed.length} couldn't be moved</span>` : ''}<button class="st-go" id="unDone">Done</button>`;
      $('#unDone').onclick = close; $('#unDone').focus();
      if (keep) a.left = a.left.filter(l => !moved.has(l.path)); else if (list) list = list.filter(x => x.id !== a.id);
      paint();
    };
    $('#unGo').onclick = () => run(only);
    ask($('#unAsk'), () => [a], l => picks.has(l.path), only ? 'clean' : 'uninstall', close);
    $('#unGo').focus();
  }

  // Claude if it's installed, else whichever agent is: reads each path, read-only
  const reviewer = () => { const d = Hunt.sourceData.agents, l = d?.enabled ? d.agents.filter(x => x.installed) : []; return l.find(x => x.id === 'claude') || l[0]; };
  const askBtn = () => { const r = reviewer(); return r ? `<button class="sel-ask ask-${esc(r.id)} st-ask" id="unAsk" title="${esc(r.label)} looks at each path and flags anything that isn't safe to lose. Read-only: it can't delete anything.">${window.HuntGlyph?.(r.id) || ''}<span>Ask ${esc(r.label)}</span></button>` : ''; };
  function ask(btn, apps, picked, how, close) {
    if (!btn) return;
    btn.onclick = async () => {
      const r = reviewer(), rows = apps().flatMap(a => a.left.filter(picked).map(l => ({ a, l }))).sort((x, y) => y.l.size - x.l.size);
      const top = rows.slice(0, 40), keeps = how !== 'uninstall'; // the agent takes 40 items
      const request = `Hunt is about to move ${keeps ? 'leftovers apps keep in ~/Library' : `${apps()[0].name} and what it keeps in ~/Library`} to the Trash${keeps ? ' (the apps stay installed)' : ''}${rows.length > top.length ? `; the ${top.length} biggest of ${rows.length} are below` : ''}. Check each and tell me if any isn't safe to lose: settings, licenses, sign-ins, projects or local data that isn't synced or backed up anywhere, or something another app still uses. Say plainly which are fine.`;
      btn.disabled = true;
      const res = await sourceAction('agents', 'start', { agent: r.id, request, readOnly: true, cwd: '',
        items: top.map(({ a, l }) => ({ kind: 'folder', name: `${a.name}: ${tilde(l.path)}`, facts: { path: l.path, size: fmtBytes(l.size), app: a.name, bundleId: a.bid, why: l.sure ? 'named after its bundle id' : l.why } })) });
      btn.disabled = false;
      if (!res) return;
      close();
      window.HuntAgents?.show(res.id, { session: res.session, agent: r.id, label: r.label, request, readOnly: true });
    };
  }

  // Every app's caches and logs at once (nothing else: settings and data stay); open apps wait
  function cleanAll() {
    if (!list || sheetOpen()) return;
    const apps = list.filter(a => !a.protected && a.left.some(cache)).sort((x, y) => cacheSize(y) - cacheSize(x));
    const ready = apps.filter(a => a.pid == null), open = apps.filter(a => a.pid != null);
    if (!ready.length) return showToast(open.length ? `Quit ${open.map(a => a.name).join(', ')} first` : 'No app caches to clean', 'warn');
    const picks = new Set(ready.flatMap(a => a.left.filter(cache).map(l => l.path)));
    const sum = () => ready.reduce((s, a) => s + a.left.filter(l => picks.has(l.path)).reduce((t, l) => t + l.size, 0), 0);
    const ov = document.createElement('div');
    ov.className = 'st-review-ov';
    ov.innerHTML = `<div class="st-review un-review" role="dialog" aria-modal="true" aria-label="Clean all caches">
      <div class="un-rv-head"><span class="un-ico un-ico-none">${I.broom}</span><div><h3>Clean all app caches</h3><span>${ready.length} app${ready.length === 1 ? '' : 's'} stay installed, with their settings and data</span></div><b class="un-rv-total" id="unTotal"></b></div>
      ${open.length ? `<div class="un-admin">${I.lock}<span>Skipped while open: ${esc(open.map(a => a.name).join(', '))}. Quit ${open.length === 1 ? 'it' : 'them'} to include ${open.length === 1 ? 'it' : 'them'}.</span></div>` : ''}
      <div class="st-plan">${ready.map(a => `<div data-app="${esc(a.id)}"><div class="st-plan-h">${icon(a)}<b>${esc(a.name)}</b><span>${esc(a.bid)}</span><em>${fmtBytes(cacheSize(a))}</em></div>
        <ul>${a.left.filter(cache).map(l => `<li data-path="${esc(l.path)}"><input type="checkbox" data-unpick="${esc(l.path)}" checked aria-label="Include ${esc(tilde(l.path))}"><span class="un-lp"><span class="st-plan-p" title="${esc(l.path)}">${esc(tilde(l.path))}</span></span><b>${fmtBytes(l.size)}</b></li>`).join('')}</ul></div>`).join('')}</div>
      <p class="st-fine">Only caches and logs named after each app's bundle id: apps make them again. Settings, sign-ins and data are never in this list; use an app's own Clean for those. Everything goes to the Trash: Put Back undoes it.</p>
      <div class="st-review-btns">${askBtn()}<button class="hbtn" id="unCancel">Cancel</button><button class="st-go" id="unGo"></button></div>
    </div>`;
    document.body.appendChild(ov);
    requestAnimationFrame(() => ov.classList.add('in'));
    const $ = s => ov.querySelector(s);
    const close = () => { if (ov.dataset.running) return; ov.classList.remove('in'); setTimeout(() => ov.remove(), 200); document.removeEventListener('keydown', key); };
    const key = e => { if (e.key === 'Escape') close(); };
    document.addEventListener('keydown', key);
    ov.addEventListener('click', e => { if (e.target === ov) close(); });
    $('#unCancel').onclick = close;
    const paintGo = () => { $('#unTotal').textContent = fmtBytes(sum()); $('#unGo').textContent = `Clean · ${fmtBytes(sum())}`; $('#unGo').disabled = !picks.size; };
    paintGo();
    ov.addEventListener('change', e => { const p = e.target.dataset.unpick; if (p == null) return; e.target.checked ? picks.add(p) : picks.delete(p); paintGo(); });
    ask($('#unAsk'), () => ready, l => picks.has(l.path), 'all', close);
    $('#unGo').onclick = async () => {
      ov.dataset.running = '1';
      ov.querySelectorAll('input').forEach(i => i.disabled = true);
      let freed = 0, failed = 0, n = 0;
      const todo = ready.filter(a => a.left.some(l => picks.has(l.path)));
      for (const a of todo) {
        $('.st-review-btns').innerHTML = `<span class="st-running">Cleaning ${++n} of ${todo.length}: ${esc(a.name)}…</span>`;
        const g = ov.querySelector(`[data-app="${CSS.escape(a.id)}"]`); g.scrollIntoView({ block: 'nearest' });
        const r = await sourceAction('storage', 'uninstall', { id: a.id, picks: a.left.filter(l => picks.has(l.path)).map(l => l.path), keepApp: true });
        const moved = new Set(r?.moved.map(m => m.path) || []), bad = new Map(r?.failed.map(f => [f.path, f.error]) || []);
        g.querySelectorAll('li').forEach(x => {
          const p = x.dataset.path;
          if (moved.has(p)) x.classList.add('done');
          else if (bad.has(p) || (!r && picks.has(p))) { x.classList.add('failed'); failed++; if (bad.has(p)) x.title = bad.get(p); }
          else x.classList.add('kept');
        });
        freed += r ? r.moved.reduce((s, m) => s + m.size, 0) : 0;
        $('#unTotal').textContent = fmtBytes(freed);
        a.left = a.left.filter(l => !moved.has(l.path));
      }
      delete ov.dataset.running;
      $('.un-rv-head h3').textContent = 'Caches are in the Trash';
      $('.st-review-btns').innerHTML = `${failed ? `<span class="st-fail">${failed} couldn't be moved</span>` : ''}<button class="st-go" id="unDone">Done</button>`;
      $('#unDone').onclick = close; $('#unDone').focus();
      paint();
    };
    $('#unGo').focus();
  }

  function onClick(e) {
    const b = e.target.closest('[data-un]');
    if (!b) return;
    const { un, v } = b.dataset;
    if (un === 'sort') { sort = v; try { localStorage.setItem('hunt:uninstall-sort', v); } catch {} paint(); }
    else if (un === 'reload') load(true);
    else if (un === 'review') review(v);
    else if (un === 'clean') review(v, true);
    else if (un === 'all') cleanAll();
    else if (un === 'relaunch') fetch('/api/relaunch', { method: 'POST' }).then(r => r.ok ? null : r.json().then(j => showToast(j.error || "Couldn't restart", 'error'))).catch(() => {});
  }

  // back from System Settings: pick up a grant without a manual Refresh
  window.addEventListener('focus', () => { if (el?.isConnected && !el.closest('[hidden]')) fdaCheck(); });

  window.HuntUninstall = {
    show(host) {
      if (el !== host) { if (el) this.unmount(); el = host; el.addEventListener('click', onClick); }
      if (Date.now() - listedAt > CACHE_MS) list = null;
      if (loading) paint();
      else if (list) { paint(); fdaCheck(); }
      else load();
    },
    unmount(keepDOM = false) {
      if (!keepDOM && !el) { visit++; list = null; return; } // a full unmount after a kept one still frees the listing
      if (!el) return;
      visit++;
      el?.removeEventListener('click', onClick);
      if (!keepDOM) el?.replaceChildren();
      el = null;
      if (loading) list = null; else trimCache();
    },
    search() { if (list) paint(); },
    reload() { load(true); },
  };
})();
