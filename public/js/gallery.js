// The store every "pick one and set it up" feature shares: Recipes (Jobs), Browse apps (Containers),
// New cluster (Kubernetes). It owns browsing, search, keys, the detail page, progress, done and errors.
// The feature owns the items, the form and the work.
//
//   HuntGallery.open({ title, items, categories, onPick, featured, verb, pick })
//     items       [{ id, name, blurb, category, icon, image, tags, badge, tint, installed }]
//                 icon: SVG markup written in Hunt's own code, never fetched. image: an image URL, from anywhere.
//                 tint: the icon tile's colour, #rrggbb or var(--name).
//                 badge: short text on the row ("New"). installed: true ticks the row and lists it under Installed
//     categories  [{ id, name, blurb, icon }], in the order to show them
//     featured    up to 3 item ids for the front page. verb: the row's button, "Set up" unless given
//     pick        an item id to open straight away
//     onPick(item) returns (or resolves to) what the detail page shows:
//       html      fields and previews, inside one <form>. Escape what you put in it (esc)
//       primary   { label, run(form, progress, signal), cancel }. run is async and may resolve to
//                 { title, text, actions: [{ label, run }], main } for the done page; a throw shows its message with
//                 Retry. main: { label, href } (http or https, opens in the browser) or { label, run } becomes the
//                 filled button and Done the plain one. Without it Done is the filled one.
//                 progress(text, fraction): each new text is a step, a fraction from 0 to 1 fills the ring.
//                 signal aborts on Cancel: stop, undo, then throw signal.reason. cancel: false hides Cancel
//       note      a line beside the button
//       actions   [{ label, run(form, ui), danger }], quiet buttons: a dry run, Remove
//       mount(form, ui)  wire the form up; may return a cleanup. ui.ready(why) holds the primary button with a
//                 reason ('' lets go), ui.label(text) renames it, ui.note(text) changes the note
//   open returns { update({ items }), close() } for this gallery only: update after something was installed or
//   removed; both do nothing once it is gone. HuntGallery.close() closes whichever is open.
//   The terminal and log sheets open under the gallery: close it first.
// Form styles to reuse: .gal-field, .gal-fields, .gal-sec, .gal-code, .gal-warn (css/gallery.css).
(function (g) {
  const DISCOVER = 'discover', INSTALLED = 'installed', ON_FRONT = 4;

  // ── What to show ──
  const words = s => String(s ?? '').toLowerCase().split(/\s+/).filter(Boolean);
  // every word typed must match somewhere; names first, then tags and category, then the blurb
  function search(items, q, categories = []) {
    const want = words(q), cat = new Map(categories.map(c => [c.id, c.name]));
    if (!want.length) return items;
    const score = (item, w) => {
      const name = item.name.toLowerCase();
      if (name.startsWith(w)) return 5;
      if (words(name).some(x => x.startsWith(w))) return 4;
      if (name.includes(w)) return 3;
      if ([...(item.tags || []), cat.get(item.category)].some(t => String(t ?? '').toLowerCase().includes(w))) return 2;
      return String(item.blurb ?? '').toLowerCase().includes(w) ? 1 : 0;
    };
    return items.map((item, i) => {
      const s = want.map(w => score(item, w));
      return { item, i, s: s.includes(0) ? 0 : s.reduce((a, b) => a + b, 0) };
    }).filter(x => x.s).sort((a, b) => b.s - a.s || a.i - b.i).map(x => x.item);
  }
  // an item whose category isn't listed still shows, last
  const sections = (items, categories) => [...categories.map(c => ({ ...c, items: items.filter(i => i.category === c.id) })),
    { id: 'other', name: categories.length ? 'More' : 'All', items: items.filter(i => !categories.some(c => c.id === i.category)) }].filter(c => c.items.length);

  // "Pulling 12%" then "Pulling 40%" is one step moving; new words are a new step
  const stepKey = t => t.replace(/[\d.,]+\s*(%|[kmgt]?i?b(\/s)?\b)?/gi, '#');
  function addStep(steps, text) {
    text = String(text ?? '').trim();
    if (!text) return steps;
    const last = steps.at(-1);
    return last != null && stepKey(last) === stepKey(text) ? [...steps.slice(0, -1), text] : [...steps, text].slice(-100);
  }

  // the control an arrow key goes to: the closest one that way, preferring its own row or column
  function towards(from, rects, dir) {
    const x = r => (r.left + r.right) / 2, y = r => (r.top + r.bottom) / 2;
    const side = dir === 'left' || dir === 'right', sign = dir === 'right' || dir === 'down' ? 1 : -1;
    let best = -1, low = Infinity;
    rects.forEach((r, i) => {
      const main = sign * (side ? x(r) - x(from) : y(r) - y(from)), off = Math.abs(side ? y(r) - y(from) : x(r) - x(from));
      if (main <= 4 || (side && r.bottom <= from.top) || (side && r.top >= from.bottom)) return;
      const cost = main + off * 2;
      if (cost < low) { low = cost; best = i; }
    });
    return best;
  }

  // ── Markup ──
  const svg = (paths, size = 16, w = 2) => viewIcon(paths, size, ' aria-hidden="true"', w);
  const P = {
    [DISCOVER]: '<path d="M12 3l2.3 5.7L20 11l-5.7 2.3L12 19l-2.3-5.7L4 11l5.7-2.3z"/>',
    [INSTALLED]: '<circle cx="12" cy="12" r="9"/><path d="M8 12.5l2.7 2.7L16 9.5"/>',
    item: '<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/><path d="M4 7.5l8 4.5 8-4.5M12 12v9"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>', close: '<path d="M6 6l12 12M18 6L6 18"/>',
    back: '<path d="M15 5l-7 7 7 7"/>', tick: '<path d="M5 12.5l4.5 4.5L19 7.5"/>', warn: '<path d="M12 7v6M12 17v.01"/>',
  };
  const iconHTML = ({ icon, image }) => {
    const s = String(image || icon || '');
    return !image && s.startsWith('<svg') ? s : s ? `<img src="${esc(s)}" alt="">` : svg(P.item, 24, 1.8);
  };
  const tile = (item, cls = '') => `<span class="gal-tile ${cls}" aria-hidden="true">${iconHTML(item)}</span>`;
  // near-black and near-white brand colours vanish on one of the themes: those take the text's grey
  function tintOf(item) {
    const t = String(item.tint || ''), c = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(t)?.slice(1).map(x => parseInt(x, 16));
    return !c && !/^var\(--[\w-]+\)$/.test(t) ? 'var(--accent)' : c && (Math.max(...c) < 80 || Math.min(...c) > 215) ? 'var(--text-muted)' : t;
  }
  const tint = item => ` style="--t:${esc(tintOf(item))}"`;
  const state = (item, verb) => item.installed ? `<span class="gal-on">${svg(P.tick, 12, 3)}Installed</span>`
    : item.badge ? `<span class="gal-badge">${esc(item.badge)}</span>` : `<span class="gal-get">${esc(verb)}</span>`;
  const rowHTML = (item, verb) => `<button type="button" class="gal-row" data-item="${esc(item.id)}"${tint(item)}>
    ${tile(item)}<span class="gal-row-t"><b>${esc(item.name)}</b><span>${esc(item.blurb)}</span></span>${state(item, verb)}</button>`;
  const heroHTML = (item, verb, big) => `<button type="button" class="gal-hero${big ? ' big' : ''}" data-item="${esc(item.id)}"${tint(item)}>
    <span class="gal-hero-art" aria-hidden="true">${iconHTML(item)}</span>${tile(item)}
    <span class="gal-hero-t"><b>${esc(item.name)}</b><span>${esc(item.blurb)}</span>${!big && item.installed ? state(item, verb) : ''}</span>${big ? state(item, verb) : ''}</button>`;
  const listHTML = (items, verb) => `<div class="gal-rows">${items.map(i => rowHTML(i, verb)).join('')}</div>`;

  function browseHTML(s) {
    const { items, categories, verb, view, q } = s;
    if (q.trim()) {
      const hits = search(items, q, categories);
      return hits.length ? `<section class="gal-sect"><header><h3>${hits.length} result${hits.length === 1 ? '' : 's'}</h3></header>${listHTML(hits, verb)}</section>`
        : `<div class="gal-none">${svg(P.search, 26, 1.6)}<b>Nothing called “${esc(q.trim())}”</b><span>Try a tool or what you want done.</span><button type="button" class="btn-cancel" data-clear>Clear search</button></div>`;
    }
    if (view !== DISCOVER) {
      const on = view === INSTALLED, c = on ? { name: 'Installed', blurb: 'What you set up from here. Open one to change or remove it.', items: items.filter(i => i.installed) } : sections(items, categories).find(x => x.id === view);
      return `<section class="gal-sect gal-all"><header><div><h3>${esc(c?.name)}</h3>${c?.blurb ? `<p>${esc(c.blurb)}</p>` : ''}</div></header>${listHTML(c?.items || [], verb)}</section>`;
    }
    if (!items.length) return `<div class="gal-none">${svg(P.item, 26, 1.6)}<b>Nothing here yet</b></div>`;
    const lead = s.featured.map(id => items.find(i => i.id === id)).filter(Boolean).slice(0, 3);
    return `${lead.length ? `<div class="gal-lead n${lead.length}">${lead.map((i, n) => heroHTML(i, verb, !n)).join('')}</div>` : ''}
      ${sections(items, categories).map(c => `<section class="gal-sect"><header><div><h3>${esc(c.name)}</h3>${c.blurb ? `<p>${esc(c.blurb)}</p>` : ''}</div>
        ${c.items.length > ON_FRONT ? `<button type="button" class="linkish" data-view-to="${esc(c.id)}" aria-label="See all ${c.items.length} in ${esc(c.name)}">See all ${c.items.length}</button>` : ''}</header>
        ${listHTML(c.items.slice(0, ON_FRONT), verb)}</section>`).join('')}`;
  }
  function navHTML(s) {
    const b = (id, name, icon, n) => `<button type="button" data-view-to="${esc(id)}"${s.view === id && !s.q.trim() ? ' aria-current="true"' : ''}>${icon}<span>${esc(name)}</span>${n ? `<em>${n}</em>` : ''}</button>`;
    const on = s.items.filter(i => i.installed).length;
    return b(DISCOVER, 'Discover', svg(P[DISCOVER])) + sections(s.items, s.categories).map(c => b(c.id, c.name, c.icon ? iconHTML(c) : svg(P.item), c.items.length)).join('')
      + (on ? `<hr>${b(INSTALLED, 'Installed', svg(P[INSTALLED]), on)}` : '');
  }
  const shellHTML = title => `<div class="gal" role="dialog" aria-modal="true" aria-label="${esc(title)}" tabindex="-1">
    <aside class="gal-side"><h2>${esc(title)}</h2><nav class="gal-nav" aria-label="Categories"></nav></aside>
    <div class="gal-main">
      <header class="gal-top"><button type="button" class="gal-back" data-back hidden>${svg(P.back)}<span>${esc(title)}</span></button>
        <label class="gal-search">${svg(P.search, 14)}<input type="search" placeholder="Search ${esc(title.toLowerCase())}" aria-label="Search ${esc(title.toLowerCase())}" autocomplete="off" spellcheck="false"></label>
        <button type="button" class="gal-x" data-close aria-label="Close">${svg(P.close)}</button></header>
      <div class="gal-pages"><div class="gal-page gal-browse"></div><div class="gal-page gal-detail" tabindex="-1" hidden></div></div>
    </div></div>`;
  const detailHTML = item => `<div class="gal-d">
    <header class="gal-d-head"><span class="gal-d-ic">${tile(item, 'lg')}<svg class="gal-ring" viewBox="0 0 96 96" aria-hidden="true"><rect x="3" y="3" width="90" height="90" rx="26" pathLength="100"/><rect class="on" x="3" y="3" width="90" height="90" rx="26" pathLength="100"/></svg><i class="gal-d-mark"></i></span>
      <div><h3>${esc(item.name)}</h3><p>${esc(item.blurb)}</p>${item.tags?.length ? `<div class="gal-tags">${item.tags.map(t => `<span>${esc(t)}</span>`).join('')}</div>` : ''}</div></header>
    <form class="gal-form" novalidate><div class="gal-wait" role="status"><i></i><i></i><i></i><span class="gal-sr">Loading</span></div></form>
    <div class="gal-run" hidden><ol class="gal-steps" aria-live="polite"></ol></div>
    <div class="gal-end" role="status" hidden></div></div>
    <footer class="gal-foot" hidden></footer>`;

  // ── The open gallery (one at a time) ──
  let cur = null;
  // items whose run hasn't settled, "title/id": still going behind a closed gallery, or undoing after Cancel
  const working = new Set();
  const reduced = () => g.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
  const shown = el => el && el.offsetParent !== null;

  // what open returns. A feature may keep it long after its gallery closed, so it must not keep the elements alive
  const handle = held => ({ update: x => { if (held.s) update(held.s, x); }, close: () => { if (held.s) close(); } });

  function open(o) {
    close(true);
    const s = { items: [], categories: [], featured: [], verb: 'Set up', ...o, view: DISCOVER, q: '', job: null, n: 0, back: document.activeElement, held: {} };
    s.held.s = s;
    const ov = s.ov = document.createElement('div');
    ov.className = 'modal-overlay gal-ov';
    ov.style.display = 'flex';
    ov.innerHTML = shellHTML(String(o.title || 'Gallery'));
    const $1 = s.$ = sel => ov.querySelector(sel);
    cur = s;
    paint(s);
    ov.addEventListener('click', e => click(s, e));
    ov.addEventListener('keydown', e => {
      if (above(s)) { if (e.key === ' ' || e.key === 'Enter') e.preventDefault(); return; } // covered: its buttons don't press
      key(s, e);
      if (!(e.metaKey && /^[,1-9]$/.test(e.key))) e.stopPropagation(); // Settings and the tabs still answer
    });
    $1('.gal-search input').addEventListener('input', e => { s.q = e.target.value; paint(s); $1('.gal-browse').scrollTop = 0; });
    // a removed control drops focus on the page behind: the next key brings it back
    s.stray = e => { if (document.activeElement === document.body && !above(s)) { $1('.gal').focus(); key(s, e); } };
    s.leave = () => leave(s);
    document.addEventListener('keydown', s.stray);
    document.addEventListener('hunt:leave', s.leave);
    document.body.appendChild(ov);
    $1('.gal-search input').focus({ preventScroll: true });
    const first = o.pick != null && s.items.find(i => i.id === o.pick);
    if (first) show(s, first);
    return handle(s.held);
  }

  function close(now) {
    const s = cur;
    if (!s) return;
    cur = s.held.s = null;
    s.n++;
    drop(s);
    s.job?.stop();
    document.removeEventListener('keydown', s.stray);
    document.removeEventListener('hunt:leave', s.leave);
    if (now === true || reduced()) s.ov.remove();
    else { s.ov.classList.add('leave'); s.ov.inert = true; setTimeout(() => s.ov.remove(), 170); }
    if (s.back?.isConnected) s.back.focus({ preventScroll: true });
  }
  function update(s, o) {
    Object.assign(s, o);
    if (s.view === INSTALLED ? !s.items.some(i => i.installed) : !sections(s.items, s.categories).some(c => c.id === s.view)) s.view = DISCOVER;
    paint(s);
  }
  function paint(s) {
    s.$('.gal-browse').html = browseHTML(s);
    s.$('.gal-nav').html = navHTML(s);
  }
  // another sheet (a confirm, a form) is over this one: keys are its
  const above = s => [...document.querySelectorAll('.modal-overlay')].some(m => m !== s.ov && shown(m.firstElementChild));

  // true when nothing is going, or you chose to stop it
  async function maySwitch(s) {
    const j = s.job;
    if (!j || j.signal.aborted) return true;
    if (s.asking) return false;
    s.asking = s.ov.inert = true; // Tab stays in the question
    const yes = await confirmDialog(`Stop setting up ${j.name}?`, 'It is still working.', 'Stop', null, true);
    s.asking = false;
    s.ov.inert = cur !== s;
    if (cur !== s) return false;
    // it finished while you decided: show how it ended instead
    if (yes && s.job === j) { j.stop(); return true; }
    (s.$('[data-primary]') || s.$('.gal')).focus({ preventScroll: true });
    return false;
  }
  // ✕, Escape on the front page and a tab switch ask before dropping work that is still going;
  // work that can't be stopped finishes behind the closed gallery and says so
  async function leave(s) { if ((s.job && !s.job.cancel || await maySwitch(s)) && cur === s) close(); }

  function click(s, e) {
    const t = sel => e.target.closest(sel);
    if (e.target === s.ov) { if (!s.item) leave(s); return; } // a stray click never drops a form
    if (t('[data-close]')) return leave(s);
    if (t('[data-back]')) return back(s);
    if (t('[data-clear]')) return clearQ(s);
    const to = t('[data-view-to]'), it = t('[data-item]');
    if (to) return go(s, to.dataset.viewTo);
    if (it) { const item = s.items.find(i => String(i.id) === it.dataset.item); if (item) show(s, item, it); }
  }
  async function go(s, view) {
    if (s.item && !await back(s)) return;
    s.view = view;
    s.q = s.$('.gal-search input').value = '';
    paint(s);
    s.$('.gal-browse').scrollTop = 0;
    if (!reduced()) s.$('.gal-browse').animate?.([{ opacity: 0, transform: 'translateY(6px)' }, { opacity: 1, transform: 'none' }], { duration: 200, easing: 'ease-out' });
    [...s.ov.querySelectorAll('.gal-nav button')].find(b => b.dataset.viewTo === view)?.focus({ preventScroll: true });
  }

  function key(s, e) {
    if (e.defaultPrevented || e.isComposing) return;
    const input = s.$('.gal-search input'), at = document.activeElement, typing = /^(INPUT|TEXTAREA|SELECT)$/.test(at?.tagName) || at?.isContentEditable;
    const eat = () => e.preventDefault();
    if (e.key === 'Escape') { eat(); return s.item ? back(s) : s.q ? clearQ(s) : leave(s); }
    if (e.metaKey && e.key === 'f') { eat(); return find(); }
    if (e.metaKey && e.key === '[') { eat(); if (s.item) back(s); return; }
    if (e.metaKey && e.key === 'Enter' && s.item) { eat(); return s.$('[data-primary]')?.click(); }
    if (e.key === 'Tab') {
      const all = [...s.ov.querySelectorAll('button, input, select, textarea, a[href], summary, [tabindex="0"]')].filter(x => !x.disabled && shown(x) && !x.closest('[inert]'));
      const edge = e.shiftKey ? all[0] : all.at(-1);
      if (at === edge || !s.ov.contains(at) || (e.shiftKey && at === s.$('.gal'))) { eat(); (e.shiftKey ? all.at(-1) : all[0])?.focus(); }
      return;
    }
    if (s.item) return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const dir = { ArrowDown: 'down', ArrowUp: 'up', ArrowLeft: 'left', ArrowRight: 'right' }[e.key];
    const rows = [...s.ov.querySelectorAll('.gal-browse [data-item]')], navs = [...s.ov.querySelectorAll('.gal-nav button')];
    if (e.key === 'Enter' && at === input) { eat(); if (s.q.trim()) rows[0]?.click(); return; }
    if (!dir) { if (!typing && e.key.length === 1 && e.key !== ' ') input.focus(); return; } // typing anywhere searches
    if (typing) { if (dir === 'down') { eat(); rows[0]?.focus(); } return; }
    eat();
    if (navs.includes(at)) {
      if (dir === 'right') return rows[0]?.focus();
      const b = navs[navs.indexOf(at) + { down: 1, up: -1, left: 0 }[dir]];
      return b && b !== at ? go(s, b.dataset.viewTo) : undefined;
    }
    const i = towards(at.getBoundingClientRect(), rows.map(r => r.getBoundingClientRect()), dir);
    const to = rows[i] || (dir === 'up' ? input : dir === 'left' ? s.$('.gal-nav [aria-current]') || navs[0] : null);
    to?.focus({ preventScroll: true });
    to?.scrollIntoView({ block: 'nearest', behavior: reduced() ? 'auto' : 'smooth' });
  }
  function clearQ(s) { s.q = s.$('.gal-search input').value = ''; paint(s); s.$('.gal-search input').focus(); }
  // ⌘F, from here or the menu bar. False when no gallery is open
  function find() {
    if (!cur) return false;
    if (above(cur)) return true;
    const s = cur, input = s.$('.gal-search input');
    if (s.item) back(s).then(ok => { if (ok) input.focus(); }); else { input.focus(); input.select(); }
    return true;
  }

  // ── One item ──
  // the icon travels between the row and the page, so it reads as the same thing
  function fly(from, to) {
    if (reduced() || !from || !to?.animate) return;
    const b = to.getBoundingClientRect();
    if (!b.width || !from.width) return;
    to.animate([{ transform: `translate(${from.left - b.left}px, ${from.top - b.top}px) scale(${from.width / b.width})` }, { transform: 'none' }],
      { duration: 340, easing: 'cubic-bezier(.2,.9,.25,1)' });
  }
  function drop(s) { const f = s.cleanup; s.cleanup = null; if (typeof f === 'function') f(); }

  async function show(s, item, row) {
    const n = ++s.n, d = s.$('.gal-detail'), from = row?.querySelector('.gal-tile')?.getBoundingClientRect();
    s.item = item; s.row = row;
    s.$('.gal-main').style.setProperty('--t', tintOf(item));
    d.innerHTML = detailHTML(item);
    d.scrollTop = 0;
    d.hidden = false;
    s.$('.gal-browse').inert = true;
    s.$('.gal').classList.add('in-detail');
    s.$('[data-back]').hidden = false;
    d.focus({ preventScroll: true });
    fly(from, d.querySelector('.gal-tile'));
    try {
      const r = await s.onPick(item);
      if (n !== s.n || cur !== s) return;
      fill(s, d, r || {});
    } catch (e) {
      if (n === s.n && cur === s) fail(s, d, e, () => show(s, item), 'Back', () => back(s));
    }
  }
  function fill(s, d, r) {
    const f = d.querySelector('.gal-form'), foot = d.querySelector('.gal-foot'), p = r.primary;
    f.innerHTML = r.html || '';
    foot.innerHTML = `<div class="gal-acts">${(r.actions || []).map((a, i) => `<button type="button" class="gal-act${a.danger ? ' danger' : ''}" data-act="${i}">${esc(a.label)}</button>`).join('')}</div>
      <span class="gal-note" aria-live="polite">${esc(r.note)}</span>${p ? `<button type="button" class="btn-primary" data-primary>${esc(p.label)}</button>` : ''}`;
    foot.hidden = !(p || r.actions?.length || r.note);
    const btn = foot.querySelector('[data-primary]'), note = foot.querySelector('.gal-note');
    let base = r.note || '';
    const ui = {
      ready(why) { if (btn) btn.disabled = !!why; note.textContent = why || base; note.classList.toggle('why', !!why); },
      label(t) { if (btn) btn.textContent = t; },
      note(t) { base = t || ''; if (!btn?.disabled) note.textContent = base; },
    };
    const id = `${s.title}/${s.item.id}`, name = s.item.name;
    // one thing at a time per item: Save and Remove never overlap
    const busy = () => working.has(id) && (showToast(`${name} is still finishing. Try again in a moment`, 'info'), true);
    const go = () => {
      if (!btn || btn.disabled || s.job || busy()) return;
      if (f.reportValidity()) run(s, d, f, p);
    };
    f.onsubmit = e => { e.preventDefault(); go(); };
    if (btn) btn.onclick = go;
    foot.querySelectorAll('[data-act]').forEach(b => { b.onclick = async () => {
      if (busy()) return;
      const n = s.n;
      b.disabled = true;
      working.add(id);
      try { await r.actions[+b.dataset.act].run(f, ui); } catch (e) { if (n === s.n && cur === s) { note.textContent = message(e); note.classList.add('why'); } else showToast(message(e), 'warn'); }
      working.delete(id);
      b.disabled = false;
    }; });
    drop(s);
    s.cleanup = r.mount?.(f, ui);
  }
  // the done page's buttons. A main that has neither a web address nor a run is left out
  function doneHTML(main) {
    const link = /^https?:\/\//i.test(main?.href || '');
    if (!link && !main?.run) return '<button type="button" class="btn-primary" data-primary data-done>Done</button>';
    return `<button type="button" class="btn-cancel" data-done>Done</button>${link ? `<a class="btn-primary" data-primary href="${esc(main.href)}" target="_blank" rel="noopener">${esc(main.label)}</a>`
      : `<button type="button" class="btn-primary" data-primary>${esc(main.label)}</button>`}`;
  }
  const message = e => String(e?.message || e || 'Something went wrong');

  async function run(s, d, f, p) {
    const item = s.item, ac = new AbortController(), box = d.querySelector('.gal-d'), foot = d.querySelector('.gal-foot');
    const out = d.querySelector('.gal-steps'), ring = d.querySelector('.gal-ring .on'), t0 = Date.now();
    const j = s.job = { name: item.name, signal: ac.signal, cancel: p.cancel !== false, stop: () => { if (j.cancel) ac.abort(new DOMException('Cancelled', 'AbortError')); } };
    const n = s.n, live = () => cur === s && s.n === n, id = `${s.title}/${item.id}`;
    working.add(id);
    const saved = [...foot.childNodes];
    // the form stays in the page: a failure or Cancel goes back to what you typed
    const phase = k => { box.dataset.phase = k; f.hidden = k !== 'form'; d.querySelector('.gal-run').hidden = k !== 'run'; d.querySelector('.gal-end').hidden = k !== 'end' && k !== 'bad'; };
    const toForm = () => { phase('form'); foot.replaceChildren(...saved); foot.hidden = false; };
    phase('run');
    d.scrollTop = 0;
    foot.innerHTML = `<span class="gal-note gal-clock"></span>${j.cancel ? '<button type="button" class="btn-cancel" data-cancel>Cancel</button>' : ''}`;
    const cancel = foot.querySelector('[data-cancel]');
    if (cancel) cancel.onclick = () => { j.stop(); cancel.disabled = true; cancel.textContent = 'Cancelling…'; };
    const clock = setInterval(() => { const n = Math.floor((Date.now() - t0) / 1000); if (live() && n > 2) foot.querySelector('.gal-clock').textContent = `${Math.floor(n / 60)}:${String(n % 60).padStart(2, '0')}`; }, 1000);
    let steps = [];
    const progress = (text, fraction) => {
      if (!live() || box.dataset.phase !== 'run') return;
      steps = addStep(steps, text);
      const known = Number.isFinite(fraction);
      box.classList.toggle('busy', !known);
      if (known) ring.style.strokeDashoffset = 100 - Math.max(0, Math.min(1, fraction)) * 100; else ring.style.strokeDashoffset = '';
      out.html = steps.map((t, i) => `<li${i < steps.length - 1 ? ' class="ok"' : ' class="now"'}><i>${i < steps.length - 1 ? svg(P.tick, 11, 3.2) : ''}</i><span>${esc(t)}</span></li>`).join('');
      out.lastElementChild?.scrollIntoView({ block: 'nearest' });
    };
    progress('Starting');
    let res, err;
    try { res = await p.run(f, progress, ac.signal); } catch (e) { err = e || new Error('Something went wrong'); }
    clearInterval(clock);
    const here = live();
    working.delete(id);
    if (s.job === j) s.job = null;
    const cancelled = err && ac.signal.aborted && (err === ac.signal.reason || err.name === 'AbortError');
    // the gallery was closed meanwhile: say how it ended
    if (!here) { if (err && !cancelled) showToast(`${item.name}: ${message(err)}`, 'warn'); else if (!err) showToast(res?.title || `${item.name} is ready`); return; }
    box.classList.remove('busy');
    ring.style.strokeDashoffset = '';
    if (cancelled) { toForm(); showToast('Cancelled', 'info'); d.focus({ preventScroll: true }); return; }
    if (err) return fail(s, d, err, () => { toForm(); run(s, d, f, p); }, 'Change settings', () => { toForm(); d.focus({ preventScroll: true }); }, phase);
    phase('end');
    d.querySelector('.gal-d-mark').innerHTML = svg(P.tick, 16, 3.4);
    d.querySelector('.gal-end').innerHTML = `<h4>${esc(res?.title || `${item.name} is ready`)}</h4>${res?.text ? `<p>${esc(res.text)}</p>` : ''}`;
    const acts = res?.actions || [], main = res?.main;
    foot.innerHTML = `<div class="gal-acts">${acts.map((a, i) => `<button type="button" class="gal-act" data-act="${i}">${esc(a.label)}</button>`).join('')}</div>${doneHTML(main)}`;
    const press = (b, run) => { let on = false; b.onclick = async () => { if (on) return; on = true; try { await run(); } catch (e) { showToast(message(e), 'warn'); } on = false; }; };
    foot.querySelectorAll('[data-act]').forEach(b => press(b, () => acts[+b.dataset.act].run()));
    const own = foot.querySelector('button[data-primary]:not([data-done])');
    if (own) press(own, () => main.run());
    foot.querySelector('[data-done]').onclick = () => back(s);
    if (!above(s)) foot.querySelector('[data-primary]').focus({ preventScroll: true });
  }
  function fail(s, d, e, retry, other, otherRun, phase) {
    const box = d.querySelector('.gal-d'), end = d.querySelector('.gal-end'), foot = d.querySelector('.gal-foot');
    if (phase) phase('bad'); else { box.dataset.phase = 'bad'; d.querySelector('.gal-form').hidden = true; end.hidden = false; }
    d.querySelector('.gal-d-mark').innerHTML = svg(P.warn, 16, 3.2);
    end.innerHTML = `<h4>That didn’t work</h4><pre>${esc(message(e))}</pre>`;
    foot.hidden = false;
    foot.innerHTML = `<div class="gal-acts"></div><button type="button" class="btn-cancel" data-other>${esc(other)}</button><button type="button" class="btn-primary" data-primary>Retry</button>`;
    foot.querySelector('[data-other]').onclick = otherRun;
    foot.querySelector('[data-primary]').onclick = retry;
    if (!above(s)) foot.querySelector('[data-primary]').focus({ preventScroll: true });
  }

  // true once the list is showing; false when work is still going and you chose to stay
  async function back(s) {
    if (s.job && !s.job.cancel) { showToast(`Still setting up ${s.job.name}`, 'info'); return false; }
    if (!await maySwitch(s)) return false;
    s.job = null; // a cancelled run finishes undoing on its own; `working` holds the item until then
    const d = s.$('.gal-detail'), from = d.querySelector('.gal-tile')?.getBoundingClientRect();
    s.n++;
    drop(s);
    s.item = null;
    d.hidden = true;
    d.replaceChildren();
    s.$('.gal-browse').inert = false;
    s.$('.gal').classList.remove('in-detail');
    s.$('[data-back]').hidden = true;
    const row = s.row?.isConnected ? s.row : null;
    (row || s.$('.gal-search input')).focus({ preventScroll: true });
    fly(from, row?.querySelector('.gal-tile'));
    return true;
  }

  const api = { open, close: () => close(), find, back: () => { if (cur?.item && !above(cur)) back(cur); } };
  if (typeof module !== 'undefined') module.exports = { search, sections, addStep, towards, tintOf, browseHTML, navHTML, doneHTML };
  else g.HuntGallery = api;
})(typeof window !== 'undefined' ? window : globalThis);
