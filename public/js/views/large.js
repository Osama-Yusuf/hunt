// Storage → Large files (sources/storage/large.rs): the biggest files on the disk, any kind, from
// the map's own scan. A row shows its picture and facts beside the list; Hunt's bin takes what goes.
(function () {
  const ICON = {
    video: '<rect x="2" y="5" width="14" height="14" rx="2.5"/><path d="m16 10.5 6-3.5v10l-6-3.5"/>',
    audio: '<path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/>',
    image: '<rect x="3" y="3" width="18" height="18" rx="2.5"/><circle cx="8.5" cy="8.5" r="1.7"/><path d="m21 15-5-5L5 21"/>',
    archive: '<rect x="3" y="4" width="18" height="5" rx="1.5"/><path d="M5 9v9a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9M10 13h4"/>',
    disk: '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="2.5"/><path d="M12 6a6 6 0 0 1 6 6"/>',
    other: '<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>',
  };
  const KINDS = { video: 'Video', audio: 'Audio', image: 'Images', archive: 'Archives', disk: 'Disk images', other: 'Other' };
  const ONE = { video: 'Video', audio: 'Audio', image: 'Image', archive: 'Archive', disk: 'Disk image', other: 'File' };
  const AGES = [[0, 'Any age'], [30, 'Older than a month'], [182, 'Older than 6 months'], [365, 'Older than a year'], [730, 'Older than 2 years']];
  const SIZES = [[0, 'Any size'], [1e8, 'Over 100 MB'], [1e9, 'Over 1 GB'], [1e10, 'Over 10 GB']];
  const SORTS = [['size', 'Largest first'], ['old', 'Oldest first'], ['new', 'Newest first'], ['name', 'Name']];
  const X = '<path d="M18 6 6 18M6 6l12 12"/>', LOCK = '<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>';
  const EYE = '<path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/>';
  const FOLDER = '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>';
  const TRASH = '<polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6m5 0V4a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v2"/>';
  const icon = (k, n = 16) => viewIcon(ICON[k] || ICON.other, n);
  const events = Live.listeners();
  const fresh = () => ({ kind: '', age: 0, min: 0, folder: '', sort: 'size', limit: 100 });

  let el = null, opts = {}, data = null, error = '', f = fresh(), seq = 0, current = '', searchTimer = null, scanKey = '';
  const picked = new Map(); // path → row, across pages and filters

  const query = () => (document.getElementById('searchInput')?.value || '').trim();
  const tilde = p => tildify(p);
  const dir = p => tilde(p.slice(0, p.lastIndexOf('/')) || '/');
  const held = () => new Set((window.HuntBin?.held() || []).map(i => i.path));
  const rows = () => { const out = held(); return (data?.files || []).filter(r => !out.has(r.path)); };
  const row = p => rows().find(r => r.path === p);
  const age = t => { const d = (Date.now() - t) / 864e5; return d < 1 ? 'today' : d < 2 ? 'yesterday' : d < 46 ? `${Math.round(d)} days ago` : d < 365 ? `${Math.round(d / 30.4)} months ago` : `${(d / 365).toFixed(1).replace('.0', '')} year${d < 380 ? '' : 's'} ago`; };
  const filtered = () => f.kind || f.age || f.min || f.folder || query();
  // which previews loaded and which can't: a repaint keeps the one and doesn't ask for the other again
  const seen = new Map();
  const thumbKey = (r, big) => `${r.path}|${r.mtime}${big || ''}`;
  const thumb = (r, big) => ['video', 'image'].includes(r.kind) && !opts.state().demo && seen.get(thumbKey(r, big)) !== false
    ? `<img decoding="async" loading="lazy" alt="" data-thumb="${esc(thumbKey(r, big))}" src="/api/file-thumb?path=${encodeURIComponent(r.path)}&t=${r.mtime}${big || ''}" onload="HuntLarge.thumb(this, true)" onerror="HuntLarge.thumb(this, false)">` : '';
  const shown = (r, big) => seen.get(thumbKey(r, big)) ? ' img' : '';

  const scanned = () => { const s = opts.state().scan; return `${opts.volume()}:${s?.at || 0}:${s?.scanned || 0}`; };
  async function load() {
    if (!el) return;
    const n = ++seq, { volume, state } = opts;
    scanKey = scanned();
    if (!state().scan?.at) { data = null; return paint(); }
    let failed = '';
    const r = await sourceAction('storage', 'large', { ...f, q: query(), volume: volume() }, m => { failed = m; });
    if (n !== seq || !el) return;
    error = failed;
    if (r) data = r;
    // a page of files that are gone or in the bin: the next one
    if (r && !rows().length && r.limit < r.count) { f.limit = r.limit + 200; return load(); }
    if (!row(current)) current = rows()[0]?.path || '';
    paint();
  }

  // ── drawing ──
  const select = (key, label, list) => `<select class="filter-select" data-lf="${key}" aria-label="${label}">${list.map(([v, t]) => `<option value="${esc(v)}"${String(f[key]) === String(v) ? ' selected' : ''}>${esc(t)}</option>`).join('')}</select>`;
  function paint() {
    if (!el) return;
    const s = opts.state();
    if (!data) {
      el.html = error ? emptyHero({ title: "Couldn't list your files", icon: icon('other', 26), text: error, act: ['Try again', 'HuntLarge.refresh(true)'] })
        : s.scan?.running ? '<div class="st-clean-empty"><div class="st-radar"></div><p>Finding your largest files…</p></div>'
          : !s.scan?.at ? emptyHero({ title: 'Find what takes the most space', icon: icon('video', 26), text: 'One scan lists the largest videos, disk images, archives and everything else, biggest first. Reading the disk takes about half a minute; nothing changes.', act: ['Scan', 'HuntLarge.scan()'] })
            : '<div class="un-loading"><span class="un-spin"></span><b>Listing your files…</b></div>';
      return;
    }
    const list = rows(), k = data.kinds, all = Object.values(k).reduce((a, x) => ({ count: a.count + x.count, bytes: a.bytes + x.bytes }), { count: 0, bytes: 0 });
    const chip = (id, name, x) => `<button class="lf-chip" data-lf-kind="${id}" aria-pressed="${f.kind === id}" ${!x.count && f.kind !== id ? 'disabled' : ''} ${id ? `style="--k:var(--lf-${id})"` : ''}>${id ? icon(id, 14) : ''}<span>${name}</span><b>${x.count ? fmtBytes(x.bytes, true) : '0'}</b></button>`;
    const folders = [['', 'Every folder'], ...data.folders.map(x => [x.path, `${tilde(x.path)} · ${fmtBytes(x.bytes, true)}`])];
    if (f.folder && !folders.some(x => x[0] === f.folder)) folders.splice(1, 0, [f.folder, tilde(f.folder)]);
    const typing = document.activeElement?.id === 'lfRows';
    el.html = `${window.HuntCompress?.queue() || ''}
      <div class="lf-mix" aria-hidden="true">${Object.keys(KINDS).map(x => k[x].bytes ? `<i class="${!f.kind || f.kind === x ? 'on' : ''}" style="flex:${k[x].bytes};--k:var(--lf-${x})"></i>` : '').join('') || '<i style="flex:1"></i>'}</div>
      <div class="lf-chips" role="group" aria-label="Kind of file">${chip('', 'All', all)}${Object.entries(KINDS).map(([id, n]) => chip(id, n, k[id])).join('')}</div>
      <div class="lf-filters">${select('folder', 'Folder', folders)}${select('age', 'Age', AGES)}${select('min', 'Size', SIZES)}${filtered() ? '<button class="hbtn ghost" data-lf-act="reset">Clear filters</button>' : ''}<span class="lf-gap"></span>${select('sort', 'Sort', SORTS)}</div>
      ${error ? `<div class="un-note"><span>${esc(error)}</span><button class="hbtn" data-lf-act="retry">Try again</button></div>` : ''}
      ${list.length ? `<div class="lf-main"><section class="st-list lf-list" aria-label="Largest files">${head(list)}<div role="listbox" aria-label="Files" tabindex="0" id="lfRows" aria-activedescendant="${row(current) ? 'lf-' + list.indexOf(row(current)) : ''}">${list.map(line).join('')}</div>
          ${data.count > data.files.length && data.limit < data.count ? `<button class="lf-more" data-lf-act="more">Show more <span>${(data.count - data.limit).toLocaleString()} left</span></button>` : ''}</section>
        <aside class="st-list lf-info" aria-label="Selected file">${info(row(current))}</aside></div>`
        : filtered() ? emptyMatch('files', 'Clear filters', 'HuntLarge.reset()') : emptyHero({ tone: 'green', title: 'No large files', icon: icon('other', 26), text: 'Nothing of 1 MB or more in what the scan could read.' })}
      <p class="st-fine lf-fine">${data.partial ? 'This scan is from an older Hunt: scan again for the full list. ' : 'The 1,000 largest files of each kind. '}Files inside apps, photo libraries and build folders aren't listed one by one: the Map counts them whole.${s.fda === false && !s.demo ? ' Desktop, Documents and Downloads need Full Disk Access. <button class="link-btn" data-act="fda">Grant</button>' : ''}</p>`;
    if (typing) el.querySelector('#lfRows')?.focus({ preventScroll: true }); // a repaint blurs what it changes
  }
  function head() {
    const n = picked.size, bytes = [...picked.values()].reduce((a, r) => a + r.size, 0);
    if (!n) return `<div class="st-list-head lf-head"><span>${data.count.toLocaleString()} file${data.count === 1 ? '' : 's'}</span><b>${fmtBytes(data.bytes)}</b></div>`;
    const off = opts.state().demo ? 'disabled title="Disabled in demo"' : '';
    return `<div class="st-list-head lf-head on"><span><b>${n} picked</b> <i>${fmtBytes(bytes)}</i></span><button class="hbtn ghost" data-lf-act="none">Clear</button>${window.HuntCompress?.bulk([...picked.values()], off) || ''}<button class="hbtn" data-lf-act="binAll" ${off || ([...picked.values()].every(r => r.lock) ? 'disabled title="None of these can be moved"' : '')}>${viewIcon(TRASH, 14)}Add to the bin</button></div>`;
  }
  function line(r, i) {
    const on = r.path === current;
    return `<div class="lf-row${on ? ' on' : ''}" role="option" id="lf-${i}" aria-selected="${on}" data-key="${esc(r.path)}" data-lf-row="${esc(r.path)}" style="--k:var(--lf-${r.kind})">
      <input type="checkbox" class="lf-check" tabindex="-1" data-lf-pick="${esc(r.path)}" ${picked.has(r.path) ? 'checked' : ''} aria-label="Pick ${esc(r.name)}">
      <span class="lf-th${shown(r)}">${icon(r.kind, 18)}${thumb(r)}</span>
      <span class="lf-name"><b title="${esc(r.name)}">${esc(r.name)}</b><span title="${esc(r.path)}">${esc(dir(r.path))}</span></span>
      <span class="lf-tags">${window.HuntCompress?.tag(r) || ''}${r.shared ? '<em title="Another copy or name shares its space on disk, so removing this one frees nothing">Shared</em>' : ''}${r.lock ? `<em class="lk" title="${esc(r.lock)}">${viewIcon(LOCK, 11)}</em>` : ''}</span>
      <span class="lf-age">${age(r.mtime)}</span><b class="lf-size">${fmtBytes(r.size)}</b></div>`;
  }
  function info(r) {
    if (!r) return '<p class="lf-none">Pick a file to see it here.</p>';
    const demo = opts.state().demo, off = demo ? 'disabled title="Disabled in demo"' : '';
    return `<div class="lf-hero${shown(r, '&big=1')}" style="--k:var(--lf-${r.kind})" data-key="${esc(r.path)}">${icon(r.kind, 40)}${thumb(r, '&big=1')}</div>
      <div class="lf-facts"><h3 title="${esc(r.name)}">${esc(r.name)}</h3>
        <div class="lf-big">${fmtBytes(r.size)}</div>
        ${window.HuntCompress?.action(r, off) || ''}
        <dl><dt>Kind</dt><dd>${ONE[r.kind]}${r.name.includes('.') ? ` · ${esc(r.name.split('.').pop().toUpperCase().slice(0, 8))}` : ''}</dd>
          <dt>Changed</dt><dd>${new Date(r.mtime).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })}</dd>
          ${window.HuntCompress?.facts(r) || ''}
          <dt>Where</dt><dd><button class="link-btn" data-lf-act="folder" title="Show only files in ${esc(dir(r.path))}">${esc(dir(r.path))}</button></dd></dl>
        ${r.shared ? '<p class="lf-why">Another copy or name shares its space, so removing only this one frees nothing.</p>' : ''}
        ${r.lock ? `<p class="lf-why">${esc(r.lock)}.</p>` : ''}
        <div class="lf-acts">
          <button class="hbtn" data-lf-act="look" ${off || 'title="Quick Look (Space)"'}>${viewIcon(EYE, 14)}Quick Look</button>
          <button class="hbtn" data-lf-act="reveal" ${off}>${viewIcon(FOLDER, 14)}Show in Finder</button>
          <button class="hbtn danger" data-lf-act="bin" ${off || (r.lock ? `disabled title="${esc(r.lock)}"` : 'title="Collects it in the bin. Nothing moves until you review"')}>${viewIcon(TRASH, 14)}Add to the bin</button></div></div>`;
  }

  // ── acting ──
  const set = change => { f = { ...f, limit: 100, ...change }; load(); };
  const bin = r => { if (r && !r.lock && !opts.state().demo) window.HuntBin?.add({ path: r.path, name: r.name, size: r.shared ? 0 : r.size, color: `var(--lf-${r.kind})` }); };
  function choose(path, scroll) {
    if (!path) return;
    current = path; paint();
    if (scroll) el.querySelector('.lf-row.on')?.scrollIntoView({ block: 'nearest' });
  }
  const pick = r => { if (!r) return; picked.has(r.path) ? picked.delete(r.path) : picked.set(r.path, r); paint(); };
  async function act(a) {
    const r = row(current);
    if (a === 'reset') HuntLarge.reset();
    else if (a === 'retry') load();
    else if (a === 'more') { f.limit = data.limit + 200; load(); }
    else if (a === 'none') { picked.clear(); paint(); }
    else if (a === 'folder' && r) set({ folder: r.path.slice(0, r.path.lastIndexOf('/')) || '/' });
    else if (a === 'bin') bin(r);
    else if (a === 'binAll') { for (const x of picked.values()) bin(x); picked.clear(); paint(); }
    else if ((a === 'look' || a === 'reveal') && r && !opts.state().demo) sourceAction('storage', a, { path: r.path, volume: opts.volume() });
  }
  function onClick(e) {
    const t = e.target, a = t.closest('[data-lf-act]'), k = t.closest('[data-lf-kind]'), r = t.closest('[data-lf-row]');
    if (window.HuntCompress?.click(e, row(current), [...picked.values()])) return;
    if (t.matches('[data-lf-pick]')) return pick(row(t.dataset.lfPick) || picked.get(t.dataset.lfPick));
    if (a) act(a.dataset.lfAct);
    else if (k) set({ kind: f.kind === k.dataset.lfKind ? '' : k.dataset.lfKind });
    else if (r) { choose(r.dataset.lfRow); el.querySelector('#lfRows')?.focus({ preventScroll: true }); }
  }
  function onKey(e) {
    if (e.target.id !== 'lfRows' || e.metaKey || e.ctrlKey || e.altKey) return;
    const list = rows(), i = list.findIndex(r => r.path === current);
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: list.length - 1 }[e.key];
    if (to != null) choose(list[Math.max(0, Math.min(list.length - 1, to))]?.path, true);
    else if (e.key === ' ') act('look');
    else if (e.key === 'x') pick(list[i]);
    else if (e.key === 'Backspace' || e.key === 'Delete') bin(list[i]);
    else return;
    e.preventDefault(); e.stopPropagation();
  }

  window.HuntLarge = {
    // opts: volume() the disk picked, state() the storage source, reload() after a move
    show(host, o) {
      if (el !== host) {
        this.unmount(); el = host; opts = o;
        events.on(el, 'click', onClick);
        events.on(el, 'keydown', onKey);
        events.on(el, 'change', e => { const k = e.target.dataset.lf; if (k) set({ [k]: ['age', 'min'].includes(k) ? Number(e.target.value) : e.target.value }); });
        // drag a row onto the bin, as on the map
        events.on(el, 'mousedown', e => {
          const r = row(e.target.closest('[data-lf-row]')?.dataset.lfRow);
          if (!r || r.lock || opts.state().demo || opts.volume() || e.target.matches('input')) return;
          window.HuntBin?.drag(e, { path: r.path, name: r.name, size: r.shared ? 0 : r.size, color: `var(--lf-${r.kind})` });
        });
        events.on(window, 'hunt-bin-change', () => { for (const p of held()) picked.delete(p); if (!row(current)) current = rows()[0]?.path || ''; data?.files.length && !rows().length ? load() : paint(); });
      }
      window.HuntBin?.mount(host.parentElement, { onDone: () => opts.reload() });
      paint(); load();
    },
    unmount(keepDOM = false) {
      seq++; clearTimeout(searchTimer); events.clear();
      if (!keepDOM) { data = null; error = ''; picked.clear(); f = fresh(); el?.replaceChildren(); }
      el = null;
    },
    // a new scan, a clean or another disk: the list again. Without `force`, only when the scan changed
    refresh(force) {
      if (!el) return;
      if (force || scanKey !== scanned()) load(); else paint(); // the queue moves with every message
    },
    clear() { data = null; scanKey = ''; f = fresh(); current = ''; picked.clear(); seq++; },
    repaint: () => paint(),
    thumb(img, ok) { if (seen.size > 2000) seen.clear(); seen.set(img.dataset.thumb, ok); ok ? img.parentNode.classList.add('img') : img.remove(); },
    unpick() { picked.clear(); paint(); },
    reset() { document.getElementById('clearBtn')?.click(); set(fresh()); },
    scan() { opts.scan(); },
    search() { if (!el) return; clearTimeout(searchTimer); searchTimer = setTimeout(() => { f.limit = 100; load(); }, 180); },
  };
})();
