// A machine's Storage tab: what fills one of its disks, read over your own SSH (sources/machines/disk.rs).
// The same rings and boxes as Hunt's Storage tab (storage.js lays them out). Read only, except for the
// cleanups at the bottom: a fixed command in your own terminal, or Docker's own cleanup through the agent.
(function () {
  const svg = viewIcon;
  const I = {
    disk: svg('<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M3 14h18M7 17h.01"/>', 15),
    scan: svg('<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/>', 13),
    stop: svg('<rect x="6" y="6" width="12" height="12" rx="2"/>', 11),
    sun: svg('<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3.5"/><path d="M12 3v5.5M20 16l-5-2.5"/>', 15),
    tree: svg('<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M12 3v18M12 11h9"/>', 15),
  };
  // where a package manager or the journal keeps what it can fetch again or let go: [id, folder, name, command, what happens]
  const CLEAN = [
    ['apt', '/var/cache/apt/archives', 'Downloaded packages', 'apt-get clean', 'apt downloads them again if it needs them'],
    ['dnf', '/var/cache/dnf', 'Downloaded packages', 'dnf clean packages', 'dnf downloads them again if it needs them'],
    ['dnf', '/var/cache/libdnf5', 'Downloaded packages', 'dnf clean packages', 'dnf downloads them again if it needs them'],
    ['yum', '/var/cache/yum', 'Downloaded packages', 'yum clean packages', 'yum downloads them again if it needs them'],
    ['pacman', '/var/cache/pacman/pkg', 'Downloaded packages', 'pacman -Sc', 'Keeps the ones installed now, and asks first'],
    ['apk', '/var/cache/apk', 'Downloaded packages', 'apk cache clean', 'apk downloads them again if it needs them'],
    ['journal', '/var/log/journal', 'System logs', 'journalctl --vacuum-size=200M', 'Keeps the newest 200 MB. Older logs are gone for good'],
  ];
  const DOCKER = [
    ['images', 'docker-prune-images', 'Unused Docker images', 'Images no container uses. Docker downloads or builds them again when one needs them'],
    ['buildCache', 'docker-prune-build', 'Docker build cache', 'The next build takes longer'],
    ['containers', 'docker-prune-containers', 'Stopped containers', 'Removes every stopped container and what was written inside it. Volumes stay'],
  ];
  const WORTH = 50 * 1048576;
  let slot, m, bytes, canvas, shapes = [], hot = null, mode = 'sun', W = 0, H = 0, timer, busy = 0, resize;
  try { mode = localStorage.getItem('hunt:machine-disk') === 'tree' ? 'tree' : 'sun'; } catch {}
  const state = new Map(); // machine id -> { mount, scan, tree, started, path }
  const of = id => { if (!state.has(id)) state.set(id, { path: [] }); return state.get(id); };
  const disks = () => (m.snap?.disks || []).filter(d => d.mount.startsWith('/'));
  const disk = () => { const s = of(m.id), l = disks(); return l.find(d => d.mount === s.mount) || l.find(d => d.mount === '/') || l[0]; };
  const shown = () => slot?.isConnected && !!slot.offsetParent;

  // what this level shows, and the full path it stands for
  function level(s) {
    let node = s.tree, path = s.tree.n;
    for (const n of s.path) {
      const next = node.kids?.find(k => k.n === n && k.rest == null);
      if (!next?.kids) { s.path = []; return level(s); }
      node = next; path = `${path === '/' ? '' : path}/${n}`;
    }
    if (s.path.length) return { ...node, path };
    // space in use that no folder accounts for
    const lost = (disks().find(d => d.mount === s.tree.n)?.used || 0) - node.s;
    const kids = lost > Math.max(node.s / 50, 1e8) ? [...(node.kids || []), { n: 'Not counted', s: lost, v: 'hidden' }].sort((a, b) => b.s - a.s) : node.kids || [];
    return { ...node, path, s: kids === node.kids ? node.s : node.s + Math.max(0, lost), kids };
  }
  function find(tree, path) {
    const root = tree.n === '/' ? '' : tree.n;
    if (!path.startsWith(root + '/')) return null;
    return path.slice(root.length + 1).split('/').reduce((n, part) => n?.kids?.find(k => k.n === part && k.rest == null), tree);
  }

  function cleanups(s) {
    const out = CLEAN.flatMap(([id, folder, name, cmd, after]) => {
      const n = find(s.tree, folder), size = n ? n.s - (id === 'journal' ? 200 * 1048576 : 0) : 0;
      return size > WORTH ? [{ size, name, cmd, after, btn: `<button class="hbtn" data-act="clean" data-v="${id}">Clean…</button>` }] : [];
    });
    if (m.scope?.containers) for (const [k, action, name, after] of DOCKER) {
      const size = m.snap?.dockerDisk?.[k]?.reclaimable || 0;
      if (size > WORTH) out.push({ size, name, after, btn: m.scope.actions ? `<button class="hbtn" data-act="prune" data-v="${action}">Clean…</button>` : '<span class="hcap">Needs actions allowed for this machine</span>' });
    }
    return out.sort((a, b) => b.size - a.size);
  }

  function html() {
    const s = of(m.id), d = disk(), scan = s.scan || {}, online = m.status === 'online';
    if (!d) return emptyHero({ title: 'No disks shared', text: 'Check that the agent shares System on this machine.' });
    const free = Math.max(0, d.total - d.used), pct = d.total ? d.used / d.total * 100 : 0, mine = s.tree && s.tree.n === d.mount;
    const l = mine && level(s);
    const pick = disks().length > 1 ? `<select class="filter-select st-vol" data-disk aria-label="Disk">${disks().map(x => `<option value="${esc(x.mount)}"${x.mount === d.mount ? ' selected' : ''}>${esc(x.mount)}</option>`).join('')}</select>` : `<b>${esc(d.mount)}</b>`;
    const run = scan.running && scan.mount === d.mount;
    const status = run ? `<span>Reading… ${(scan.files || 0).toLocaleString()} files so far</span><button class="hbtn ghost" data-act="stop">${I.stop} Stop</button>`
      : `${mine && s.at ? `<span>Read ${timeAgo(s.at)}</span>` : ''}<button class="hbtn" data-act="scan"${online ? '' : ' disabled title="This machine isn\'t online"'}>${I.scan} ${mine ? 'Read again' : 'See what fills it'}</button>`;
    const note = !run && scan.error && scan.mount === d.mount ? `<div class="md-note warn">${esc(scan.error)}</div>`
      : mine && s.denied ? `<div class="md-note">${s.denied.toLocaleString()} folder${s.denied === 1 ? '' : 's'} couldn't be read${s.root ? '' : ': connect as root, or as someone whose sudo asks for no password, to see everything'}.</div>` : '';
    const head = `<div class="md-hero"><div class="md-top"><span class="st-vol-wrap">${I.disk}${pick}</span><span class="md-free"><b>${bytes(free)}</b> free of ${bytes(d.total)}</span><span class="md-act">${status}</span></div>
      <span class="hbar md-bar"><i style="width:${pct.toFixed(1)}%;background:${pct > 90 ? 'var(--red)' : pct > 80 ? 'var(--yellow)' : '#34d399'}"></i></span>${note}</div>`;
    if (!mine) return head + (run ? '' : `<p class="hcap mnote">Hunt reads folder sizes with your own SSH login (${esc(m.ssh || m.host)}), at low priority. It changes nothing there.</p>`);
    const parts = s.path, max = Math.max(1, ...(l.kids || []).map(k => k.s));
    const crumb = (n, i) => `<button data-act="crumb" data-v="${i}">${esc(n)}</button>`;
    const rows = shapes.filter(x => x.depth === 1).map((x, i) => {
      const n = x.node, sub = n.v ? 'Folders this login can\'t read, snapshots, or deleted files still in use' : n.rest != null ? 'Each too small to list' : n.kids ? 'Folder' : n.d ? 'Folder of small files' : 'File', id = `md-${i}`;
      const menu = x.path ? `<button class="actions-trigger" aria-label="Actions" onclick="event.stopPropagation();toggleActionsMenu('${id}',this)">⋯</button><div class="actions-menu" id="menu-${id}"><button data-v="${esc(x.path)}" onclick="closeAllMenus();copyText(this.dataset.v, 'Path')">Copy path</button></div>` : '<span></span>';
      return `<div class="st-row" data-i="${i}" ${n.kids ? `data-act="open" data-v="${esc(n.n)}" role="button" tabindex="0"` : ''}><i class="st-sw" style="background:${x.fill}"></i>
        <div class="st-row-main"><div class="st-row-name" title="${esc(x.path || '')}">${esc(n.n)}</div><div class="st-row-sub">${sub}</div><div class="st-row-bar"><i style="width:${(n.s / max * 100).toFixed(1)}%;background:${x.fill}"></i></div></div>
        <b class="st-row-size">${bytes(n.s)}</b>${menu}</div>`;
    }).join('');
    const clean = cleanups(s);
    return head + `<div class="st-bar"><div class="st-crumbs">${[s.tree.n, ...parts].map(crumb).join('<span>›</span>')}</div>
        <div class="tp-periods st-modes">${[['sun', 'Rings'], ['tree', 'Boxes']].map(([k, t]) => `<button data-act="mode" data-v="${k}" title="${t}" aria-label="${t}" aria-checked="${k === mode}" role="radio">${I[k]}</button>`).join('')}</div></div>
      <div class="st-map"><div class="st-canvas"><canvas></canvas></div><div class="st-list"><div class="st-list-head"><span>${esc(parts.at(-1) || s.tree.n)}</span><b>${bytes(l.s)}</b></div>${rows}</div></div>
      ${clean.length ? `<section class="mgroup md-clean"><h4>What can go</h4><div class="mlist">${clean.map(c => `<div class="mlistrow"><span><b>${c.name}</b><em>${c.after}${c.cmd ? ` · <code>${c.cmd}</code>` : ''}</em></span><b>${bytes(c.size)}</b>${c.btn}</div>`).join('')}</div></section>` : ''}`;
  }

  // ── the map ──
  const TOP = -Math.PI / 2;
  const R = () => Math.min(W, H) / 2 - 8, ring = d => R() * (.32 + .68 * (1 - .8 ** d) / (1 - .8 ** 4));
  const lit = x => !hot || x === hot || !!hot.path && !!x.path?.startsWith(hot.path + '/');
  function lay() {
    const s = of(m.id);
    if (!s.tree || s.tree.n !== disk()?.mount) { shapes = []; return; }
    const box = slot.querySelector('.st-canvas'), w = box ? box.clientWidth - 32 : (slot.clientWidth || 800) / 2;
    W = Math.max(200, w); H = mode === 'sun' ? Math.min(W, 440) : Math.min(Math.max(320, W * .62), 480);
    const l = level(s);
    shapes = mode === 'sun' ? HuntDiskLayout.sunLayout(l) : HuntDiskLayout.treeLayout(l, W, H);
    hot = null;
  }
  function draw() {
    canvas = slot?.querySelector('canvas');
    if (!canvas) return;
    const { hsl, ink } = HuntDiskLayout, dpr = devicePixelRatio || 1, ctx = canvas.getContext('2d'), css = v => getComputedStyle(slot).getPropertyValue(v).trim();
    canvas.width = W * dpr; canvas.height = H * dpr; canvas.style.width = W + 'px'; canvas.style.height = H + 'px';
    ctx.scale(dpr, dpr);
    const font = getComputedStyle(slot).fontFamily, cx = W / 2, cy = H / 2;
    for (const x of shapes) {
      ctx.globalAlpha = lit(x) ? 1 : .35;
      if (mode === 'sun') {
        const r0 = ring(x.depth - 1), r1 = ring(x.depth), g = ctx.createRadialGradient(cx, cy, r0, cx, cy, r1);
        g.addColorStop(0, hsl(x.tone, 7)); g.addColorStop(1, hsl(x.tone, -5));
        ctx.beginPath(); ctx.arc(cx, cy, r1, x.a0 + TOP, x.a1 + TOP); ctx.arc(cx, cy, r0, x.a1 + TOP, x.a0 + TOP, true); ctx.closePath();
        ctx.fillStyle = g; ctx.fill(); ctx.lineWidth = 1.5; ctx.strokeStyle = css('--bg-card') || '#16171a'; ctx.stroke();
      } else if (x.w > 1 && x.h > 1) {
        ctx.fillStyle = hsl(x.tone); ctx.beginPath(); ctx.roundRect(x.x + .75, x.y + .75, Math.max(0, x.w - 1.5), Math.max(0, x.h - 1.5), x.depth === 1 ? 8 : 4); ctx.fill();
        if (x.w > 54 && x.h > 18) {
          ctx.save(); ctx.beginPath(); ctx.rect(x.x, x.y, x.w - 6, x.h); ctx.clip();
          ctx.fillStyle = ink(x.tone); ctx.textAlign = 'left'; ctx.textBaseline = 'top'; ctx.font = `${x.depth === 1 ? 650 : 500} 11px ${font}`;
          ctx.fillText(`${x.node.n}  ${bytes(x.node.s)}`, x.x + 7, x.y + 5); ctx.restore();
        }
      }
    }
    ctx.globalAlpha = 1;
    if (mode !== 'sun') return;
    const n = hot?.node || level(of(m.id)), r = ring(0), name = hot ? n.n : of(m.id).path.at(-1) || n.n;
    ctx.textAlign = 'center'; ctx.textBaseline = 'alphabetic';
    ctx.fillStyle = css('--text'); ctx.font = `650 ${Math.round(r * .27)}px ${font}`; ctx.fillText(bytes(n.s), cx, cy + r * .08);
    ctx.fillStyle = css('--text-dim'); ctx.font = `500 ${Math.max(10, Math.round(r * .14))}px ${font}`; ctx.fillText(name.length > 20 ? name.slice(0, 19) + '…' : name, cx, cy + r * .36);
    if (!hot && of(m.id).path.length) { ctx.fillStyle = css('--accent'); ctx.fillText('↑ back', cx, cy + r * .6); }
  }
  function hit(e) {
    const b = canvas.getBoundingClientRect(), x = e.clientX - b.left, y = e.clientY - b.top;
    if (mode !== 'sun') return shapes.filter(q => x >= q.x && x < q.x + q.w && y >= q.y && y < q.y + q.h).sort((a, c) => c.depth - a.depth)[0];
    const dx = x - W / 2, dy = y - H / 2, r = Math.hypot(dx, dy);
    if (r < ring(0)) return 'center';
    const a = (Math.atan2(dx, -dy) + Math.PI * 2) % (Math.PI * 2);
    return shapes.find(q => r >= ring(q.depth - 1) && r < ring(q.depth) && a >= q.a0 && a < q.a1);
  }
  function light(x) {
    if (x === hot) return;
    hot = x; draw();
    slot.querySelectorAll('.st-row').forEach(r => r.classList.toggle('hot', !!x && shapes[0] && shapes.filter(q => q.depth === 1)[r.dataset.i] === x));
  }

  function paint(again) {
    if (!slot || !m) return;
    if (again || !shapes.length) lay();
    slot.html = html();
    if (slot.querySelector('canvas') !== canvas) lay(); // the first time its box can be measured
    draw();
  }
  function go(path) { of(m.id).path = path; paint(true); }

  async function poll() {
    clearTimeout(timer); timer = null;
    if (!shown()) return; // mount() goes on when the page is looked at again
    busy++;
    const id = m.id, s = of(id), r = await sourceAction('machines', 'disk', { id, has: s.started }, () => {}).finally(() => busy--);
    if (r && 'running' in r) {
      s.scan = r;
      if (r.tree) Object.assign(s, { tree: r.tree, started: r.started, at: r.at, denied: r.denied, root: r.root, path: [] });
    } else if (r && s.scan?.running) s.scan = null; // Hunt restarted, or another machine's scan took its place
    if (!shown() || m.id !== id) return;
    paint(!!r?.tree);
    if (s.scan?.running) timer = setTimeout(poll, 1000);
  }
  async function start() {
    const id = m.id, s = of(id), mount = disk().mount;
    s.scan = { running: true, mount, files: 0 };
    paint();
    busy++;
    if (!await sourceAction('machines', 'diskScan', { id, mount }).finally(() => busy--)) { s.scan = null; return paint(); }
    poll();
  }
  async function clean(id) {
    const c = CLEAN.find(x => x[0] === id), target = m;
    if (!await confirmDialog(`Run this on ${target.name}?`, `${c[3]}\n${c[4]}. It runs in a terminal here, where sudo may ask for your password.`, 'Run', undefined, true)) return;
    openSession({ id: target.id, kind: 'disk-clean', target: id }, `Clean up ${target.name}`, 'machines', () => { if (shown() && m.id === target.id) start(); });
  }
  async function prune(action) {
    const c = DOCKER.find(x => x[1] === action), target = m;
    if (!await confirmDialog(`Clean ${c[2].toLowerCase()} on ${target.name}?`, `${c[3]}. This can't be undone.`, 'Clean')) return;
    const r = await sourceAction('machines', 'act', { id: target.id, action, target: '', label: c[2] });
    if (r) { showToast(`Freed ${bytes(r.spaceReclaimed || 0)} on ${target.name}`, 'success'); if (shown() && m.id === target.id) start(); }
  }

  function act(b) {
    const s = of(m.id), v = b.dataset.v;
    if (b.dataset.act === 'scan') start();
    else if (b.dataset.act === 'stop') sourceAction('machines', 'diskStop', { id: m.id }).then(() => { s.scan = null; paint(); });
    else if (b.dataset.act === 'open') go([...s.path, v]);
    else if (b.dataset.act === 'crumb') go(s.path.slice(0, +v));
    else if (b.dataset.act === 'mode') { mode = v; try { localStorage.setItem('hunt:machine-disk', v); } catch {} paint(true); }
    else if (b.dataset.act === 'clean') clean(v);
    else if (b.dataset.act === 'prune') prune(v);
  }
  function bind(el) {
    el.addEventListener('click', e => {
      const b = e.target.closest('[data-act]');
      if (b) return act(b);
      if (e.target !== canvas) return;
      const x = hit(e), s = of(m.id);
      if (x === 'center') { if (s.path.length) go(s.path.slice(0, -1)); return; }
      if (!x?.path || !x.node.kids) return;
      const root = s.tree.n === '/' ? '' : s.tree.n;
      go(x.path.slice(root.length + 1).split('/'));
    });
    el.addEventListener('keydown', e => { if ((e.key === 'Enter' || e.key === ' ') && e.target.matches('.st-row[data-act]')) { e.preventDefault(); act(e.target); } });
    el.addEventListener('change', e => { if (e.target.matches('[data-disk]')) { const s = of(m.id); s.mount = e.target.value; s.path = []; paint(true); } });
    el.addEventListener('mousemove', e => {
      if (e.target === canvas) { const x = hit(e); canvas.style.cursor = x === 'center' ? (of(m.id).path.length ? 'pointer' : 'default') : x?.node.kids ? 'pointer' : 'default'; light(x === 'center' ? null : x || null); }
      else { const r = e.target.closest('.st-row'); light(r ? shapes.filter(q => q.depth === 1)[r.dataset.i] || null : null); }
    });
    el.addEventListener('mouseleave', () => light(null));
  }
  document.addEventListener('hunt:theme', () => { if (shown()) paint(true); });

  window.HuntMachineDisk = {
    // a full disk's card on the machine's Home
    show(id, mount) { Object.assign(of(id), { mount, path: [] }); HuntViews.machines.tab('storage'); },
    // called after every redraw of the machine's page
    mount(el, machine, format) { // sizes as the rest of the page writes them
      bytes = format;
      const other = !m || m.id !== machine.id || el !== slot;
      m = machine;
      if (el !== slot) {
        slot = el; canvas = null; bind(el);
        resize?.disconnect(); let w = 0;
        resize = new ResizeObserver(() => { if (shown() && Math.abs(el.clientWidth - w) > 1) { w = el.clientWidth; paint(true); } });
        resize.observe(el);
      }
      if (other) { shapes = []; paint(true); poll(); return; }
      if (of(m.id).scan?.running && !timer && !busy) poll();
      if (!hot) paint(); // the row or slice under the pointer stays as it is
    },
  };
})();
