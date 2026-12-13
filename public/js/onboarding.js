// First run: three short steps. Welcome (what's running right now), pick tabs (each card shows
// its live count), done (the picked tabs settle into the nav). Counts come from the sources the
// page already receives: read-only, nothing new runs, nothing asks for a permission.
// Settings → Tabs → "Show onboarding again" opens it later.
(function () {
  const $ = id => document.getElementById(id);
  const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
  const icon = (tab, size) => tabIcon(tab, size).replace('<svg', '<svg aria-hidden="true"');

  // Live counts, undefined until a source has reported
  function counts() {
    const d = DevDock.sourceData;
    return {
      servers: DevDock.portCount?.(),
      sessions: d.sessions?.sessions?.length,
      // each the headline its own tab shows (containers.js, apps.js)
      containers: d.containers && DevDockViews.containers.running(d.containers),
      apps: d.apps && DevDockViews.apps.count(d.apps),
      coding: d.coding?.agents?.length,
      machines: d.machines?.machines?.length,
      storage: d.storage?.disk?.free,
      jobs: d.jobs?.jobs?.length,
    };
  }
  const LABEL = {
    servers: n => `${n} listening`, sessions: n => `${n} open`, containers: n => `${n} running`, apps: n => `${n} running`,
    coding: n => `${n} sessions`, machines: n => `${n} added`, jobs: n => `${n} scheduled`,
    storage: b => `${fmtBytes(b, true)} free`,
  };
  const badge = (tab, c) => c[tab] > 0 ? LABEL[tab](c[tab]) : '';
  // the welcome's tiles: the biggest wins first
  const TILES = [['servers', 'ports listening'], ['containers', 'containers running'], ['sessions', 'terminal sessions'], ['coding', 'coding agents'], ['apps', 'apps open']];

  let root, step, picked, initial, fresh, poll; // fresh: a genuine first run (only then may it scan)
  const STEPS = 3;

  function open(settings = {}) {
    if (root) return;
    fresh = TabPrefs.needsOnboarding(settings);
    initial = fresh ? TabPrefs.defaultHidden() : TabPrefs.clean(settings.hiddenTabs);
    picked = new Set(TabPrefs.visible(initial));
    root = document.createElement('div');
    root.className = 'ob';
    root.id = 'onboarding';
    root.innerHTML = `<div class="ob-sheet" role="dialog" aria-modal="true" aria-labelledby="obTitle">
      <div class="ob-stage" aria-live="polite"></div>
      <footer class="ob-foot">
        <button type="button" class="ob-skip">Skip</button>
        <div class="ob-dots" role="img"></div>
        <div class="ob-actions"><button type="button" class="ob-back">Back</button><button type="button" class="ob-next"></button></div>
      </footer></div>`;
    document.body.appendChild(root);
    root.querySelector('.ob-skip').onclick = () => finish(initial, false);
    root.querySelector('.ob-back').onclick = () => go(step - 1);
    root.querySelector('.ob-next').onclick = () => step < STEPS - 1 ? go(step + 1) : finish(TabPrefs.TABS.map(t => t.id).filter(t => !picked.has(t)), true);
    root.addEventListener('click', e => {
      if (e.target.closest('[data-fda]')) return sourceAction('storage', 'fda'); // only on click: opens System Settings, asks nothing
      const card = e.target.closest('[data-pick]');
      if (!card || card.dataset.pick === 'home') return;
      const t = card.dataset.pick;
      picked.has(t) ? picked.delete(t) : picked.add(t);
      if (t === 'storage' && !picked.has(t)) stopOurScan();
      card.setAttribute('aria-pressed', picked.has(t));
    });
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('devdock:source', refresh);
    poll = setInterval(refresh, 1000); // ports arrive on their own channel
    go(0);
  }

  function go(next) {
    if (next < 0 || next >= STEPS) return;
    const dir = next >= (step ?? -1) ? 1 : -1;
    step = next;
    const stage = root.querySelector('.ob-stage');
    stage.innerHTML = [welcome, pick, done][step]();
    stage.style.setProperty('--dir', dir);
    stage.classList.remove('ob-in');
    void stage.offsetWidth; // restart the entrance
    stage.classList.add('ob-in');
    root.querySelector('.ob-back').hidden = step === 0;
    root.querySelector('.ob-next').textContent = ['Get started', 'Continue', 'Open Hunt'][step];
    const dots = root.querySelector('.ob-dots');
    dots.setAttribute('aria-label', `Step ${step + 1} of ${STEPS}`);
    dots.innerHTML = Array.from({ length: STEPS }, (_, i) => `<i class="${i === step ? 'on' : ''}"></i>`).join('');
    refresh();
    (root.querySelector('.ob-stage [data-pick="servers"]') || root.querySelector('.ob-next')).focus({ preventScroll: true });
  }

  const welcome = () => `
    <img class="ob-hero" src="/lock/icon.png" alt="">
    <h1 id="obTitle">Everything running on your Mac, in one dock.</h1>
    <p class="ob-lead">Here's what Hunt already sees right now.</p>
    <div class="ob-tiles">
      <div class="ob-tile ob-free" data-free style="--i:0"><i>${icon('storage', 22)}</i><div><b>&nbsp;</b><span></span></div></div>
      ${TILES.map(([t, label], i) => `<div class="ob-tile" data-tile="${t}" style="--i:${i + 1}"><i>${icon(t, 18)}</i><b>&nbsp;</b><span>${label}</span></div>`).join('')}</div>`;

  const pick = () => `
    <h1 id="obTitle">Pick your tabs</h1>
    <p class="ob-lead">Tabs you leave off are hidden from the dock. Change this anytime in Settings.</p>
    <div class="ob-grid" role="group" aria-label="Tabs">${TabPrefs.TABS.map(t => `
      <button type="button" class="ob-card" data-pick="${t.id}" aria-pressed="${picked.has(t.id)}" ${t.id === 'home' ? 'aria-disabled="true"' : ''}
        aria-label="${esc(t.name)}: ${esc(t.blurb)}${t.id === 'home' ? ', always on' : ''}">
        <span class="ob-ico">${icon(t.id, 20)}</span>
        <span class="ob-name">${esc(t.name)}</span>
        <span class="ob-blurb">${esc(t.blurb)}</span>
        <span class="ob-live" data-live="${t.id}">${t.id === 'home' ? 'Always on' : ''}</span>
        <span class="ob-check" aria-hidden="true"><svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round"><polyline points="5 12.5 10 17.5 19 7"/></svg></span>
      </button>`).join('')}</div>`;

  const done = () => {
    const list = TabPrefs.TABS.filter(t => picked.has(t.id));
    return `
    <h1 id="obTitle">You're set</h1>
    <p class="ob-lead">${list.length} ${list.length === 1 ? 'tab' : 'tabs'} in your dock, each one key away.</p>
    <div class="ob-dock">${list.map(t => `<span class="ob-chip" data-fly="${t.id}">${icon(t.id, 18)}<em>${esc(t.name)}</em><kbd>⌘${TabPrefs.TABS.indexOf(t) + 1}</kbd></span>`).join('')}</div>
    ${picked.has('storage') ? `<div class="ob-note">
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>
      <div><b>Optional: Full Disk Access</b><span>Storage works without it. With it, it can also size Mail, Safari and other protected folders. </span><button type="button" class="ob-link" data-fda>Open Privacy Settings</button></div>
    </div>` : ''}`;
  };

  function refresh() {
    if (!root) return;
    const c = counts();
    for (const el of root.querySelectorAll('[data-live]')) {
      if (el.dataset.live === 'home') continue;
      const text = badge(el.dataset.live, c);
      if (el.textContent !== text) { el.textContent = text; el.closest('.ob-card').classList.toggle('ob-has', !!text); }
    }
    for (const el of root.querySelectorAll('[data-tile]')) {
      const n = c[el.dataset.tile];
      if (n === undefined) continue;
      el.hidden = n === 0; // nothing to show: the rest close up
      // staggered on first reveal, after the tiles rise in
      countTo(el.querySelector('b'), n, null, el.classList.contains('ob-ready') ? 0 : 180 + el.style.getPropertyValue('--i') * 70);
      el.classList.add('ob-ready');
    }
    const tiles = root.querySelector('.ob-tiles');
    tiles?.style.setProperty('--n', Math.max(1, tiles.querySelectorAll('[data-tile]:not([hidden])').length));
    const free = root.querySelector('[data-free]');
    if (free) paintFree(free, DevDock.sourceData.storage);
  }

  // The Storage tab's own "found" total (storage.rs: the Clean list's group totals summed), so both
  // always agree. It exists only after a scan; a first run starts one: it only reads, and skips the
  // folders that would ask for permission. Demo mode never scans.
  // the scan onboarding started, so leaving Storage off stops it (storage.rs "stop")
  let scanAsked = false, scanOurs = false, sawScan = false; // sawScan: ours ran, so not running now means it ended
  function stopOurScan() {
    if (!scanOurs) return;
    scanOurs = scanAsked = false; // turned back on, Storage measures again
    sourceAction('storage', 'stop', {}, () => {});
  }
  // words instead of a number: the next count starts fresh
  const say = (b, text) => { delete b.dataset.v; delete b.dataset.now; b.textContent = text; };
  function paintFree(el, s) {
    if (!s) return;
    const sc = s.scan || {}, b = el.querySelector('b'), k = el.querySelector('span');
    if (sc.at > 0 || s.clean > 0) {
      // all Storage found (its Clean list, shared bytes out), with the pre-picked safe part beside it
      const found = s.found ?? s.clean ?? 0;
      countTo(b, found, fmtBytes);
      el.classList.add('ob-ready');
      k.textContent = !found ? 'nothing to clean right now' : sc.running ? 'you could free · checking again…'
        : `you could free, in Storage${s.clean && s.clean < found ? ` · ${fmtBytes(s.clean)} safe to clean now` : ''}`;
    } else if (sc.running) {
      sawScan = true;
      // storage.rs quick_look: the Clean rules over just caches, Xcode and project folders, in
      // a second or two; a floor on what the full scan finds, so "at least"
      const q = s.quick || {};
      // only what can be freed goes in the big slot, so it never jumps down; bytes read stay small
      if (q.found > 0) { countTo(b, q.found, fmtBytes); el.classList.add('ob-ready'); } else say(b, '—');
      k.textContent = q.found > 0 ? `at least, you could free${q.running ? ' · still looking' : ''}`
        : `you could free · ${fmtBytes(sc.bytes || 0)} checked so far, read-only`;
    } else if (sawScan) { // the scan stopped or failed with no list: what the quick look saw, or nothing made up
      const q = s.quick || {};
      if (q.found > 0) { countTo(b, q.found, fmtBytes); k.textContent = 'at least, you could free · scan in Storage for the rest'; }
      else { say(b, '—'); k.textContent = 'scan in Storage to see what you can free'; }
    } else if (s.demo || !fresh || !picked.has('storage')) {
      say(b, '—');
      k.textContent = picked.has('storage') ? 'scan in Storage to see what you can free' : 'turn on Storage to see what you can free';
    } else {
      say(b, '—');
      k.textContent = 'at least, you could free · still looking';
      if (!scanAsked && fresh) {
        scanAsked = scanOurs = true;
        // refused (or offline): no endless wait, the Storage tab can still scan
        sourceAction('storage', 'scan', { quick: true }, () => { scanAsked = scanOurs = false; fresh = false; refresh(); });
      }
    }
  }

  const next = () => root.querySelector('.ob-next').click();
  function onKey(e) {
    if (!root) return;
    const onButton = !!e.target.closest?.('button'), card = e.target.closest?.('[data-pick]');
    let handled = true;
    if (e.key === 'Escape') finish(initial, false);
    else if (onButton && !e.metaKey && (e.key === 'Enter' || e.key === ' ')) { e.stopImmediatePropagation(); return; } // the button's own click: toggle, Back, Skip
    else if (e.key === 'Enter') next(); // focus off a button (or ⌘Enter): next step
    else if (card && e.key.startsWith('Arrow')) {
      const cards = [...root.querySelectorAll('[data-pick]')], i = cards.indexOf(card);
      const cols = getComputedStyle(root.querySelector('.ob-grid')).gridTemplateColumns.split(' ').length;
      const to = { ArrowLeft: i - 1, ArrowRight: i + 1, ArrowUp: i - cols, ArrowDown: i + cols }[e.key];
      cards[Math.max(0, Math.min(cards.length - 1, to))].focus();
    } else if (e.key === 'Tab') { // focus stays in the sheet
      const f = [...root.querySelectorAll('button')].filter(b => !b.hidden && b.offsetParent), i = f.indexOf(document.activeElement);
      // from outside the sheet: Tab lands on the first control, Shift+Tab on the last
      f[i < 0 ? (e.shiftKey ? f.length - 1 : 0) : (i + (e.shiftKey ? -1 : 1) + f.length) % f.length].focus();
    } else if (!(e.metaKey && !/^[rqwh]$/i.test(e.key))) handled = false; // ⌘1–9, ⌘, wait for the dashboard
    if (handled) { e.preventDefault(); e.stopImmediatePropagation(); }
  }

  async function finish(hidden, fly) {
    if (!root || root.classList.contains('ob-leaving')) return;
    hidden = TabPrefs.clean(hidden);
    const changed = String(hidden.sort()) !== String([...DevDock.hiddenTabs()].sort());
    if (hidden.includes('storage')) stopOurScan();
    scanOurs = false; // a scan Storage keeps is the Storage tab's now
    fetch('/api/settings', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ onboarded: true, hiddenTabs: hidden }) })
      .then(r => { if (!r.ok) throw 0; }).catch(() => window.showToast?.('Could not save your tabs', 'warn'));
    const chips = fly && !calm() ? [...root.querySelectorAll('[data-fly]')].map(el => [el.dataset.fly, el.querySelector('svg').getBoundingClientRect()]) : [];
    if (changed) DevDock.applyTabs(hidden);
    document.removeEventListener('keydown', onKey, true);
    document.removeEventListener('devdock:source', refresh);
    clearInterval(poll);
    const el = root;
    root = null;
    step = undefined;
    el.classList.add('ob-leaving');
    const flights = chips.map(([tab, from], i) => flyTo(tab, from, i));
    await Promise.all([...flights, new Promise(r => setTimeout(r, calm() ? 0 : 260))]);
    el.remove();
    document.querySelector('#tabs [aria-selected="true"]')?.focus({ preventScroll: true });
  }

  // one picked tab's icon arcs from its chip to its nav button, which then gives a small bounce
  function flyTo(tab, from, i) {
    const target = document.querySelector(`#tabs [data-tab="${tab}"]`);
    const to = target?.querySelector('svg')?.getBoundingClientRect();
    if (!to?.width) return Promise.resolve();
    const ghost = document.createElement('div');
    ghost.className = 'ob-ghost';
    ghost.innerHTML = icon(tab, 18);
    Object.assign(ghost.style, { left: from.left + 'px', top: from.top + 'px', width: from.width + 'px', height: from.height + 'px' });
    document.body.appendChild(ghost);
    const dx = to.left - from.left, dy = to.top - from.top, s = to.width / from.width;
    const run = ghost.animate([
      { transform: 'translate(0,0) scale(1)', opacity: 1 },
      { transform: `translate(${dx * 0.55}px, ${dy * 0.55 - 40}px) scale(${1 + (s - 1) * 0.5 + 0.15})`, opacity: 1, offset: 0.55 },
      { transform: `translate(${dx}px, ${dy}px) scale(${s})`, opacity: 1 },
    ], { duration: 520, delay: 60 + i * 40, easing: 'cubic-bezier(.3,.7,.3,1)', fill: 'both' });
    return run.finished.then(() => {
      ghost.remove();
      target.animate([{ transform: 'scale(1)' }, { transform: 'scale(1.14)' }, { transform: 'scale(1)' }],
        { duration: 280, easing: 'cubic-bezier(.34,1.56,.64,1)' });
    });
  }

  window.Onboarding = { open, isOpen: () => !!root };
})();
