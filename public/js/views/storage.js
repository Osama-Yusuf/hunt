// Storage tab: what fills the disk and what can go (sources/storage.rs).
// Map: every folder as rings (sunburst) or boxes (treemap), click to zoom in, center to zoom out.
// Large files: the biggest files of any kind (large.js).
// Clean: what can go, grouped, each with its exact path or command and what happens after.
// Nothing runs until Review shows the whole plan and you press Clean.
(function () {
  class CleanProgress {
    constructor(total) {
      this.total = total;
      this.n = this.freed = this.failed = this.skipped = 0;
      this.stopRequested = this.stopped = this.done = false;
    }
    skip(picked) {
      if (picked && !this.stopRequested) return false;
      this.skipped++;
      if (picked) this.stopped = true;
      return true;
    }
    finishStep(index, how, result) {
      if (result?.stopped) {
        this.stopped = this.stopRequested = true;
        return;
      }
      this.n = index + 1;
      if (!result) this.failed++;
      else this.freed += how === 'delete' ? Math.max(result.freed || 0, result.size || 0) : result.freed || 0;
    }
    get label() {
      if (this.done) {
        if (this.stopped) return 'Stopped';
        return this.failed ? 'Finished with errors' : 'Cleaned';
      }
      return this.stopRequested ? 'Stopping…' : `Cleaning ${Math.min(this.n + 1, this.total)} of ${this.total}`;
    }
    get fraction() { return this.done ? 1 : this.n / this.total; }
    // the Trash still holds what's moved there: only the rest comes back now
    static estimate(items) { return items.reduce((a, i) => i.how === 'trash' ? a : a + i.size, 0); }
    projection(free, capacity, estimate) {
      const gain = this.done ? this.freed : estimate;
      return { freeAfter: free + gain, gainPercent: gain / capacity * 100 };
    }
  }
  // the disk picker: every listed disk with its kind and free/total, shown even with one disk
  const VOL_KIND = { internal: 'Internal', external: 'External', removable: 'Removable', network: 'Network', folder: 'Folder' };
  const volKind = v => v.kind || (v.boot ? 'internal' : 'external');
  const volIcon = v => ({ network: 'net', external: 'ext', removable: 'ext', folder: 'folder' })[volKind(v)] || 'disk';
  const FOLDER = '#folder'; // the picker's "Scan a folder…" entry, never a real path
  const volOptions = (list, esc, demo) => list.map(v =>
    `<option value="${esc(v.path)}">${esc(v.name)} · ${v.boot && v.encrypted ? 'Encrypted startup disk' : VOL_KIND[volKind(v)] || 'External'}</option>`).join('')
    + (demo ? '' : `<option value="${FOLDER}">Scan a folder…</option>`);
  // free/total sits beside the picker, so a refresh never rewrites an open list
  const volSpace = (v, fmtBytes) => v?.kind === 'folder' ? `${fmtBytes(v.host.free)} free on ${v.host.name}` : v?.total ? `${fmtBytes(v.free)} free of ${fmtBytes(v.total)}` : '';
  const about = (n, fmtBytes) => n > 0 ? 'about ' + fmtBytes(n) : fmtBytes(0);
  // snapshots and purgeable space as their own lines; anything estimated says "about"
  function systemLines(s, fmtBytes) {
    const snap = s.hidden?.snapshots || {}, lines = [];
    lines.push({ key: 'snapshots', title: 'Time Machine local snapshots' + (snap.count == null ? '' : ` (${snap.count})`),
      size: snap.measured ? about(snap.measuredBytes, fmtBytes) : snap.count === 0 ? fmtBytes(0) : 'Size unknown' });
    if (s.disk?.purgeable > 0) lines.push({ key: 'purgeable', title: 'Purgeable space', size: about(s.disk.purgeable, fmtBytes) });
    return lines;
  }
  // folders skipped without Full Disk Access: a count, never a silent 0
  // hidden after "Not now", and after Grant until the next scan
  const accessCount = (s, choice) => s.fda !== false || choice === 'no' || choice && choice === 'grant:' + s.scan?.at ? 0 : s.hidden?.folders?.home?.count || 0;
  if (typeof module !== 'undefined' && module.exports) { module.exports = Object.assign(CleanProgress, { volOptions, FOLDER, volIcon, volSpace, systemLines, accessCount }); return; }

  const view = document.getElementById('storageView');
  // another disk picked in the hero: only its used, free and map. Kept for this session only, never saved
  let vol = null, folder = null, vols = [], volsAt = 0, volsSeq = 0, fdaChoice = null;
  try { fdaChoice = localStorage.getItem('hunt:storage-fda-pill'); } catch {}
  const S = () => {
    const s = Hunt.sourceData.storage || {}, v = vol && roots().find(x => x.path === vol);
    if (!v) return s;
    const scan = s.vol?.path === vol ? s.vol.scan : {};
    if (v.kind === 'folder') { // its own size, walked so far or scanned; no free space of its own
      const size = scan.scanned ?? scan.bytes ?? 0;
      // folders skipped without Full Disk Access feed the same "need Full Disk Access" line
      return { demo: s.demo, home: s.home, fda: s.fda, hidden: { snapshots: {}, folders: { home: { count: s.vol?.path === vol ? s.vol.skipped || 0 : 0 } } },
        disk: { total: Math.max(size, 1), free: 0, data: size, folder: true }, scan };
    }
    return { demo: s.demo, home: s.home, disk: { total: v.total, free: v.free, data: v.used ?? v.total - v.free }, scan };
  };
  const atRoot = p => p === '/' || p === vol;
  // the listed disks, then a picked folder with its disk's space
  // the listed disks, then a picked folder; its disk's free space from the live list when listed
  const BOOT = { name: 'Macintosh HD', path: '/', boot: true };
  let memo = {};
  const roots = () => {
    if (memo.vols !== vols || memo.folder !== folder) {
      const host = folder && (vols.find(v => v.path === folder.host.path) || folder.host);
      // a folder on a listed disk's own mount stands in for that disk: one option, the one scanned
      // no list yet (slow or failed ask): the startup disk still shows, so a picked folder never stands alone
      const h = folder?.host, base = vols.length ? vols : h?.path === '/' ? [{ ...h, boot: true }] : [BOOT, ...(h ? [h] : [])];
      memo = { vols, folder, list: folder ? [...base.filter(v => v.path !== folder.path), { ...folder, host }] : base };
    }
    return memo.list;
  };
  const rootName = () => roots().find(v => v.path === (vol || '/'))?.name || BOOT.name;
  const svg = viewIcon;
  const I = {
    sun: svg('<circle cx="12" cy="12" r="3"/><path d="M12 3a9 9 0 0 1 9 9h-5"/><path d="M12 21a9 9 0 0 1-9-9h5"/>'),
    tree: svg('<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M12 3v18M12 12h9M3 9h9"/>'),
    scan: svg('<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><polyline points="21 3 21 8 16 8"/>'),
    stop: svg('<rect x="6" y="6" width="12" height="12" rx="2"/>'),
    spark: svg('<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/>'),
    lock: svg('<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>'),
    disk: svg('<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M3 14h18M7 17h.01"/>'),
    ext: svg('<path d="M9 2h6v6H9zM7 8h10v12a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2z"/>'),
    folder: svg('<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>'),
    net: svg('<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>'),
    clock: svg('<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>'),
    builds: svg('<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.8-3.8a6 6 0 0 1-7.9 7.9l-6.9 6.9a2.1 2.1 0 0 1-3-3l6.9-6.9a6 6 0 0 1 7.9-7.9z"/>'),
    caches: svg('<path d="M21 16V8a2 2 0 0 0-1-1.7l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.7l7 4a2 2 0 0 0 2 0l7-4a2 2 0 0 0 1-1.7z"/><path d="m3.3 7 8.7 5 8.7-5M12 22V12"/>'),
    apps: svg('<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>'),
    xcode: svg('<path d="m18 16 4-4-4-4M6 8l-4 4 4 4M14.5 4l-5 16"/>'),
    docker: svg('<path d="M22 12.5c-.6-.4-2-.6-3-.3-.2-1.2-.9-2.2-1.8-2.9l-.4-.3-.3.4c-.6.8-.8 2.1-.7 3.1H2.5c-.3 2.5.6 5.5 3.5 6.9 2.5 1.2 6.6 1 9.8-1.2 1.8-1.3 3-3.2 3.6-5 1.4 0 2.3-.4 2.6-.7z"/><path d="M5 9h3v3H5zM8 9h3v3H8zM11 9h3v3h-3zM8 6h3v3H8z"/>'),
    trash: svg('<polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6m5 0V4a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v2"/>'),
    term: svg('<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>'),
    gone: svg('<path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14"/><path d="m10 11 4 4m0-4-4 4"/>'),
    check: svg('<polyline points="20 6 9 17 4 12"/>', 14),
    up: svg('<polyline points="15 18 9 12 15 6"/>', 14),
  };
  // what the demo server refuses (server.rs guard): shown disabled, never sent
  const DEMO_TIP = 'Disabled in demo';
  const demoOff = () => S().demo ? ` disabled title="${DEMO_TIP}"` : '';
  const GROUPS = {
    leftovers: ['Interrupted cleans', 'Folders left behind by an earlier clean'],
    builds: ['Project build folders', 'node_modules, target and other folders a project rebuilds'],
    caches: ['Package caches', 'What npm, Homebrew, pip and friends downloaded once'],
    xcode: ['Xcode', 'Build data, old device support and simulator leftovers'],
    apps: ['App caches', 'Caches apps refill as they need them'],
    docker: ['Docker', 'Images no container uses and the build cache'],
  };
  const HOW = {
    delete: ['Deleted', 'They come back on their own when needed', I.gone],
    command: ['Cleaned by its own tool', 'Hunt runs exactly these commands', I.term],
    trash: ['Moved to the Trash', 'Put Back from the Trash if you change your mind', I.trash],
  };

  let ui = { mode: 'sun', pane: 'map' };
  try { ui = { ...ui, ...JSON.parse(localStorage.getItem('hunt:storage')) }; } catch {}
  // on another disk the pane saved is the one you left the startup disk on
  let bootPane = null;
  const save = () => { try { localStorage.setItem('hunt:storage', JSON.stringify(vol ? { ...ui, pane: bootPane } : ui)); } catch {} };

  let hiddenOpen = false, thinning = false, mapHidden;
  const GB = 1e9;
  const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const ago = ms => { const d = ms / 864e5; return d < 1 ? 'today' : d < 2 ? 'yesterday' : d < 30 ? `${Math.round(d)} days` : d < 45 ? '1 month' : d < 365 ? `${Math.round(d / 30)} months` : `${(d / 365).toFixed(1)} years`; };
  const tail = (s, n = 46) => s.length > n ? '…' + s.slice(-n + 1) : s;
  const tilde = p => typeof tildify === 'function' ? tildify(p) : p;

  // ── data ──
  let focus = '/', tree = null, items = null, loadedAt = 0, loadedScanned, loads = 0, loading = false, picked = new Set(), openGroups = new Set(), unpicked = new Set(), chosen = new Set();
  const big = b => { const [n, u] = fmtBytes(b).split(' '); return `${n}<small>${u || ''}</small>`; };
  async function load() {
    loadedAt = S().scan?.at;
    loadedScanned = S().scan?.scanned;
    const n = ++loads, path = focus;
    loading = true;
    const [t, c] = await Promise.all([sourceAction('storage', 'tree', { path, depth: 4, volume: vol }), vol ? null : sourceAction('storage', 'clean')]);
    if (loads !== n) return;
    loading = false;
    if (path === focus) {
      if (!t && focus !== '/') { focus = '/'; return load(); }
      setTree(t);
    }
    if (vol) return;
    items = c?.items || [];
    // your own picks and un-picks outlive a rescan; the rest start from Hunt's suggestion
    picked = new Set(items.filter(i => !i.blocked && (chosen.has(i.id) || i.pick && !unpicked.has(i.id))).map(i => i.id));
    renderClean();
    loadFreed();
  }

  // ── Freed: what cleaning gave back, by period, with a medal and a streak ──
  let freed = null;
  const PERIODS = [['session', 'this session'], ['day', 'today'], ['week', 'this week'], ['month', 'this month'], ['year', 'this year'], ['all', 'all time']];
  const TIERS = [[250e9, 'Diamond', '#7dd3fc'], [50e9, 'Gold', '#fbbf24'], [10e9, 'Silver', '#cbd5e1'], [1e9, 'Bronze', '#e0904a'], [0, '', 'var(--text-dim)']];
  async function loadFreed() {
    if (S().demo) return; // no freed log in the demo
    const current = visit;
    const f = await sourceAction('storage', 'freed');
    if (f && current === visit && canvas) { freed = f; paintFreed(); }
  }
  function freedFrom(p, now = new Date()) {
    const [y, m, d] = [now.getFullYear(), now.getMonth(), now.getDate()];
    return { session: freed.since, day: +new Date(y, m, d), week: +new Date(y, m, d - (now.getDay() + 6) % 7), month: +new Date(y, m, 1), year: +new Date(y, 0, 1), all: 0 }[p];
  }
  // days in a row with a clean, counting back from today (or yesterday, so it doesn't break before you've cleaned today)
  function streak() {
    const days = new Set(freed.log.map(([t]) => new Date(t).toDateString()));
    const d = new Date();
    if (!days.has(d.toDateString())) d.setDate(d.getDate() - 1);
    let n = 0;
    while (days.has(d.toDateString())) { n++; d.setDate(d.getDate() - 1); }
    return n;
  }
  function paintFreed() {
    const el = view.querySelector('#stFreed');
    if (!el || !freed) return;
    el.hidden = !freed.log.length;
    if (el.hidden) return;
    if (!PERIODS.some(p => p[0] === ui.freed)) ui.freed = 'all';
    const from = freedFrom(ui.freed), sum = freed.log.reduce((a, [t, b]) => t >= from ? a + b : a, 0);
    const [, tier, color] = TIERS.find(t => sum >= t[0]), days = streak();
    if (!el.firstChild) el.innerHTML = `<span class="st-medal"><svg viewBox="0 0 24 24" width="22" height="22"><path d="M8 2.5 10.5 9M16 2.5 13.5 9" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" opacity=".6"/><circle cx="12" cy="15" r="6.5" fill="currentColor"/><path d="m12 11.6 1 2.1 2.3.3-1.7 1.6.4 2.3-2-1.1-2 1.1.4-2.3-1.7-1.6 2.3-.3z" fill="rgb(0 0 0 / .28)"/></svg></span>
      <span class="st-freed-t"><span class="st-freed-k"></span><b id="stFreedN"></b></span><span class="st-streak" hidden></span>`;
    el.style.setProperty('--medal', color);
    el.title = `${tier ? `${tier}: ` : ''}what Hunt's cleans freed ${PERIODS.find(p => p[0] === ui.freed)[1]}. Click for another period.`;
    el.querySelector('.st-freed-k').textContent = `Freed ${PERIODS.find(p => p[0] === ui.freed)[1]}`;
    countTo(el.querySelector('#stFreedN'), sum, big);
    const s = el.querySelector('.st-streak');
    s.hidden = days < 2;
    s.textContent = `${days}-day streak`;
  }

  // the root gets what a scan can't see as slices of its own, so the rings add up to the disk
  function withVirtual(t) {
    if (vol && t) return atRoot(t.path) ? { ...t, n: rootName() } : t;
    if (!t || t.path !== '/') return t;
    const d = S().disk || {}, scanned = t.s;
    mapHidden = scanned === S().scan?.scanned && S().hidden ? S().hidden.total : Math.max(0, (d.data || 0) - scanned);
    const extra = [
      { n: 'Hidden by macOS', s: mapHidden, v: 'hidden' },
      { n: 'macOS', s: d.system || 0, v: 'system' },
      { n: 'Swap', s: d.swap || 0, v: 'swap' },
    ].filter(x => x.s > (d.total || 1) / 400);
    return { ...t, n: rootName(), s: scanned + extra.reduce((a, x) => a + x.s, 0), kids: [...t.kids, ...extra].sort((a, b) => b.s - a.s) };
  }

  // ── colors: a hue per top-level slice, lighter outwards ──
  const HUES = [212, 152, 268, 32, 340, 188, 48, 290, 8, 120, 236, 172];
  const dark = () => !document.documentElement.matches('[data-theme="light"]') && (document.documentElement.matches('[data-theme="dark"]') || matchMedia('(prefers-color-scheme: dark)').matches);
  // [hue, saturation, lightness]: kept apart so the map can shade each piece lighter and darker
  function tone(node, hue, depth) {
    const dk = dark();
    if (node.v === 'hidden') return dk ? [216, 14, 22] : [214, 16, 82];
    if (node.v === 'system' || node.v === 'swap' || node.v === 'pooled') return dk ? [216, 16, 30] : [214, 16, 72];
    if (node.rest != null) return dk ? [216, 12, 19] : [214, 14, 88];
    if (!node.d) return dk ? [hue, 24, 33 - depth * 2] : [hue, 22, 76]; // files: their folder's hue, quietened
    return dk ? [hue, 74 - depth * 9, 58 - depth * 5] : [hue, 70 - depth * 8, 56 + depth * 6];
  }
  const hsl = ([h, s, l], dl = 0, a = 1) => `hsl(${h} ${s}% ${Math.max(4, Math.min(94, l + dl))}% / ${a})`;
  const color = (node, hue, depth) => hsl(tone(node, hue, depth));
  // dark text on light fills: by relative luminance, since a yellow at 58% is far brighter than a blue
  function ink([h, s, l]) {
    s /= 100; l /= 100;
    const f = n => { const k = (n + h / 30) % 12, c = l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1)); return c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4; };
    return .2126 * f(0) + .7152 * f(8) + .0722 * f(4) > .36 ? 'rgba(10,14,20,.86)' : 'rgba(255,255,255,.95)';
  }

  // ── layout: a flat list of shapes, each with what it stands for ──
  function sunLayout(root) {
    const out = [];
    const walk = (n, a0, a1, depth, hue, path) => {
      const kids = n.kids || [];
      let a = a0;
      kids.forEach((k, i) => {
        const span = (a1 - a0) * (k.s / (n.s || 1));
        const h = depth === 0 ? HUES[i % HUES.length] : hue;
        const kp = k.rest == null && !k.v ? `${path === '/' ? '' : path}/${k.n}` : null;
        if (span > 0.004) out.push({ a0: a, a1: a + span, depth: depth + 1, node: k, path: kp, tone: tone(k, h, depth), fill: color(k, h, depth) });
        if (k.kids && depth < 3) walk(k, a, a + span, depth + 1, h, kp);
        a += span;
      });
    };
    walk(root, 0, Math.PI * 2, 0, 0, root.path);
    return out;
  }

  function squarify(kids, x, y, w, h) {
    const total = kids.reduce((a, k) => a + k.s, 0) || 1, area = w * h, out = [];
    let row = [], rest = kids.filter(k => k.s > 0).map(k => ({ k, a: k.s / total * area }));
    const worst = (r, side) => { const s = r.reduce((a, x) => a + x.a, 0), mx = Math.max(...r.map(x => x.a)), mn = Math.min(...r.map(x => x.a)); return Math.max(side * side * mx / (s * s), s * s / (side * side * mn)); };
    const lay = r => {
      const s = r.reduce((a, x) => a + x.a, 0);
      if (w >= h) { const cw = s / h; let cy = y; r.forEach(q => { const ch = q.a / cw; out.push({ k: q.k, x, y: cy, w: cw, h: ch }); cy += ch; }); x += cw; w -= cw; }
      else { const ch = s / w; let cx = x; r.forEach(q => { const cw = q.a / ch; out.push({ k: q.k, x: cx, y, w: cw, h: ch }); cx += cw; }); y += ch; h -= ch; }
    };
    while (rest.length) {
      const side = Math.min(w, h), next = rest[0];
      if (!row.length || worst([...row, next], side) <= worst(row, side)) { row.push(next); rest.shift(); }
      else { lay(row); row = []; }
    }
    if (row.length) lay(row);
    return out;
  }
  function treeLayout(root, W, H) {
    const out = [];
    const walk = (n, x, y, w, h, depth, hue, path) => {
      squarify(n.kids || [], x, y, w, h).forEach((r, i) => {
        const k = r.k, hh = depth === 0 ? HUES[i % HUES.length] : hue;
        const kp = k.rest == null && !k.v ? `${path === '/' ? '' : path}/${k.n}` : null;
        out.push({ x: r.x, y: r.y, w: r.w, h: r.h, depth: depth + 1, node: k, path: kp, tone: tone(k, hh, depth), fill: color(k, hh, depth) });
        const pad = 3, head = 19;
        if (k.kids && depth < 2 && r.w > 60 && r.h > 44) walk(k, r.x + pad, r.y + head, r.w - pad * 2, r.h - head - pad, depth + 1, hh, kp);
      });
    };
    walk(root, 0, 0, W, H, 0, 0, root.path);
    return out;
  }

  // ── drawing ──
  let canvas, ctx, shapes = [], hot = null, anim = null, W = 0, H = 0, dragSrc = null;
  let resize, recheckTimer, layoutFrame, visit = 0;
  const events = Live.listeners();
  const ease = t => 1 - Math.pow(1 - t, 3);
  const inOut = t => t < .5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
  function size() {
    // the content box: the border box (padding included) made the canvas wider than its card,
    // and every resize grew the grid column by the padding again
    // clientWidth leaves out the border; the padding comes off here
    const box = canvas.parentElement, cs = getComputedStyle(box), dpr = devicePixelRatio || 1;
    const pad = (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0);
    W = Math.max(200, box.clientWidth - pad); H = ui.mode === 'sun' ? Math.min(W, 440) : Math.min(Math.max(320, W * 0.62), 480);
    if (canvas.width !== Math.floor(W * dpr)) canvas.width = Math.floor(W * dpr);
    if (canvas.height !== Math.floor(H * dpr)) canvas.height = Math.floor(H * dpr);
    canvas.style.width = W + 'px'; canvas.style.height = H + 'px';
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }
  function relayout() {
    if (!canvas || !tree || ui.pane !== 'map') return;
    size();
    shapes = ui.mode === 'sun' ? sunLayout(tree) : treeLayout(tree, W, H);
    draw();
  }
  const R = () => Math.min(W, H) / 2 - 8, R0 = () => R() * 0.32;
  // rings thin out toward the edge, so depth reads at a glance; works for the in-between depths of a zoom
  const Q = 0.8, ringR = d => R0() + (R() - R0()) * (1 - Math.pow(Q, d)) / (1 - Math.pow(Q, 4));
  const ringD = r => Math.log(1 - (r - R0()) / (R() - R0()) * (1 - Math.pow(Q, 4))) / Math.log(Q);
  const css = v => getComputedStyle(view).getPropertyValue(v).trim();
  const FONT = '-apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif';
  // what's lit: the piece under the pointer and everything inside it
  const lit = s => !hot || hot === s || (hot.path && s.path && (s.path === hot.path || s.path.startsWith(hot.path + '/')));
  function draw(tf) {
    ctx.clearRect(0, 0, W, H);
    const bg = css('--bg-card') || '#16171a';
    if (ui.mode === 'sun') {
      const cx = W / 2, cy = H / 2;
      for (const s of shapes) {
        let { a0, a1, depth } = s;
        if (tf) { ({ a0, a1, depth } = tf(s)); a0 = Math.max(0, a0); a1 = Math.min(Math.PI * 2, a1); if (a1 <= a0) continue; }
        const r0 = ringR(depth - 1), r1 = ringR(depth);
        if (r1 <= 0 || r0 > R() + 2) continue;
        ctx.beginPath();
        ctx.arc(cx, cy, Math.max(0, r1), a0 - Math.PI / 2, a1 - Math.PI / 2);
        ctx.arc(cx, cy, Math.max(0, r0), a1 - Math.PI / 2, a0 - Math.PI / 2, true);
        ctx.closePath();
        // a soft cushion: lighter on the inside edge, deeper on the outside
        const g = ctx.createRadialGradient(cx, cy, Math.max(0, r0), cx, cy, Math.max(1, r1));
        g.addColorStop(0, hsl(s.tone, 7)); g.addColorStop(1, hsl(s.tone, -5));
        ctx.fillStyle = g;
        ctx.globalAlpha = tf || lit(s) ? 1 : 0.32;
        if (hot === s && !tf) { ctx.shadowColor = hsl(s.tone, 0, .7); ctx.shadowBlur = 18; }
        ctx.fill();
        ctx.shadowBlur = 0; ctx.globalAlpha = 1;
        ctx.lineWidth = 1.5; ctx.strokeStyle = bg; ctx.stroke();
      }
      if (!tf) labels(cx, cy);
      // the middle: a lens showing what you're looking at, or what's under the pointer
      const n = hot?.node || tree, r = R0() - 6;
      const lens = ctx.createRadialGradient(cx, cy - r * .4, 0, cx, cy, r);
      lens.addColorStop(0, dark() ? 'rgba(255,255,255,.07)' : 'rgba(255,255,255,.9)'); lens.addColorStop(1, dark() ? 'rgba(255,255,255,.015)' : 'rgba(255,255,255,.4)');
      ctx.beginPath(); ctx.arc(cx, cy, r, 0, Math.PI * 2); ctx.fillStyle = lens; ctx.fill();
      ctx.lineWidth = 1; ctx.strokeStyle = dark() ? 'rgba(255,255,255,.08)' : 'rgba(15,23,42,.08)'; ctx.stroke();
      const [num, unit] = fmtBytes(n.s).split(' ');
      ctx.textBaseline = 'alphabetic'; ctx.fillStyle = css('--text');
      ctx.font = `650 ${Math.round(r * .36)}px ${FONT}`;
      const nw = ctx.measureText(num).width; ctx.font = `600 ${Math.round(r * .17)}px ${FONT}`;
      const uw = ctx.measureText(unit || '').width, x0 = cx - (nw + uw + 4) / 2;
      ctx.textAlign = 'left'; ctx.font = `650 ${Math.round(r * .36)}px ${FONT}`; ctx.fillText(num, x0, cy + r * .08);
      ctx.fillStyle = css('--text-dim'); ctx.font = `600 ${Math.round(r * .17)}px ${FONT}`; ctx.fillText(unit || '', x0 + nw + 4, cy + r * .08);
      ctx.textAlign = 'center'; ctx.font = `500 ${Math.max(10, Math.round(r * .13))}px ${FONT}`;
      const label = n.rest != null ? `${n.rest} smaller items` : n.n;
      ctx.fillText(label.length > 20 ? label.slice(0, 19) + '…' : label, cx, cy + r * .36);
      if (!hot && !atRoot(tree.path)) { ctx.font = `500 ${Math.max(9, Math.round(r * .11))}px ${FONT}`; ctx.fillStyle = css('--accent'); ctx.fillText('↑ back', cx, cy + r * .6); }
    } else {
      for (const s of shapes) {
        let { x, y, w, h } = s;
        if (tf) ({ x, y, w, h } = tf(s));
        if (w < 1 || h < 1) continue;
        // cushion: light from the top left, as if each box were slightly raised
        const g = ctx.createLinearGradient(x, y, x + w, y + h);
        g.addColorStop(0, hsl(s.tone, 8)); g.addColorStop(1, hsl(s.tone, -6));
        ctx.fillStyle = g;
        ctx.globalAlpha = tf || lit(s) ? 1 : 0.4;
        ctx.beginPath(); ctx.roundRect(x + 0.75, y + 0.75, w - 1.5, h - 1.5, s.depth === 1 ? 8 : 4); ctx.fill();
        ctx.globalAlpha = 1;
        if (w > 54 && h > 18 && !tf) {
          ctx.fillStyle = ink(s.tone);
          ctx.font = `${s.depth === 1 ? 650 : 500} 11px ${FONT}`;
          ctx.textAlign = 'left'; ctx.textBaseline = 'top';
          const name = s.node.rest != null ? `${s.node.rest} smaller` : s.node.n;
          ctx.save(); ctx.beginPath(); ctx.rect(x, y, w - 6, h); ctx.clip();
          ctx.fillText(name, x + 7, y + 5);
          ctx.globalAlpha = .7; ctx.font = `500 10px ${FONT}`; ctx.fillText(fmtBytes(s.node.s, true), x + 7 + ctx.measureText(name).width * 1.1 + 6, y + 5.5);
          ctx.restore(); ctx.globalAlpha = 1;
        }
        if (hot === s) { ctx.lineWidth = 2; ctx.strokeStyle = dark() ? 'rgba(255,255,255,.9)' : '#0f172a'; ctx.beginPath(); ctx.roundRect(x + 1.5, y + 1.5, w - 3, h - 3, s.depth === 1 ? 7 : 4); ctx.stroke(); }
      }
    }
  }
  // names on the inner ring where they fit, turned so none read upside down
  function labels(cx, cy) {
    ctx.font = `600 10.5px ${FONT}`; ctx.textAlign = 'center'; ctx.textBaseline = 'middle';
    for (const s of shapes) {
      if (s.depth !== 1 || s.node.rest != null || s.node.v) continue;
      const r = (ringR(0) + ringR(1)) / 2, span = s.a1 - s.a0, w = ringR(1) - ringR(0);
      let t = s.node.n; const room = r * span - 10;
      if (ctx.measureText(t).width > room) { while (t.length > 3 && ctx.measureText(t + '…').width > room) t = t.slice(0, -1); t += '…'; }
      if (t.length < 4 || ctx.measureText(t).width > room || w < 16) continue;
      const m = (s.a0 + s.a1) / 2 - Math.PI / 2, flip = Math.sin(m) > 0;
      ctx.save(); ctx.translate(cx + Math.cos(m) * r, cy + Math.sin(m) * r); ctx.rotate(m + (flip ? -Math.PI / 2 : Math.PI / 2));
      ctx.globalAlpha = lit(s) ? 1 : .35;
      ctx.fillStyle = ink(s.tone); ctx.fillText(t, 0, 0); ctx.restore();
    }
    ctx.globalAlpha = 1;
  }
  function hit(mx, my) {
    if (ui.mode === 'sun') {
      const dx = mx - W / 2, dy = my - H / 2, r = Math.hypot(dx, dy);
      if (r < R0()) return 'center';
      if (r > R()) return null;
      let a = Math.atan2(dx, -dy); if (a < 0) a += Math.PI * 2;
      const depth = Math.floor(ringD(r)) + 1;
      return shapes.find(s => s.depth === depth && a >= s.a0 && a < s.a1) || null;
    }
    // deepest box under the pointer
    let best = null;
    for (const s of shapes) if (mx >= s.x && mx < s.x + s.w && my >= s.y && my < s.y + s.h && (!best || s.depth > best.depth)) best = s;
    return best;
  }

  // zoom: the clicked slice grows to the whole map, then the new level takes its place
  function animate(tf, done) {
    cancelAnimationFrame(anim);
    const t0 = performance.now(), D = 460;
    const step = now => {
      const t = Math.min(1, (now - t0) / D);
      draw(s => tf(s, inOut(t)));
      if (t < 1) anim = requestAnimationFrame(step); else done();
    };
    anim = requestAnimationFrame(step);
  }
  async function zoomTo(path, from) {
    const current = visit;
    const next = sourceAction('storage', 'tree', { path, depth: 4, volume: vol });
    if (from && matchMedia('(prefers-reduced-motion: no-preference)').matches) {
      await new Promise(res => {
        if (ui.mode === 'sun') {
          const { a0, a1, depth: d0 } = from, span = a1 - a0;
          animate((s, e) => ({ a0: s.a0 + e * ((s.a0 - a0) / span * Math.PI * 2 - s.a0), a1: s.a1 + e * ((s.a1 - a0) / span * Math.PI * 2 - s.a1), depth: s.depth - e * d0 }), res);
        } else {
          const { x: fx, y: fy, w: fw, h: fh } = from;
          animate((s, e) => ({ x: s.x + e * ((s.x - fx) * W / fw - s.x), y: s.y + e * ((s.y - fy) * H / fh - s.y), w: s.w + e * (s.w * W / fw - s.w), h: s.h + e * (s.h * H / fh - s.h) }), res);
        }
      });
    }
    const t = await next;
    if (!t || current !== visit) return;
    focus = path; hot = null;
    setTree(t);
    if (!from && matchMedia('(prefers-reduced-motion: no-preference)').matches) {
      // going up: the new level opens out from the middle
      if (ui.mode === 'sun') animate((s, e) => ({ a0: s.a0 * e, a1: s.a1 * e, depth: s.depth }), () => draw());
      else animate((s, e) => ({ x: W / 2 + (s.x - W / 2) * (0.85 + 0.15 * e), y: H / 2 + (s.y - H / 2) * (0.85 + 0.15 * e), w: s.w * (0.85 + 0.15 * e), h: s.h * (0.85 + 0.15 * e) }), () => draw());
    }
  }
  let swept = false;
  // what's in the bin is gone from the map, as it will be: its size off every folder above it
  function minus(t) {
    const out = window.HuntBin?.held() || [];
    if (!t || !out.length) return t;
    const prune = (n, path) => {
      let s = n.s;
      const kids = [];
      for (const k of n.kids || []) {
        const kp = k.rest == null && !k.v ? `${path === '/' ? '' : path}/${k.n}` : null;
        if (kp && out.some(o => o.path === kp)) { s -= k.s; continue; }
        const under = kp ? out.filter(o => o.path.startsWith(kp + '/')) : [];
        // deeper than this view loaded: take what's in the bin off the folder as a whole
        const k2 = !under.length ? k : k.kids ? prune(k, kp) : { ...k, s: Math.max(0, k.s - under.reduce((a, o) => a + o.size, 0)) };
        s -= k.s - k2.s; kids.push(k2);
      }
      return { ...n, s: Math.max(0, s), kids: kids.sort((a, b) => b.s - a.s) };
    };
    return prune(t, t.path);
  }
  let raw = null;
  function setTree(t) {
    raw = t;
    tree = minus(withVirtual(t));
    if (!tree) return;
    view.querySelector('#stEmpty').hidden = true;
    relayout();
    // the first map sweeps round once, outer rings a beat behind the inner ones
    if (!swept && canvas.offsetParent && matchMedia('(prefers-reduced-motion: no-preference)').matches) {
      swept = true;
      if (ui.mode === 'sun') animate((s, e) => { const k = Math.max(0, Math.min(1, e * 1.25 - (s.depth - 1) * .08)); return { a0: s.a0 * k, a1: s.a1 * k, depth: s.depth }; }, () => draw());
      else animate((s, e) => { const k = .92 + .08 * e; return { x: W / 2 + (s.x - W / 2) * k, y: H / 2 + (s.y - H / 2) * k, w: s.w * k * e, h: s.h * k * e }; }, () => draw());
    }
    renderCrumbs();
    renderList();
  }
  const parentOf = p => atRoot(p) ? null : (p.slice(0, p.lastIndexOf('/')) || '/');

  // ── page ──
  function build() {
    if (!view.firstElementChild) view.innerHTML = `
      <div class="st-hero">
        <div class="st-gauge"><svg viewBox="0 0 120 120"><defs><linearGradient id="stGrad" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="var(--accent)"/><stop offset="1" stop-color="#a78bfa"/></linearGradient></defs><g id="stGauge"></g></svg><div class="st-gauge-mid"><b id="stFree">…</b><span id="stOf"></span></div></div>
        <div class="st-hero-main">
          <label class="st-vol-wrap"><span id="stVolIcon"></span><select class="filter-select st-vol" id="stVol" aria-label="Disk"></select><span id="stVolSpace"></span></label>
          <div class="st-legend" id="stLegend"></div>
          <div class="st-scanline" id="stScan"></div>
          <div class="st-notes" id="stNotes"></div>
        </div>
        <div class="st-side">
          <button class="st-reclaim" id="stReclaim" data-act="pane" data-v="clean" hidden>
            <span class="st-reclaim-k">${I.spark} <span id="stReclaimK">Safe to clean</span></span><b id="stReclaimN"></b><span class="st-reclaim-go"><span id="stFound"></span>Review <i>→</i></span>
          </button>
          <button class="st-freed" id="stFreed" data-act="freed" hidden></button>
        </div>
        <section class="st-list st-hidden-details" id="stHiddenDetails" aria-label="Hidden by macOS" tabindex="-1" hidden></section>
      </div>
      <div class="st-bar">
        <div class="tp-periods" role="tablist" id="stPanes">
          <button data-act="pane" data-v="map">Map</button><button data-act="pane" data-v="large">Large files <span class="st-count" id="stLargeN"></span></button><button data-act="pane" data-v="clean">Clean <span class="st-count" id="stCleanN"></span></button><button data-act="pane" data-v="apps"${demoOff()}>Apps</button><button data-act="pane" data-v="dupes"${demoOff()}>Duplicates</button>
        </div>
        <div class="st-crumbs" id="stCrumbs"></div>
        <div class="tp-periods st-modes" id="stModes">
          <button data-act="mode" data-v="sun" title="Rings">${I.sun}</button><button data-act="mode" data-v="tree" title="Boxes">${I.tree}</button>
        </div>
      </div>
      <div class="st-pane" data-pane="map">
        <div class="st-map"><div class="st-canvas"><canvas id="stCanvas"></canvas><div class="st-tip" id="stTip" hidden></div><div class="st-empty" id="stEmpty"></div></div>
          <div class="st-list" id="stList"></div></div>
      </div>
      <div class="st-pane" data-pane="large"><div id="stLarge"></div></div>
      <div class="st-pane" data-pane="clean"><div id="stClean"></div></div>
      <div class="st-pane" data-pane="apps"><div id="stApps"></div></div>
      <div class="st-pane" data-pane="dupes"><div id="stDupes"></div></div>
      <div class="st-foot" id="stFoot" hidden></div>`;
    canvas = view.querySelector('#stCanvas'); ctx = canvas.getContext('2d');
    events.on(canvas, 'mousemove', e => {
      // dragging: what's lit is what you picked up, not what you pass over
      if (document.body.classList.contains('bin-dragging')) { if (dragSrc && hot !== dragSrc) { hot = dragSrc; draw(); highlight(); } const tip = view.querySelector('#stTip'); if (tip) tip.hidden = true; return; }
      if (!e.buttons) dragSrc = null; // held down: a drag may be about to start from it
      const r = canvas.getBoundingClientRect(), s = hit(e.clientX - r.left, e.clientY - r.top);
      const h = s === 'center' ? null : s;
      canvas.style.cursor = s === 'center' && tree && !atRoot(tree.path) || h?.node?.v === 'hidden' && S().hidden?.total || (h?.node?.v === 'system' || h?.node?.v === 'swap') && hasParts(S(), h.node.v) || h?.node?.d && h.path ? 'pointer' : 'default';
      if (h !== hot) { hot = h; draw(); highlight(); }
      const tip = view.querySelector('#stTip');
      if (h && ui.mode === 'tree') {
        tip.hidden = false; tip.innerHTML = `<b>${esc(h.node.rest != null ? `${h.node.rest} smaller items` : h.node.n)}</b> ${approx(h.node.s, h.node.v)}${h.path ? `<span>${esc(tilde(h.path))}</span>` : ''}`;
        tip.style.left = Math.min(e.clientX - r.left + 14, W - 220) + 'px'; tip.style.top = (e.clientY - r.top + 14) + 'px';
      } else tip.hidden = true;
    });
    // drag a ring or a box onto the bin (bin.js); a click without moving still zooms
    events.on(canvas, 'mousedown', e => {
      const r = canvas.getBoundingClientRect(), s = hit(e.clientX - r.left, e.clientY - r.top);
      if (vol || S().demo || !s || s === 'center' || !s.path || s.node.v) return; // the bin is the startup disk's; never in the demo
      e.preventDefault(); // no text selection while it's dragged
      dragSrc = s;
      window.HuntBin?.drag(e, { path: s.path, name: s.node.n, size: s.node.s, color: s.fill });
    });
    events.on(canvas, 'mouseleave', () => {
      if (document.body.classList.contains('bin-dragging')) return; // on its way to the bin: stays lit
      hot = null; draw(); highlight(); const tip = view.querySelector('#stTip'); if (tip) tip.hidden = true;
    });
    events.on(canvas, 'click', e => {
      const r = canvas.getBoundingClientRect(), s = hit(e.clientX - r.left, e.clientY - r.top);
      if (s === 'center') { const p = parentOf(tree.path); if (p) zoomTo(p); return; }
      if (s?.node?.v === 'hidden' || (s?.node?.v === 'system' || s?.node?.v === 'swap') && hasParts(S(), s.node.v)) { toggleHidden(s.node.v); return; }
      if (s?.node?.d && s.path && !s.node.closed && !s.node.fold) zoomTo(s.path, s);
    });
    const list = view.querySelector('#stList');
    const rowShape = e => {
      const row = e.target.closest('.st-row');
      return row && shapes.find(s => s.depth === 1 && s.node === tree?.kids?.[row.dataset.i]);
    };
    events.on(list, 'mouseover', e => {
      const shape = rowShape(e);
      if (shape && hot !== shape && !document.body.classList.contains('bin-dragging')) { hot = shape; draw(); }
    });
    events.on(list, 'mousedown', e => {
      if (vol || S().demo || e.target.closest('.actions-trigger, .actions-menu')) return;
      const item = rowBinItem(e.target);
      if (!item) return;
      e.preventDefault();
      window.HuntBin?.drag(e, item);
    });
    events.on(list, 'mouseleave', () => { hot = null; draw(); });
    events.on(window, 'hunt-bin-change', () => { if (raw) setTree(raw); });
    events.on(window, 'hunt-bin-end', () => { dragSrc = null; hot = null; draw(); highlight(); });
    events.on(view, 'click', e => onAction(e.target.closest('[data-act]')));
    // Esc closes the panel unless a dialog or a field has focus
    events.on(document, 'keydown', e => { if (e.key === 'Escape' && hiddenOpen && !view.hidden && (e.target === document.body || view.contains(e.target)) && !e.target.closest?.('input,textarea,select')) toggleHidden(); });
    events.on(document.getElementById('floatingMenu'), 'click', e => onAction(e.target.closest('[data-st-action]')));
    events.on(view, 'change', onPick);
    events.on(view.querySelector('#stVol'), 'focus', () => askVolumes(true));
    events.on(document, 'hunt:theme', relayout); // the map's colors are baked at layout
    resize ||= new ResizeObserver(relayout);
    resize.observe(canvas.parentElement);
    recheckTimer = setInterval(recheck, 5000);
    mountBin();
    loadFreed();
  }

  const mountBin = () => window.HuntBin?.mount(view.querySelector('[data-pane="map"]'), { onDone: refreshTree });
  async function refreshTree() {
    if (!canvas) return;
    const current = visit, path = focus;
    const t = await sourceAction('storage', 'tree', { path, depth: 4, volume: vol });
    if (t && current === visit && path === focus) setTree(t);
  }
  // another disk: its own map from the top; Clean, Apps and Duplicates are the startup disk's
  // the disk list: on opening Storage, on opening the picker, else at most every 30s
  function askVolumes(now) {
    if (S().demo) { vols = Hunt.sourceData.storage.volumes || []; return; } // the demo's disks come with its data
    if (!now && Date.now() - volsAt < 30_000) return;
    volsAt = Date.now();
    const seq = ++volsSeq; // a newer list (this one's or chooseFolder's) wins over a late reply
    return sourceAction('storage', 'volumes', { volume: vol }, () => {}).then(v => { if (seq === volsSeq) setVols(v?.list); });
  }
  function setVols(v) {
    if (!Array.isArray(v) || JSON.stringify(v) === JSON.stringify(vols)) return;
    vols = v;
    if (raw) setTree(raw); // the root ring is named after its disk
    HuntViews.storage.render();
  }
  function clearMap() {
    raw = tree = null; shapes = []; hot = null;
    if (canvas) { ctx.clearRect(0, 0, W, H); view.querySelector('#stList').html = ''; view.querySelector('#stCrumbs').html = ''; }
  }
  // another disk's scan keeps running in the background when you switch away
  function pickVolume(p) {
    const was = vol;
    vol = p === '/' ? null : p;
    focus = '/'; loadedAt = 0; loadedScanned = undefined; loads++; visit++; // late replies from the old disk are dropped
    clearMap();
    if (vol && !was) bootPane = ui.pane;
    window.HuntLarge?.clear();
    if (vol && !['map', 'large'].includes(ui.pane)) onAction({ dataset: { act: 'pane', v: 'map' } });
    if (!vol && was && bootPane !== ui.pane) onAction({ dataset: { act: 'pane', v: bootPane } });
    HuntViews.storage.render();
  }

  // a folder as the map root: scanned like a disk, read-only
  function chooseFolder() {
    const at = vol; // another root picked meanwhile: this answer is stale
    view.querySelector('#stVol').value = vol || '/'; // until the Finder answers
    sourceAction('storage', 'chooseFolder').then(async r => {
      if (!r?.path || vol !== at) return;
      if (r.disk) { await askVolumes(true); if (vol === at) pickVolume(r.path); return; } // a disk's own mount (and /): that disk
      // switch only once the scan is accepted; a refusal shows its error and leaves the current disk
      if (!await sourceAction('storage', 'scan', { volume: r.path, folder: true }) || vol !== at) return;
      folder = { name: r.path.split('/').pop(), path: r.path, kind: 'folder', host: r.host };
      pickVolume(r.path);
    });
  }

  function onPick(e) {
    if (e.target.id === 'stVol') return e.target.value === FOLDER ? chooseFolder() : pickVolume(e.target.value);
    const id = e.target.dataset.pick;
    if (id == null) return;
    if (e.target.checked) { picked.add(id); unpicked.delete(id); chosen.add(id); } else { picked.delete(id); unpicked.add(id); chosen.delete(id); }
    renderClean();
    const box = view.querySelector(`input[data-pick="${CSS.escape(id)}"]`);
    if (box) { box.focus({ preventScroll: true }); if (box.checked) box.classList.add('pop'); }
  }

  function onAction(b) {
    if (!b) return;
    const { act = b.dataset.stAction, v, path } = b.dataset;
    if (act === 'pane') {
      if (ui.pane === 'apps' && v !== 'apps') window.HuntUninstall?.unmount();
      if (ui.pane === 'dupes' && v !== 'dupes') window.HuntDupes?.unmount();
      if (ui.pane === 'large' && v !== 'large') { window.HuntLarge?.unmount(); mountBin(); }
      ui.pane = v; save(); paint();
      cancelAnimationFrame(layoutFrame);
      if (v === 'map') layoutFrame = requestAnimationFrame(() => { relayout(); renderList(); });
      else if (v === 'apps') showApps();
      else if (v === 'dupes') showDupes();
      else if (v === 'large') showLarge();
      else recheck();
    }
    else if (act === 'freed') { ui.freed = PERIODS[(PERIODS.findIndex(p => p[0] === ui.freed) + 1) % PERIODS.length][0]; save(); paintFreed(); }
    else if (act === 'mode') { ui.mode = v; save(); paint(); relayout(); }
    else if (act === 'scan' && !S().demo) sourceAction('storage', S().scan?.running ? 'stop' : 'scan', { volume: vol, folder: !!vol && vol === folder?.path });
    else if (act === 'crumb') { if (path !== tree?.path) zoomTo(path); }
    else if (act === 'open') { const s = shapes.find(x => x.path === path && x.depth === 1); zoomTo(path, s); }
    else if (act === 'reveal') sourceAction('storage', 'reveal', { path, volume: vol });
    else if (act === 'copy') copyText(path, 'Path');
    else if (act === 'bin') {
      const { name, size, color } = b.dataset;
      window.HuntBin?.add({ path, name, size: Number(size), color });
    }
    else if (act === 'group') { openGroups.has(v) ? openGroups.delete(v) : (openGroups.add(v), opening = v); renderClean(); opening = null; }
    else if (act === 'allg') {
      // only what the search shows: Pick all never picks something you can't see
      const g = visible().filter(i => i.group === v && !i.blocked), all = g.every(i => picked.has(i.id));
      g.forEach(i => { all ? (picked.delete(i.id), unpicked.add(i.id), chosen.delete(i.id)) : (picked.add(i.id), unpicked.delete(i.id), chosen.add(i.id)); });
      renderClean();
    }
    else if (act === 'review') review();
    else if (act === 'autoclean') HuntViews.jobs.create({ tpl: 'clean', cleaner: HuntViews.jobs.cleanerForStorage(v) });
    else if (act === 'hidden') toggleHidden(b.dataset.sec);
    else if (act === 'thinSnapshots') thinSnapshots();
    else if (act === 'fda') {
      sourceAction('storage', 'fda'); const at = S().scan?.at;
      fdaChoice = at ? 'grant:' + at : 'no'; // no scan to wait for: hidden for this session only
      try { localStorage.setItem('hunt:storage-fda', '1'); if (at) localStorage.setItem('hunt:storage-fda-pill', fdaChoice); } catch {}
      paintNotes(); paintHero();
    }
    else if (act === 'fdaNo') { fdaChoice = 'no'; try { localStorage.setItem('hunt:storage-fda', '1'); localStorage.setItem('hunt:storage-fda-pill', 'no'); } catch {} paintNotes(); paintHero(); }
  }

  const showApps = () => window.HuntUninstall?.show(view.querySelector('#stApps'));
  const showDupes = () => window.HuntDupes?.show(view.querySelector('#stDupes'));
  // every file any disk's scan found; the bin moves with it
  const showLarge = () => window.HuntLarge?.show(view.querySelector('#stLarge'), {
    state: S, volume: () => vol, scan: () => onAction({ dataset: { act: 'scan' } }), reload: async () => { await refreshTree(); window.HuntLarge.refresh(true); } });
  function paint() {
    view.querySelectorAll('#stPanes button').forEach(b => { b.setAttribute('aria-checked', b.dataset.v === ui.pane); b.hidden = !!vol && !['map', 'large'].includes(b.dataset.v); });
    view.querySelectorAll('#stModes button').forEach(b => b.setAttribute('aria-checked', b.dataset.v === ui.mode));
    view.querySelectorAll('.st-pane').forEach(p => { p.hidden = p.dataset.pane !== ui.pane; });
    view.querySelector('#stModes').hidden = view.querySelector('#stCrumbs').hidden = ui.pane !== 'map';
    view.querySelector('#stFoot').hidden = ui.pane !== 'clean' || !picked.size || !!S().scan?.running;
    view.querySelector('#stLargeN').textContent = window.HuntCompress?.badge() || '';
    // the whole Clean list (onboarding's number), and what's picked here, as the footer counts it
    const found = S().found ?? 0, sel = items ? pickedBytes() : S().clean || 0;
    view.querySelector('#stCleanN').textContent = found ? `${fmtBytes(found, true)}${sel ? ` · ${fmtBytes(sel, true)} picked` : ''}` : sel ? fmtBytes(sel, true) : '';
  }

  let opener = null;
  function toggleHidden(section) {
    if (!S().hidden && !hasParts(S())) return;
    hiddenOpen = !hiddenOpen;
    // back to whatever opened it; the legend toggle if that was redrawn away
    if (hiddenOpen) opener = document.activeElement;
    paintHero();
    renderList();
    if (hiddenOpen) {
      const details = view.querySelector('#stHiddenDetails');
      details.focus({ preventScroll: true });
      (section && details.querySelector(section === 'system' ? '#stPartSystem' : '#stPartSwap') || details).scrollIntoView({ block: 'nearest' });
    } else {
      const back = opener?.isConnected ? opener : view.querySelector('#stLegend [data-act="hidden"]');
      back?.focus?.({ preventScroll: true });
      opener = null;
    }
  }

  async function thinSnapshots() {
    if (thinning || S().demo || !S().hidden?.snapshots.count) return;
    thinning = true;
    try {
      if (!await confirmDialog('Thin local snapshots?', 'Ask Time Machine to reclaim 1 GB. It may remove local restore points, and the space recovered can vary. Backups on your backup disk are unaffected.', 'Thin local snapshots')) return;
      if (canvas) paintHero();
      if (await sourceAction('storage', 'thinSnapshots', { confirmed: true, bytes: GB })) {
        showToast('Time Machine finished the thinning request');
        if (canvas) loadFreed();
      }
    } finally {
      thinning = false;
      if (canvas) paintHero();
    }
  }

  // what each volume in the startup container holds, in one plain line
  const VOLUME_ROLE = {
    System: 'The sealed, read-only macOS system: apps and frameworks that ship with macOS.',
    Preboot: 'Startup files: boot loaders and a copy of the system kept for secure boot.',
    Recovery: 'macOS Recovery, used to reinstall or repair the system.',
    Update: 'Staging area for macOS software updates.',
  };
  // a breakdown worth opening: at least one volume or some swap
  const hasMacos = s => !!(s.parts?.pending || s.parts?.macos?.length);
  const hasSwap = s => !!(s.parts?.swap?.used || s.parts?.swap?.total || s.parts?.swap?.sleepimage);
  // macOS figure before the volume list is back leaves out unmounted volumes
  const approx = (v, sec) => (sec === 'system' && S().parts?.pending ? '≈' : '') + fmtBytes(v);
  const SEC = { macOS: 'system', Swap: 'swap' };
  const hasParts = (s, sec) => sec === 'system' ? hasMacos(s) : sec === 'swap' ? hasSwap(s) : hasMacos(s) || hasSwap(s);
  function hiddenRows(s) {
    const h = s.hidden || {};
    const share = part => part.measuredBytes !== part.bytes ? ` ${fmtBytes(part.bytes)} attributed to hidden space.` : '';
    const row = (title, size, detail, action = '') => `<div class="st-row st-hidden-part"><div class="st-row-main"><div class="st-row-name">${title}</div><div class="st-row-sub">${detail}</div>${action}</div><b class="st-row-size">${size}</b></div>`;
    // [bytes, html, keep]: largest first, unknown sizes (-1) last, zeros dropped unless kept
    const folder = (key, title, detail, action) => {
      const group = h.folders?.[key];
      if (group?.count === 0 && !action) return [0, '', false];
      const paths = (group?.paths || []).map(p => `<code>${esc(tilde(p))}</code>`).join(' · ');
      const size = group?.measured ? about(group.measuredBytes, fmtBytes) : 'Unmeasured';
      const estimate = group?.measured ? `Earlier scans measured ${group.measured} of ${group.count}.${share(group)} ` : '';
      return [group?.measured ? group.measuredBytes || 0 : -1, row(title, size,
        (group ? `${group.count} skipped folder${group.count === 1 ? '' : 's'}. ` : 'Scan again to list skipped folders. ') + estimate + detail + (paths ? `<br>${paths}` : ''), action), group?.count > 0 || !!action];
    };
    const sorted = rows => rows.filter(r => r[0] !== 0 || r[2]).sort((x, y) => y[0] - x[0]).map(r => r[1]).join('');
    const close = `<div class="st-hidden-head"><button class="modal-close" data-act="hidden" aria-label="Close" title="Close (Esc)">&times;</button></div>`;
    const head = (t, id) => `<div class="st-list-head" id="${id}"><b>${t}</b></div>`;
    const p = s.parts || {}, sw = p.swap || {};
    const macos = p.macos?.length ? sorted([...p.macos.map(v => [v.bytes || 0,
      row(esc(v.name), fmtBytes(v.bytes), VOLUME_ROLE[v.role] || 'Another volume macOS keeps on the startup disk.')]),
      [p.other || 0, row('Other volumes', fmtBytes(p.other), 'Other volumes on the startup disk, such as ones you added.')]])
      : p.pending ? row('Measuring…', '', 'Reading the startup disk\'s volumes. This takes a few seconds after launch.') : '';
    // the two rows split the VM volume, so they add up to the legend's Swap figure
    const vm = s.disk?.swap || 0, sleep = Math.min(sw.sleepimage || 0, vm);
    const swap = !(sw.used || sw.total || sw.sleepimage) ? '' : sorted([
      ['Swap files', vm - sleep, `Memory macOS moved to disk because RAM was full: ${fmtBytes(sw.used)} in use of ${fmtBytes(sw.total)} allocated. It shrinks after a restart.`],
      ['Sleep image', sleep, 'A copy of memory saved so the Mac can wake from deep sleep.'],
    ].map(([t, b, d]) => [b, row(t, fmtBytes(b), d)]));
    const parts = (macos ? head('macOS', 'stPartSystem') + macos : '') + (swap ? head('Swap', 'stPartSwap') + swap : '');
    if (!s.hidden) return close + parts;
    const snap = h.snapshots;
    const snapDetail = snap.count == null ? 'The snapshot list was unavailable.' : `${snap.count} local restore point${snap.count === 1 ? '' : 's'}.` +
      (snap.count > snap.measured ? ` macOS reported private sizes for ${snap.measured} of ${snap.count}.` : '');
    const homeNote = s.fda ? 'These folders were inaccessible during the scan. Scan again after a permission change.'
      : 'Full Disk Access lets Hunt read protected folders. Restart Hunt and scan again after granting access.';
    const hidden = sorted([
      folder('home', 'Protected folders in your home', homeNote,
        s.fda === false && h.folders?.home?.count !== 0 && !s.demo ? '<button class="hbtn" data-act="fda">Grant Full Disk Access</button>' : ''),
      ...systemLines(s, fmtBytes).map(l => l.key === 'snapshots'
        ? [snap.measured ? snap.measuredBytes || 0 : snap.count === 0 ? 0 : -1, row(l.title, l.size, snapDetail + (snap.measured ? share(snap) : '') + ' Time Machine removes older snapshots when space runs low.',
          snap.count > 0 && !s.demo ? `<button class="hbtn" data-act="thinSnapshots" ${thinning ? 'disabled' : ''}>${thinning ? 'Thinning…' : 'Thin local snapshots'}</button>` : ''), snap.count > 0]
        : [s.disk.purgeable, row(l.title, l.size, 'Reported by macOS: space it frees by itself when needed. It can overlap the snapshots above and files, and is already counted in disk usage.')]),
      folder('users', 'Other users’ home folders', 'Each account controls access to its files.'),
      folder('system', 'System-only folders', 'macOS restricts access to these folders.'),
    ]) + (h.other > 0 ? row('Not explained', about(h.other, fmtBytes), 'Data volume usage nothing above accounts for: unmeasured folders and snapshots, filesystem overhead, and changes since the scan.') : '');
    return close + (h.total > 0 || hidden ? head('Hidden by macOS', 'stPartHidden') + hidden : '') + parts;
  }

  // the disk as one ring: macOS, your files, swap, purgeable, free
  function paintHero() {
    const s = S(), d = s.disk;
    if (!d?.total) return;
    const scanned = s.scan?.scanned;
    const files = vol ? d.data : scanned ?? d.data, hidden = vol ? 0 : s.hidden?.total ?? (scanned != null ? Math.max(0, d.data - scanned) : 0);
    const picker = view.querySelector('#stVol');
    const opts = volOptions(roots(), esc, s.demo);
    if (picker.dataset.opts !== opts) { picker.dataset.opts = opts; picker.html = opts; }
    if (picker.value !== (vol || '/')) picker.value = vol || '/';
    const cur = roots().find(v => v.path === (vol || '/')) || { boot: true }, icon = volIcon(cur), iconEl = view.querySelector('#stVolIcon');
    if (iconEl.dataset.icon !== icon) { iconEl.dataset.icon = icon; iconEl.html = I[icon]; }
    view.querySelector('#stVolSpace').textContent = vol ? volSpace(cur, fmtBytes) : ''; // the gauge already shows the startup disk
    const needFda = accessCount(s, fdaChoice);
    const parts = [
      ['macOS', d.system, 'var(--st-sys)'],
      [vol ? 'Used' : 'Your files', files, 'url(#stGrad)'],
      ['Hidden by macOS', hidden, 'var(--st-hidden)'],
      ['Swap', d.swap, 'var(--st-swap)'],
      ['Free', d.free, 'var(--st-free)'],
    ];
    const C = 2 * Math.PI * 50;
    let off = 0;
    view.querySelector('#stGauge').html = `<circle cx="60" cy="60" r="50" class="st-track"/>` + parts.filter(p => p[1] > 0).map(([n, v, c]) => {
      const len = Math.max(0, v / d.total * C - 2), el = `<circle cx="60" cy="60" r="50" stroke="${c}" ${n === 'Hidden by macOS' && s.hidden ? 'data-act="hidden"' : ''} class="${c === 'url(#stGrad)' ? 'st-mine' : ''}" stroke-dasharray="${len} ${C}" stroke-dashoffset="${-off}"><title>${n}: ${approx(v, SEC[n])}</title></circle>`;
      off += v / d.total * C; return el;
    }).join('');
    countTo(view.querySelector('#stFree'), d.folder ? d.data : d.free, big);
    view.querySelector('#stOf').textContent = d.folder ? 'in this folder' : `free of ${fmtBytes(d.total, true)}`;
    const snapshotNote = !hidden && s.hidden?.snapshots.count > 0;
    // nothing to show any more (say the volume read failed): close it rather than leave an empty panel
    if (!(s.hidden && (hidden || snapshotNote) || !vol && hasParts(s))) hiddenOpen = false;
    const disclosure = `data-act="hidden" aria-expanded="${hiddenOpen}" aria-controls="stHiddenDetails"`;
    view.querySelector('#stLegend').html = parts.filter(p => p[1] > 0 && p[0] !== 'Free').map(([n, v, c]) => {
      const measuring = SEC[n] === 'system' && s.parts?.pending;
      const content = `<i style="background:${c === 'url(#stGrad)' ? 'linear-gradient(135deg, var(--accent), #a78bfa)' : c}"></i>${n}<b${measuring ? ' title="Measuring…"' : ''}>${approx(v, SEC[n])}</b>`;
      const opens = n === 'Hidden by macOS' ? s.hidden : !vol && SEC[n] && hasParts(s, SEC[n]);
      return opens ? `<button ${disclosure} data-sec="${SEC[n] || ''}">${content} ${hiddenOpen ? '▴' : '▾'}</button>` : `<span>${content}</span>`;
    }).join('') + (snapshotNote ? `<button ${disclosure}>Time Machine local snapshots <b>${s.hidden.snapshots.count}</b> ${hiddenOpen ? '▴' : '▾'}</button>` : '')
      + (d.purgeable > 0 ? `<span title="Space macOS can reclaim from files, snapshots and caches"><i class="st-stripe"></i>Purgeable<b>${about(d.purgeable, fmtBytes)}</b></span>` : '')
      + (needFda ? `<button class="st-fda-line" data-act="fda" ${s.demo ? 'disabled' : ''}>${I.lock}${needFda} folder${needFda === 1 ? '' : 's'} ${needFda === 1 ? 'needs' : 'need'} Full Disk Access<b>Grant</b></button>` : '');
    const details = view.querySelector('#stHiddenDetails');
    details.hidden = !hiddenOpen || !(s.hidden && (hidden || snapshotNote) || !vol && hasParts(s));
    details.html = details.hidden ? '' : hiddenRows(s);
    const sc = s.scan || {};
    const line = view.querySelector('#stScan');
    if (s.demo) {
      line.html = `<span>Static preview</span><button class="hbtn" data-act="scan"${demoOff()}>${I.scan} Scan</button>`;
    } else if (sc.running) {
      const pct = Math.min(99, sc.bytes / (d.data || 1) * 100);
      line.html = `<div class="st-progress"><i style="width:${pct}%"></i></div><span class="st-live"><b>${(sc.files / 1e6).toFixed(sc.files > 1e6 ? 1 : 2)}M</b> files · <b>${fmtBytes(sc.bytes)}</b> counted · ${Math.round((Date.now() - sc.started) / 1000)}s</span>
        <button class="hbtn" data-act="scan">${I.stop} Stop</button>`;
    } else {
      line.html = sc.at ? `<span>${I.clock} Scanned ${{ today: new Date(sc.at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }), yesterday: 'yesterday' }[ago(Date.now() - sc.at)] ?? ago(Date.now() - sc.at) + ' ago'} in ${Math.round(sc.took / 1000)}s</span><button class="hbtn" data-act="scan">${I.scan} Scan again</button>`
        : `<span>See what fills your disk, folder by folder. Reading it takes about half a minute; nothing changes.</span><button class="hbtn primary" data-act="scan">${I.scan} Scan</button>`;
    }
    const rc = view.querySelector('#stReclaim');
    rc.hidden = !s.clean && !s.found;
    // the whole Clean list, so onboarding's "you could free" adds up here; nothing picked: just that
    const none = !s.clean;
    view.querySelector('#stReclaimK').textContent = none ? 'Found' : 'Safe to clean';
    view.querySelector('#stFound').textContent = !none && s.found > s.clean ? `of ${fmtBytes(s.found)} found · ` : '';
    countTo(view.querySelector('#stReclaimN'), (none ? s.found : s.clean) || 0, big);
    paintNotes();
    const empty = view.querySelector('#stEmpty');
    // every scan gets the radar; a rescan shows it over the old map, dimmed
    empty.hidden = !!tree && !sc.running;
    empty.classList.toggle('over', !!tree);
    const mode = sc.running ? 'scan' : 'idle';
    if (empty.dataset.mode !== mode) { // rewriting it on every tick restarts the spin
      empty.dataset.mode = mode;
      empty.innerHTML = sc.running ? `<div class="st-radar"></div><p>Reading every folder…</p>` : `<p>${s.demo ? 'No scan data' : 'Scan to see the map'}</p>`;
    }
  }
  function paintNotes() {
    const s = S(), notes = [];
    let asked = false; try { asked = !!localStorage.getItem('hunt:storage-fda'); } catch {}
    if (s.fda === false && !asked && s.scan?.at) notes.push(`<div class="st-note">${I.lock}<span><b>Desktop, Documents, Downloads and app containers aren't counted.</b> macOS asks before an app reads them; Hunt skipped them so you got no prompts.</span><button class="hbtn" data-act="fda">Allow Full Disk Access</button><button class="hbtn ghost" data-act="fdaNo">Not now</button></div>`);
    view.querySelector('#stNotes').html = notes.join('');
  }

  function renderCrumbs() {
    if (!tree) return;
    const parts = atRoot(tree.path) ? [] : tree.path.slice(vol && tree.path.startsWith(vol + '/') ? vol.length : 0).split('/').filter(Boolean);
    let acc = vol || '';
    const crumbs = parts.map(p => { acc += '/' + p; return `<span>›</span><button data-act="crumb" data-path="${esc(acc)}">${esc(p)}</button>`; });
    view.querySelector('#stCrumbs').html = `<button data-act="crumb" data-path="${esc(vol || '/')}">${esc(rootName())}</button>` + (crumbs.length > 3 ? `<span>›</span><button class="st-more" data-act="crumb" data-path="${esc((vol || '') + '/' + parts.slice(0, -3).join('/'))}" title="${esc(parts.slice(0, -3).join(' › '))}">…</button>` + crumbs.slice(-3).join('') : crumbs.join(''));
  }

  // the list beside the map: this level's items, biggest first
  function rowBinItem(target) {
    const row = target.closest('.st-row');
    const node = tree?.kids?.[row?.dataset.i];
    if (!node || !row.dataset.path) return;
    return { path: row.dataset.path, name: node.n, size: node.s, color: row.querySelector('.st-sw').style.background };
  }
  function renderList() {
    if (!tree) return;
    const q = (document.getElementById('searchInput')?.value || '').toLowerCase();
    const top = shapes.filter(s => s.depth === 1 && (!q || s.node.n.toLowerCase().includes(q)));
    const index = new Map(tree.kids?.map((n, i) => [n, i]));
    const max = Math.max(1, ...top.map(s => s.node.s));
    view.querySelector('#stList').html = `<div class="st-list-head"><span>${esc(tree.n === 'Macintosh HD' ? 'Macintosh HD' : tree.n)}</span><b>${fmtBytes(tree.s)}</b></div>` + top.map((s, i) => {
      const n = s.node, can = s.path && !n.v;
      const sub = n.v === 'hidden' ? 'Show what the scan could identify' : n.v === 'system' ? 'The sealed system, its recovery and updates' : n.v === 'swap' ? 'Memory macOS moved to disk' : n.v === 'pooled' ? 'Hard links and clones that folders in here share: counted once, here' : n.rest != null ? `${n.rest} items each too small to draw` : n.fold ? 'Counted as one' : n.closed ? 'macOS keeps this one private' : n.d ? `${(n.f || 0).toLocaleString()} file${n.f === 1 ? '' : 's'}` : 'File';
      if (n.v === 'hidden' && S().hidden || (n.v === 'system' || n.v === 'swap') && hasParts(S(), n.v)) return `<button class="st-row st-hidden-toggle" data-i="${index.get(n)}" data-sec="${n.v === 'hidden' ? '' : n.v}" data-act="hidden" aria-expanded="${hiddenOpen}" aria-controls="stHiddenDetails">
        <i class="st-sw" style="background:${s.fill}"></i><span class="st-row-main"><span class="st-row-name">${esc(n.n)}</span><span class="st-row-sub">${sub}</span></span>
        <b class="st-row-size">${approx(n.s, n.v)}</b><span>${hiddenOpen ? '▴' : '▾'}</span></button>`;
      const id = 'st-' + i;
      const menu = can ? `<button class="actions-trigger" aria-label="Actions" onclick="event.stopPropagation();toggleActionsMenu('${id}',this)">⋯</button><div class="actions-menu" id="menu-${id}">
        ${n.d && !n.fold && !n.closed ? `<button data-st-action="open" data-path="${esc(s.path)}">Open</button>` : ''}
        <button data-st-action="reveal" data-path="${esc(s.path)}"${demoOff()}>Show in Finder</button><button data-st-action="copy" data-path="${esc(s.path)}">Copy path</button>
        ${vol ? '' : `<div class="actions-divider"></div><button class="danger" data-st-action="bin" data-path="${esc(s.path)}" data-name="${esc(n.n)}" data-size="${n.s}" data-color="${s.fill}"${demoOff()}>Add to the bin</button>`}</div>` : '<span></span>';
      return `<div class="st-row${hot === s ? ' hot' : ''}" data-i="${index.get(n)}" ${can ? `data-path="${esc(s.path)}"` : ''} ${n.d && can && !n.fold && !n.closed ? 'data-act="open"' : ''}>
        <i class="st-sw" style="background:${s.fill}"></i>
        <div class="st-row-main"><div class="st-row-name">${esc(n.rest != null ? 'Smaller items' : n.n)}</div><div class="st-row-sub">${sub}</div>
          <div class="st-row-bar"><i style="width:${n.s / max * 100}%;background:${s.fill}"></i></div></div>
        <b class="st-row-size">${fmtBytes(n.s)}</b>${menu}</div>`;
    }).join('') + (q && !top.length ? emptyMatch('folders') : '');
  }
  function highlight() { view.querySelectorAll('.st-row').forEach(r => r.classList.toggle('hot', !!hot && hot.path != null && r.dataset.path === hot.path)); }

  // ── Clean ──
  let reviewing = false; // a minimized clean still consults the current picks
  let opening = null; // the group just opened: only its rows play their entrance
  function renderClean() {
    const box = view.querySelector('#stClean');
    if (!box) return;
    // a scan in flight: the radar, here as on the map (built once, so the spin never restarts)
    const mode = S().scan?.running ? 'scan' : !items ? 'idle' : '';
    if (mode) {
      if (box.dataset.mode !== mode) box.innerHTML = mode === 'scan' ? `<div class="st-clean-empty"><div class="st-radar"></div><p>Looking for what can go…</p></div>` : `<div class="st-clean-empty"><p>Scan to see what can go.</p></div>`;
      box.dataset.mode = mode;
      return;
    }
    box.dataset.mode = '';
    const shown = visible();
    if (!shown.length) { box.html = items.length ? emptyMatch('items') : emptyHero({ tab: 'storage', tone: 'green', title: 'Nothing worth cleaning', text: 'No stale builds, big caches or leftovers. Hunt looks again on every scan.' }); paint(); return; }
    const regions = Live.regions();
    regions.render(box, `<div class="st-groups">` + Object.keys(GROUPS).map(g => {
      const list = shown.filter(i => i.group === g);
      if (!list.length) return '';
      const total = list.reduce((a, i) => a + i.size, 0), sel = list.filter(i => picked.has(i.id)).reduce((a, i) => a + i.size, 0);
      const open = openGroups.has(g), all = list.filter(i => !i.blocked).every(i => picked.has(i.id));
      return `<section class="st-group${open ? ' open' : ''}" style="--g:var(--st-${g})">
        <header data-act="group" data-v="${g}"><span class="st-gicon">${I[g] || I.folder}</span>
          <div class="st-gtext"><b>${GROUPS[g][0]}</b><span>${GROUPS[g][1]}</span></div>
          <div class="st-gsize">${sel ? `<b>${big(sel)}</b>` : '<b class="st-none">None picked</b>'}<span>of ${fmtBytes(total)} · ${list.length} item${list.length > 1 ? 's' : ''}</span></div>
          <span class="st-chev">${I.up}</span></header>
        <div class="st-gbar">${list.slice(0, 40).map(i => `<i class="${picked.has(i.id) ? 'on' : ''}" style="flex:${i.size}" title="${esc(i.title)} · ${fmtBytes(i.size)}"></i>`).join('')}</div>
        ${open ? `<div class="st-items${opening === g ? ' enter' : ''}"><div class="st-items-head"><button class="linkish" data-act="allg" data-v="${g}">${all ? 'Pick none' : 'Pick all'}</button></div><div ${regions.list(list.map((i, n) => [i.id, row(i, n)]))}></div></div>` : ''}
      </section>`;
    }).join('') + `</div>`);
    const sel = items.filter(i => picked.has(i.id));
    const foot = view.querySelector('#stFoot');
    if (!foot.firstChild) foot.innerHTML = `<span><b id="stFootN"></b><em id="stFootK"></em></span><button class="st-go" data-act="review">Review ${I.spark}</button>`;
    countTo(foot.querySelector('#stFootN'), pickedBytes(), big);
    foot.querySelector('#stFootK').textContent = `${sel.length} item${sel.length === 1 ? '' : 's'} picked`;
    paint();
  }
  const pickedBytes = () => (items || []).filter(i => picked.has(i.id)).reduce((a, i) => a + i.size, 0);
  function visible() {
    const q = (document.getElementById('searchInput')?.value || '').toLowerCase();
    return (items || []).filter(i => !q || (i.title + ' ' + (i.path || '') + ' ' + (i.cmd || '')).toLowerCase().includes(q));
  }
  function row(i, n = 0) {
    const [label] = HOW[i.how];
    const where = i.how === 'command' ? `<code>${esc(i.cmd)}</code>` : `<span class="st-path">${esc(tilde(i.path || ''))}</span>`;
    return `<label class="st-item${i.blocked ? ' blocked' : ''}" style="--i:${Math.min(n, 12)}">
      <input type="checkbox" data-pick="${esc(i.id)}" ${picked.has(i.id) ? 'checked' : ''} ${i.blocked ? 'disabled' : ''}>
      <div class="st-item-main"><div class="st-item-title">${esc(i.title)}${i.age != null && i.group === 'builds' ? `<em>untouched ${ago(i.age)}</em>` : ''}</div>
        <div class="st-item-sub">${where}</div>
        <div class="st-item-after"><span class="st-how st-how-${i.how}">${HOW[i.how][2]}${label}</span>${esc(i.blocked || i.after)}${tabShown('jobs') && window.HuntViews?.jobs?.autoCleaner(i.id) ? `<button type="button" class="linkish st-auto" data-act="autoclean" data-v="${esc(i.id)}"${demoOff()}>Clean automatically…</button>` : ''}</div></div>
      <b class="st-item-size">${i.shared ? `${fmtBytes(i.size + i.shared)}<em title="Other folders share ${esc(fmtBytes(i.shared))} of it (hard links or clones): that stays on disk until they go too">shared, frees ${fmtBytes(i.size)}</em>` : i.how === 'command' && i.size === 0 ? '?' : fmtBytes(i.size)}</b></label>`;
  }

  // Claude if it's installed, else whichever agent is
  const reviewer = () => { const d = Hunt.sourceData.agents, l = d?.enabled ? d.agents.filter(a => a.installed) : []; return l.find(a => a.id === 'claude') || l[0]; };

  // ── Review: the whole plan, then each item one at a time with the disk filling back up ──
  async function review() {
    // one clean at a time: a minimized one comes back instead of a second sheet over the same items
    if (sheetOpen()) return;
    const sel = items.filter(i => picked.has(i.id));
    if (!sel.length) return;
    reviewing = true;
    const d = S().disk || { total: 1, free: 0 }, total = sel.reduce((a, i) => a + i.size, 0);
    const by = h => sel.filter(i => i.how === h);
    const ov = document.createElement('div');
    ov.className = 'st-review-ov';
    const C = d?.total || 1;
    ov.innerHTML = `<div class="st-review" role="dialog" aria-modal="true">
      <button class="st-min" id="stRvMin" title="Minimize: keeps cleaning in a pill at the bottom" aria-label="Minimize" hidden><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M5 12h14"/></svg></button>
      <h3>Clean <span id="stRvTotal">${fmtBytes(total)}</span></h3>
      <div class="st-diskbar"><i class="used" style="width:${(1 - d.free / C) * 100}%"></i><i class="gain" id="stGain" style="width:0%"></i></div>
      <div class="st-diskline"><span>${fmtBytes(d.free)} free now</span><span class="st-arrow">→</span><b id="stAfter"></b></div>
      <div class="st-plan">${['delete', 'command', 'trash'].map(h => {
        const l = by(h); if (!l.length) return '';
        return `<div class="st-plan-g"><div class="st-plan-h">${HOW[h][2]}<b>${HOW[h][0]}</b><span>${HOW[h][1]}</span><em>${fmtBytes(l.reduce((a, i) => a + i.size, 0))}</em></div>
          <ul>${l.map(i => `<li data-id="${esc(i.id)}"><span class="st-st"></span><span class="st-plan-t">${esc(i.title)}</span><span class="st-plan-p" title="${esc(i.path || i.cmd)}">${esc(tail(i.how === 'command' ? i.cmd : tilde(i.path || '')))}</span><b>${fmtBytes(i.size)}</b></li>`).join('')}</ul></div>`;
      }).join('')}</div>
      <p class="st-fine">Only what's listed here is touched. Each step is logged in Hunt's data folder.</p>
      <div class="st-review-btns">${reviewer() ? `<button class="sel-ask ask-${esc(reviewer().id)} st-ask" id="stRvAsk" title="${esc(reviewer().label)} reads each folder and flags anything that isn't safe to lose. Read-only: it can't delete anything.">${window.HuntGlyph?.(reviewer().id) || ''}<span>Ask ${esc(reviewer().label)}</span></button>` : ''}<button class="hbtn" id="stRvCancel">Cancel</button><button class="st-go" id="stRvGo">Clean ${fmtBytes(total)}</button></div>
    </div>`;
    document.body.appendChild(ov);
    const close = () => { if (ov.dataset.running) return; reviewing = false; if (!canvas) picked.clear(); pill?.remove(); ov.classList.remove('in'); setTimeout(() => ov.remove(), 200); document.removeEventListener('keydown', key); };
    const key = e => { if (e.key === 'Escape' && !ov.dataset.running && !ov.classList.contains('min')) close(); };
    // Minimized: the sheet folds into a pill at the bottom left that keeps counting; a click opens it again
    const prog = new CleanProgress(sel.length);
    const paintProjection = () => {
      const { freeAfter, gainPercent } = prog.projection(d.free, C, CleanProgress.estimate(sel));
      ov.querySelector('#stAfter').textContent = `${fmtBytes(freeAfter)} free after`;
      ov.querySelector('#stGain').style.width = `${gainPercent}%`;
    };
    requestAnimationFrame(() => { ov.classList.add('in'); paintProjection(); });
    let pill = null;
    const paintPill = () => {
      if (!pill) return;
      const C2 = 2 * Math.PI * 16, k = prog.fraction;
      // built once: repainting would restart the spinning spark from 0deg each step
      if (!pill.firstChild) pill.innerHTML = `<span class="st-pill-ico" aria-hidden="true"><svg class="st-pill-ring" viewBox="0 0 40 40" width="34" height="34"><circle cx="20" cy="20" r="16"/><circle class="st-pill-arc" cx="20" cy="20" r="16"/></svg><span class="st-pill-spin"></span></span>
        <span class="st-pill-t"><em></em><b></b></span>`;
      const ico = prog.label === 'Cleaned' ? 'check' : prog.done ? 'stop' : 'spark', box = pill.querySelector('.st-pill-spin');
      if (box.dataset.ico !== ico) { box.dataset.ico = ico; box.innerHTML = I[ico]; }
      pill.classList.toggle('done', prog.done);
      pill.querySelector('.st-pill-arc').setAttribute('stroke-dasharray', `${(C2 * k).toFixed(1)} ${C2.toFixed(1)}`);
      pill.querySelector('.st-pill-t em').textContent = prog.label;
      pill.querySelector('.st-pill-t b').textContent = `${fmtBytes(prog.freed)} freed`;
    };
    const minimize = () => {
      ov.classList.add('min'); ov.inert = true; // hidden sheet takes no keys either
      if (!pill) { pill = document.createElement('button'); pill.className = 'st-pill'; pill.title = 'Open the clean'; pill.onclick = restore; document.body.appendChild(pill); }
      paintPill(); pill.focus();
    };
    const restore = () => { ov.inert = false; ov.classList.remove('min'); pill?.remove(); pill = null; ov.querySelector('.st-review-btns button')?.focus(); };
    ov.querySelector('#stRvMin').onclick = minimize;
    document.addEventListener('keydown', key);
    ov.addEventListener('click', e => { if (e.target === ov && !ov.dataset.running) close(); });
    ov.querySelector('#stRvCancel').onclick = close;
    const ask = ov.querySelector('#stRvAsk'), go = ov.querySelector('#stRvGo');
    if (S().demo && ask) { ask.disabled = true; ask.title = DEMO_TIP; }
    if (ask) ask.onclick = async () => {
      const a = reviewer(), top = [...sel].sort((x, y) => y.size - x.size).slice(0, 40); // the agent takes 40 items
      ask.disabled = go.disabled = true;
      const request = `Hunt is about to free disk space by cleaning the ${sel.length === 1 ? "item" : `${sel.length} items`} below${sel.length > top.length ? ` (the ${top.length} biggest shown)` : ''}. Check each one and tell me if any isn't safe to lose: uncommitted or unpushed work, files that can't be rebuilt or downloaded again, something a running app or project still needs. Say plainly which are fine.`;
      const res = await sourceAction('agents', 'start', { agent: a.id, request, readOnly: true, cwd: '',
        items: top.map(i => ({ kind: 'folder', name: i.title, facts: { path: i.path, size: fmtBytes(i.size), how: HOW[i.how]?.[0], command: i.cmd, after: i.after, untouched: i.age ? ago(i.age) : '' } })) });
      ask.disabled = go.disabled = false;
      if (!res) return;
      close();
      window.HuntAgents?.show(res.id, { session: res.session, agent: a.id, label: a.label, request, readOnly: true });
    };
    ov.querySelector('#stRvGo').onclick = async () => {
      ov.dataset.running = '1';
      ov.querySelector('#stRvMin').hidden = false;
      ov.querySelector('.st-review h3').firstChild.textContent = 'Freed ';
      countTo(ov.querySelector('#stRvTotal'), 0, fmtBytes);
      ov.querySelector('.st-review-btns').innerHTML = `<span class="st-running">Cleaning…</span><button class="hbtn st-stop" id="stRvStop">${I.stop} Stop</button>`;
      const stopBtn = ov.querySelector('#stRvStop');
      let activeStep = null;
      stopBtn.onclick = async () => {
        prog.stopRequested = true;
        stopBtn.disabled = true;
        stopBtn.textContent = prog.label;
        paintPill();
        const step = activeStep;
        if (step) {
          const r = await sourceAction('storage', 'stopClean', { step });
          if (!r && activeStep === step) { stopBtn.textContent = 'Retry Stop'; stopBtn.disabled = false; }
        }
      };
      for (const [index, i] of sel.entries()) {
        if (prog.skip(picked.has(i.id))) continue; // unpicked while minimized
        const li = ov.querySelector(`li[data-id="${CSS.escape(i.id)}"]`);
        li.classList.add('doing'); li.scrollIntoView({ block: 'nearest' });
        prog.n = index; paintPill();
        activeStep = i.how === 'command' ? crypto.getRandomValues(new Uint32Array(4)).join('-') : null;
        let reason;
        const r = await sourceAction('storage', 'run', { id: i.id, step: activeStep }, message => { reason = message; });
        activeStep = null;
        li.classList.remove('doing');
        prog.finishStep(index, i.how, r);
        if (r?.stopped) {
          li.classList.add('stopped');
          reason = 'Stopped';
        } else if (r) {
          li.classList.add('done'); li.querySelector('.st-st').innerHTML = I.check;
          picked.delete(i.id);
        } else {
          li.classList.add('failed');
          reason ||= "Couldn't clean this item.";
        }
        if (reason) {
          const detail = document.createElement('span');
          detail.className = 'st-plan-reason';
          detail.textContent = reason;
          li.appendChild(detail);
        }
        countTo(ov.querySelector('#stRvTotal'), prog.freed, fmtBytes);
        paintPill();
      }
      reviewing = false;
      prog.done = true;
      paintProjection();
      const { stopped, skipped, failed } = prog;
      paintPill();
      ov.querySelector('.st-review-btns').innerHTML = `${stopped ? '<span class="st-running">Stopped</span>' : ''}${skipped ? `<span class="st-running">${skipped} skipped</span>` : ''}${failed ? `<span class="st-fail">${failed} couldn't be cleaned</span>` : ''}<button class="st-go" id="stRvDone">Done</button>`;
      if (!stopped && !failed) {
        ov.querySelector('.st-review').classList.add('celebrate');
        burst(ov.querySelector('.st-review h3'));
      }
      delete ov.dataset.running;
      ov.querySelector('#stRvDone').onclick = close;
      if (!canvas) { picked.clear(); loadedAt = 0; return; } // left the Storage tab meanwhile: reload on return
      await load(); // a stopped prune may have removed the folder the map was showing
    };
  }
  // an app quit or opened since the scan: "Quit X first" follows it while the Clean list is up
  async function recheck() {
    if (Hunt.tab !== 'storage' || ui.pane !== 'clean' || !items || document.hidden || document.querySelector('.st-review-ov')) return;
    const n = loads, c = await sourceAction('storage', 'clean');
    if (n !== loads) return; // a rescan landed meanwhile
    const key = l => JSON.stringify(l.map(i => [i.id, i.size, i.blocked]));
    if (!c?.items || key(c.items) === key(items)) return;
    items = c.items;
    picked = new Set(items.filter(i => !i.blocked && picked.has(i.id)).map(i => i.id));
    renderClean();
  }
  function burst(at) {
    if (!matchMedia('(prefers-reduced-motion: no-preference)').matches) return;
    const box = document.createElement('div'); box.className = 'st-burst';
    for (let k = 0; k < 18; k++) { const p = document.createElement('i'); p.style.setProperty('--a', `${k * 20}deg`); p.style.setProperty('--d', `${40 + (k % 3) * 18}px`); p.style.background = `hsl(${HUES[k % HUES.length]} 75% 62%)`; box.appendChild(p); }
    at.appendChild(box); setTimeout(() => box.remove(), 900);
  }

  // Ask Hunt's "Show it in Hunt": the disk ('disk'), what Hunt would clean ('clean') or one item of that list ('clean:<id>')
  let revealTimer;
  function reveal(key) {
    const id = key.startsWith('clean:') ? key.slice(6) : null, disk = key === 'disk';
    let n = 0, waited = 0, ready = false, ids, scrolled = false;
    const end = () => { clearInterval(revealTimer); view.querySelectorAll('.row-hit').forEach(r => r.classList.remove('row-hit')); };
    const step = () => {
      if (Hunt.tab !== 'storage') return end();
      if (!ready) {
        if (canvas && vol) pickVolume('/');
        if (!canvas || !disk && !items) { if (++waited > 100) end(); return; } // the tab or its list is still loading
        ready = true;
        const pane = disk ? 'map' : 'clean';
        if (ui.pane !== pane) onAction({ dataset: { act: 'pane', v: pane } });
        if (!disk) {
          if (document.getElementById('searchInput').value) document.getElementById('clearBtn').click();
          const list = items.filter(i => id == null ? i.pick && !i.blocked : i.id === id);
          if (id != null && !list.length) { end(); return showToast('That is no longer on the Clean list', 'warn'); }
          ids = new Set(list.map(i => i.id));
          list.forEach(i => openGroups.add(i.group));
          renderClean();
        }
      }
      const rows = disk ? [view.querySelector('.st-hero')] : [...view.querySelectorAll('#stClean [data-pick]')].filter(b => ids.has(b.dataset.pick)).map(b => b.closest('.st-item'));
      rows.forEach(r => r.classList.add('row-hit'));
      if (rows[0] && !scrolled) { scrolled = true; window.scrollStarts?.(); rows[0].scrollIntoView({ block: 'center', behavior: 'smooth' }); }
      if (++n > 22) end();
    };
    end();
    revealTimer = setInterval(step, 150);
    step();
  }

  let lastQ = '';
  window.addEventListener('hunt-bin-stale', () => { loadedAt = 0; });
  window.HuntDiskLayout = { sunLayout, treeLayout, hsl, ink }; // a machine's Storage tab draws the same map (machine-disk.js)
  HuntViews.storage = {
    // the last cleanup scan's rows, for the Jobs composer's size hints (null before Storage has loaded)
    cleanItems: () => items,
    reveal,
    leave() {
      loads++;
      clearInterval(recheckTimer);
      resize?.disconnect();
      events.clear();
      visit++;
      cancelAnimationFrame(layoutFrame);
      cancelAnimationFrame(anim);
      for (const el of view.querySelectorAll('[data-raf]')) {
        cancelAnimationFrame(+el.dataset.raf);
        delete el.dataset.raf;
        delete el.dataset.v; // finish an interrupted count on return
      }
      window.HuntDupes?.unmount(true);
      window.HuntLarge?.unmount(true);
      window.HuntUninstall?.unmount(true);
      window.HuntBin?.unmount();
      const tip = view.querySelector('#stTip'); if (tip) tip.hidden = true;
      if (hot) { hot = null; highlight(); }
      canvas = ctx = dragSrc = null;
      if (loading) loadedAt = loading = 0; // a cancelled load fetches again on return
    },
    release() {
      const surface = view.querySelector('#stCanvas');
      if (surface) surface.width = surface.height = 0;
      raw = tree = items = freed = null;
      loadedAt = 0;
      window.HuntDupes?.unmount();
      window.HuntLarge?.unmount();
      window.HuntUninstall?.unmount();
      shapes = [];
      hiddenOpen = false;
      if (!reviewing) picked.clear();
    },
    render() {
      if (Hunt.tab !== 'storage' || !Hunt.sourceData.storage) return;
      // the picked disk was unmounted: back to the startup disk
      askVolumes(!canvas);
      if (folder && Hunt.sourceData.storage.vol?.gone === folder.path) folder = null; // its disk unmounted (the backend checks)
      if (vol && !roots().some(v => v.path === vol)) return pickVolume('/');
      if (!canvas) {
        if (S().demo && ui.pane !== 'large') ui.pane = 'map';
        build(); if (ui.pane === 'apps') showApps(); if (ui.pane === 'dupes') showDupes(); if (ui.pane === 'large') showLarge();
      }
      paint();
      paintHero();
      const { at, scanned } = S().scan || {};
      if (vol && !at && raw) clearMap(); // the backend let that disk's map go
      if (raw?.path === '/' && raw.s === scanned && S().hidden && S().hidden.total !== mapHidden) setTree(raw);
      if (at && (at !== loadedAt || scanned !== loadedScanned)) load();
      else if (!items || S().scan?.running || view.querySelector('#stClean')?.dataset.mode === 'scan') renderClean();
      window.HuntLarge?.refresh();
      const q = document.getElementById('searchInput')?.value || '';
      if (q !== lastQ) { lastQ = q; renderList(); renderClean(); window.HuntUninstall?.search(); window.HuntDupes?.search(); window.HuntLarge?.search(); }
    },
    exportRows: () => null,
  };
})();
