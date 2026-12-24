// Containers tab: Docker containers, images, volumes and build cache, with cleanup.
// Nothing in use is ever removed: Docker refuses it, and the prunes only take unused items.
// Volumes hold data, so they are never part of "everything unused".
(function () {
  const view = document.getElementById('containersView');
  const svg = (paths, size = 14) => viewIcon(paths, size);
  const ICON = {
    play: svg('<polygon points="6 4 20 12 6 20 6 4"/>'),
    stop: svg('<rect x="5" y="5" width="14" height="14" rx="1"/>'),
    trash: svg('<polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/><path d="M10 11v6M14 11v6"/><path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"/>'),
    broom: svg('<path d="M19 3 9.5 12.5"/><path d="M9.5 12.5 4 18l2 2 5.5-5.5"/><path d="M7.5 14.5 3 21"/><path d="m14 8 2 2"/>', 15),
    copy: svg('<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>'),
    chevron: svg('<polyline points="6 9 12 15 18 9"/>', 12),
    restart: svg('<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><polyline points="21 3 21 8 16 8"/>'),
    update: svg('<path d="M12 3v12"/><polyline points="7 10 12 15 17 10"/><path d="M5 21h14"/>'),
    file: svg('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>'),
    list: svg('<line x1="8" y1="6" x2="21" y2="6"/><line x1="8" y1="12" x2="21" y2="12"/><line x1="8" y1="18" x2="21" y2="18"/><circle cx="4" cy="6" r="1"/><circle cx="4" cy="12" r="1"/><circle cx="4" cy="18" r="1"/>'),
    term: svg('<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>'),
    down: svg('<path d="M18 6 6 18"/><path d="m6 6 12 12"/>'),
    apps: svg('<rect x="3" y="3" width="7.5" height="7.5" rx="2"/><rect x="13.5" y="3" width="7.5" height="7.5" rx="2"/><rect x="3" y="13.5" width="7.5" height="7.5" rx="2"/><path d="M17.25 13.5v7.5M13.5 17.25H21"/>', 15),
    open: svg('<path d="M14 4h6v6"/><path d="M20 4 10 14"/><path d="M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>'),
    key: svg('<circle cx="7.5" cy="15.5" r="4.5"/><path d="m11 12 9-9M16 7l3 3"/>'),
  };

  // Sub-tabs and their filters; the choice survives refresh (per-window, so localStorage)
  const TABS = {
    containers: { label: 'Containers', icon: '<rect x="2" y="7" width="20" height="13" rx="2"/><path d="M6 7V4h12v3"/><line x1="7" y1="11" x2="7" y2="16"/><line x1="12" y1="11" x2="12" y2="16"/><line x1="17" y1="11" x2="17" y2="16"/>', filters: [['all', 'All'], ['running', 'Running'], ['stopped', 'Stopped'], ['k8s', 'Kubernetes']] },
    stacks: { label: 'Stacks', icon: '<rect x="3" y="3" width="8" height="8" rx="1.5"/><rect x="13" y="3" width="8" height="8" rx="1.5"/><rect x="3" y="13" width="8" height="8" rx="1.5"/><rect x="13" y="13" width="8" height="8" rx="1.5"/>', filters: [['all', 'All'], ['running', 'Running'], ['stopped', 'Stopped']] },
    images: { label: 'Images', icon: '<path d="m12 2 9 5-9 5-9-5 9-5z"/><path d="m3 12 9 5 9-5"/><path d="m3 17 9 5 9-5"/>', filters: [['all', 'All'], ['used', 'In use'], ['unused', 'Unused'], ['dangling', 'Dangling']] },
    volumes: { label: 'Volumes', icon: '<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14c0 1.7 4 3 9 3s9-1.3 9-3V5"/><path d="M3 12c0 1.7 4 3 9 3s9-1.3 9-3"/>', filters: [['all', 'All'], ['used', 'In use'], ['unused', 'Unused']] },
    build: { label: 'Build cache', icon: '<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.8-3.8a6 6 0 0 1-7.9 7.9l-6.9 6.9a2.1 2.1 0 0 1-3-3l6.9-6.9a6 6 0 0 1 7.9-7.9z"/>', filters: [] },
  };
  let state = { tab: 'containers', filter: {}, mode: 'docker' };
  try { state = { ...state, ...JSON.parse(localStorage.getItem('hunt:containers')) }; } catch {}
  const save = () => { try { localStorage.setItem('hunt:containers', JSON.stringify(state)); } catch {} };
  let cleanupOpen = false;

  // The common `docker … prune` commands, in the order people reach for them
  const CLEANUPS = [
    { kinds: ['containers'], label: 'Stopped containers', cli: 'docker container prune' },
    { kinds: ['dangling'], label: 'Dangling images', cli: 'docker image prune' },
    { kinds: ['images'], label: 'Unused images', cli: 'docker image prune -a' },
    { kinds: ['build'], label: 'Build cache', cli: 'docker builder prune -a' },
    { kinds: ['containers', 'images', 'build'], label: 'Everything unused', cli: 'docker system prune -a', strong: true },
    { kinds: ['volumes'], label: 'Unused volumes', cli: 'docker volume prune -a', danger: true },
  ];
  // The one purge that fits the sub-tab you're looking at
  const CONTEXT = { containers: 0, stacks: 0, images: 2, volumes: 5, build: 3 };

  // CPU, memory and network of a running container, each with its last 15 minutes
  const usageCells = c => {
    const u = c.stats;
    if (!u) return '<td><span class="code">—</span></td>'.repeat(3);
    const cell = (text, values, color, tip) => `<td><div class="ustat" title="${esc(tip)}"><span class="code">${text}</span>${sparkline(values, { color, w: 54, h: 18 })}</div></td>`;
    return cell(`${u.cpu < 10 ? u.cpu.toFixed(1) : Math.round(u.cpu)}%`, u.cpuSpark, 'var(--accent)', `${u.cpu.toFixed(1)}% of one core`)
      + cell(formatMem(u.mem), u.memSpark, '#a78bfa', `${formatMem(u.mem)}${u.limit ? ` of ${formatMem(u.limit)} allowed` : ''}`)
      + `<td><div class="unet" title="In ${bytes(u.rx)}/s, out ${bytes(u.tx)}/s"><span class="code${u.rx < 1 ? ' zero' : ''}">↓ ${bytes(u.rx)}/s</span><span class="code${u.tx < 1 ? ' zero' : ''}">↑ ${bytes(u.tx)}/s</span></div></td>`;
  };
  function bytes(n) {
    if (n == null || n < 0) return '—';
    const u = ['B', 'KB', 'MB', 'GB', 'TB'];
    let i = 0;
    while (n >= 1000 && i < u.length - 1) { n /= 1000; i++; } // decimal units, like Docker
    return `${n < 10 && i ? n.toFixed(1) : Math.round(n)} ${u[i]}`;
  }
  // Docker's own total has each layer once; the sizes added up have a shared layer once per image
  const imagesSize = (raw, shown) => raw.imagesSize == null ? shown.reduce((n, i) => n + i.size, 0)
    : raw.imagesSize - raw.images.filter(i => !shown.includes(i)).reduce((n, i) => n + i.unique, 0);
  const short = id => id.replace(/^sha256:/, '').slice(0, 12);
  const plural = (n, one, many = one + 's') => `${n} ${n === 1 ? one : many}`;
  const created = ts => ts ? `<span title="${new Date(ts).toLocaleString()}">${timeAgo(ts)}</span>` : '<span class="code">—</span>';
  const when = (running, ts) => running ? '<span class="chip chip-live">running</span>'
    : ts ? `<span title="${new Date(ts).toLocaleString()}">${timeAgo(ts)}</span>` : '<span class="code" title="Never ran">never</span>';
  const used = n => n ? `<span class="chip chip-agent" title="${plural(n, 'container')} use it">${n} using</span>` : '<span class="chip chip-orphan">unused</span>';
  const hit = (q, ...fields) => !q || q.split(/\s+/).every(w => fields.join(' ').toLowerCase().includes(w));
  const total = (kinds, r) => kinds.reduce((a, k) => ({ count: a.count + r[k].count, size: a.size + r[k].size }), { count: 0, size: 0 });
 const k8sStopped = () => Hunt.sourceData.containers.containers.filter(c => c.k8s && stopped(c)).length;
  const stopped = c => !['running', 'paused', 'restarting'].includes(c.state);

  const { rowMenu: menu, shq, hidden, k8sWho } = HuntRow; // js/rowmenu.js
  // what Hide remembers a row by: names, not ids, so it stays hidden when recreated. Images by their
  // first repo:tag (a re-pull of the same tag stays hidden), a dangling one by its id
  const HIDE = {
    // a k8s container by namespace/pod/container: Docker's labels carry no owner, so a restarted pod
    // (a new name) shows again
    containers: c => c.k8s?.pod && c.k8s.namespace ? `k8s:${c.k8s.namespace}/${c.k8s.pod}/${c.k8s.container}` : c.name,
    stacks: s => s.name, images: i => i.tags[0] || i.id, volumes: v => v.name,
  };
  const hideLabel = { containers: c => c.k8s ? `${c.k8s.namespace}/${c.k8s.pod}` : c.name, stacks: s => s.name, images: i => i.tags[0] || short(i.id), volumes: v => v.name };
  // what a docker prune of each kind takes that you hid: the button and its confirm say so
  const PRUNES = { containers: ['containers', c => stopped(c)], dangling: ['images', i => !i.containers && !i.tags.length], images: ['images', i => !i.containers], volumes: ['volumes', v => !v.containers] };
  const hiddenIn = kinds => { const d = Hunt.sourceData.containers; return d ? kinds.reduce((n, k) => { const p = PRUNES[k]; if (!p) return n; return n + d[p[0]].filter(x => p[1](x) && hidden.has(`containers:${p[0]}`, HIDE[p[0]](x))).length; }, 0) : 0; };
  // "everything unused" takes stopped containers first, then the images only they used
  const hiddenByStopped = () => (Hunt.sourceData.containers?.images || []).filter(i => i.containers && !i.running && hidden.has('containers:images', HIDE.images(i))).length;
  const inclHidden = kinds => { const n = hiddenIn(kinds); return n ? ` (incl. ${n} hidden)` : ''; };
  const hideItem = (tab, x) => hidden.item(`containers:${tab}`, HIDE[tab](x), hideLabel[tab](x));
  // the data minus what you hid: lists, counts and "remove matching" all read this
  const visible = d => d && { ...d, ...Object.fromEntries(Object.keys(HIDE).map(t => [t, d[t] && hidden.drop(`containers:${t}`, d[t], HIDE[t])])) };
  const stackItem = (op, name, icon, text, cls = '') =>
    `<button class="${cls}" onclick="HuntViews.containers.stack('${op}', this.dataset.v)" data-v="${esc(name)}">${icon}${text}</button>`;
  const item = (action, value, icon, text, cls = '') =>
    `<button class="${cls}" onclick="HuntViews.containers.act('${action}', this.dataset.v)" data-v="${esc(value)}">${icon}${text}</button>`;
  const table = (regions, cls, head, rows, none) => rows.length
    ? `<div class="scroll"><table class="${cls}"><thead><tr>${head}</tr></thead><tbody ${regions.list(rows)}></tbody></table></div>`
    : `<div class="empty-view">${none}</div>`;

  // ── patterns (HuntPatterns in js/selection.js) ─────────────────
  // 19 copies of one image, a compose project, a busy k8s namespace, many tags of one repo
  const imageName = img => img.replace(/^.*\//, '').replace(/:latest$/, '');
  const proj = x => x.project && { id: `proj:${x.project}`, label: x.project, title: `Compose project ${x.project}` };
  const PATTERNS = {
    containers: [
      c => c.k8s ? { id: `ns:${c.k8s.namespace}`, label: c.k8s.namespace, title: `Kubernetes namespace ${c.k8s.namespace}`, min: 3 }
        : { id: `img:${c.image}`, label: imageName(c.image), title: `Containers from ${c.image}`, min: 3 },
      proj,
    ],
    images: [
      i => i.tags.length && { id: `repo:${i.tags[0].replace(/:[^:/]*$/, '')}`, label: imageName(i.tags[0].replace(/:[^:/]*$/, '')), title: `Tags of ${i.tags[0].replace(/:[^:/]*$/, '')}`, min: 3 },
      i => !i.containers && i.size > 1e9 && { id: 'big', label: 'unused over 1 GB', title: 'Unused images over 1 GB' },
    ],
    volumes: [
      proj,
      v => v.anonymous && !v.containers && { id: 'anon', label: 'unused anonymous', title: 'Unused anonymous volumes', min: 3 },
    ],
  };
  const KEY = { stacks: s => `s:${s.name}`, containers: c => `c:${c.id}`, images: i => `i:${i.id}`, volumes: v => `v:${v.name}` };

  // ── rows per sub-tab ───────────────────────────────────────────────
  const LISTS = {
    // a pod's pause container only holds its network; it's noise next to the real ones
    containers: (d, f, q) => d.containers
      .filter(c => !c.k8s?.sandbox)
      .filter(c => f === 'all' || (f === 'k8s' ? c.k8s : f === 'running' ? !stopped(c) : stopped(c)))
      .filter(c => hit(q, c.name, c.image, c.project, c.state, c.ports.join(' '), c.k8s ? `k8s kubernetes ${c.k8s.pod} ${c.k8s.namespace}` : ''))
      .sort((a, b) => stopped(a) - stopped(b) || (b.lastUsed || 0) - (a.lastUsed || 0)),
    stacks: (d, f, q) => (d.stacks || [])
      .filter(s => f === 'all' || (f === 'running' ? s.running : !s.running))
      .filter(s => hit(q, s.name, s.dir, s.services.map(x => `${x.name} ${x.image}`).join(' '), s.ports.join(' '))),
    images: (d, f, q) => d.images
      .filter(i => f === 'all' || (f === 'used' ? i.containers : f === 'unused' ? !i.containers : !i.containers && !i.tags.length))
      .filter(i => hit(q, i.tags.join(' '), short(i.id)))
      .sort((a, b) => b.size - a.size),
    volumes: (d, f, q) => d.volumes
      .filter(v => f === 'all' || (f === 'used' ? v.containers : !v.containers))
      .filter(v => hit(q, v.name, v.project))
      .sort((a, b) => b.size - a.size),
  };

  const BODIES = {
    containers: (regions, list, k8sCtx) => table(regions, 'ctr-table', '<th>Name</th><th>Image</th><th>Ports</th><th title="Last 15 minutes">CPU</th><th title="Last 15 minutes">Memory</th><th title="Network in and out, per second">Network</th><th class="col-user">Last ran</th><th class="col-user">Created</th><th class="col-user">Disk</th><th></th>',
      list.map((c, i) => [KEY.containers(c), `<tr data-key="c:${esc(c.id)}">
        <td class="col-name"><span class="path-cell">${c.k8s
          ? `<span class="trunc" title="Pod ${esc(c.k8s.pod)}\nContainer ${esc(c.k8s.container)}\n${esc(c.status)}">${esc(c.k8s.pod)}</span><span class="chip chip-k8s" title="Kubernetes namespace ${esc(c.k8s.namespace)}">k8s \u00B7 ${esc(c.k8s.namespace)}</span>`
          : `<span class="trunc" title="${esc(c.name)}\n${esc(c.status)}">${esc(c.project && c.name.startsWith(c.project + '-') ? c.name.slice(c.project.length + 1) : c.name)}</span>`}${c.project ? `<span class="chip" title="Compose project">${esc(c.project)}</span>` : ''}</span></td>
        <td><span class="code trunc" title="${esc(c.image)}">${esc(c.image.startsWith('sha256:') ? short(c.image) : c.image)}</span></td>
        <td>${c.ports.map(p => `<a href="http://localhost:${p}" target="_blank" class="code port-link">${p}</a>`).join(' ') || '<span class="code">—</span>'}</td>
        ${usageCells(c)}
        <td class="col-user">${stopped(c) ? `<span title="${esc(c.status)}">${when(false, c.lastUsed)}</span>` : when(true)}</td>
        <td class="col-user">${created(c.createdAt)}</td>
        <td class="col-user code">${bytes(c.size)}</td>
        <td class="actions-cell" style="text-align:right;">${menu(`ctr-${i}`, [
          // Kubernetes owns its containers: hand over the kubectl command instead
          c.k8s ? k8sCtx && `<button onclick="copyText(this.dataset.cmd, 'kubectl command')" data-cmd="${esc(`kubectl --context ${shq(k8sCtx)} -n ${shq(c.k8s.namespace)} logs ${shq(c.k8s.pod)} -c ${shq(c.k8s.container)}`)}">${ICON.copy}Copy kubectl logs command</button>`
            : stopped(c) ? item('start', c.id, ICON.play, 'Start') : item('stop', c.id, ICON.stop, 'Stop'),
          c.k8s && Hunt.sourceData.containers?.k8sStop && `<button class="danger" onclick="HuntViews.containers.stopK8s()">${ICON.stop}Stop Kubernetes</button>`,
          !stopped(c) && (!c.k8s || k8sCtx) && `<button onclick="HuntViews.containers.shell(this.dataset.v)" data-v="${esc(c.id)}">${ICON.term}Open a shell</button>`,
          !c.k8s && stopped(c) && `<div class="actions-divider"></div>${item('removeContainer', c.id, ICON.trash, 'Remove', 'danger')}`,
          hideItem('containers', c),
        ])}</td></tr>`, stopped(c)]), 'No containers here.'),
    // A compose project: its services at a glance, and the stack-wide actions
    stacks: (regions, list) => table(regions, 'ctr-table stk-table', '<th>Stack</th><th>Services</th><th>Ports</th><th>CPU</th><th>Memory</th><th class="col-user">Last ran</th><th class="col-user">Created</th><th></th>',
      list.map((s, i) => [KEY.stacks(s), `<tr data-key="s:${esc(s.name)}">
        <td class="col-name"><div class="stk-name"><span class="path-cell"><b class="trunc">${esc(s.name)}</b>${s.app?.update ? '<span class="chip chip-agent" title="Hunt has a newer version. Choose Update in the menu">update</span>' : ''}</span>${s.app ? `<span class="trunc dim">${esc(s.app.app)}, installed by Hunt</span>` : s.dir ? `<span class="code trunc dim" title="${esc(s.dir)}">${esc(tildify(s.dir))}</span>` : ''}</div></td>
        <td><div class="stk-svcs">${s.services.map(x => `<span class="stk-svc ${x.state === 'running' ? 'on' : x.state === 'restarting' ? 'bad' : ''}" title="${esc(x.name)} · ${esc(x.image)}\n${esc(x.status)}"><i></i>${esc(x.name)}</span>`).join('')}</div>
          <span class="stk-count">${s.running}/${s.total} running</span></td>
        <td>${s.ports.map(p => `<a href="http://localhost:${p}" target="_blank" class="code port-link">${p}</a>`).join(' ') || '<span class="code">—</span>'}</td>
        <td class="code">${s.running ? `${s.cpu < 10 ? s.cpu.toFixed(1) : Math.round(s.cpu)}%` : '—'}</td>
        <td class="code">${s.running ? formatMem(s.mem) : '—'}</td>
        <td class="col-user">${when(s.running > 0, s.lastUsed)}</td>
        <td class="col-user">${created(s.createdAt)}</td>
        <td class="actions-cell" style="text-align:right;">${menu(`stk-${i}`, [
          s.app?.url && s.running && `<button onclick="window.open(this.dataset.v)" data-v="${esc(s.app.url)}">${ICON.open}Open ${esc(s.app.app)}</button>`,
          s.app && `<button onclick="AppMarket.open(this.dataset.v)" data-v="${esc(s.app.id)}">${ICON.key}Address and login</button><div class="actions-divider"></div>`,
          s.running < s.total && stackItem('start', s.name, ICON.play, s.running ? 'Start the rest' : 'Start'),
          s.running && stackItem('restart', s.name, ICON.restart, 'Restart'),
          s.running && stackItem('stop', s.name, ICON.stop, 'Stop'),
          `<div class="actions-divider"></div>`,
          s.filesFound.length ? stackItem('update', s.name, ICON.update, 'Update: pull and recreate') : `<button onclick="HuntViews.containers.locate(this.dataset.v)" data-v="${esc(s.name)}" title="It was started from ${esc(s.files[0] || 'a file that is gone')}">${ICON.file}Locate compose file…</button>`,
          s.filesFound.length && `<button onclick="HuntViews.containers.openCompose(this.dataset.v)" data-v="${esc(s.name)}">${ICON.file}Open compose file in ${esc(editorName())}</button>`,
          stackItem('show', s.name, ICON.list, 'Show its containers'),
          `<div class="actions-divider"></div>${s.app ? `<button class="danger" onclick="AppMarket.uninstall(this.dataset.v)" data-v="${esc(s.name)}">${ICON.trash}Uninstall…</button>` : stackItem('down', s.name, ICON.down, 'Take down', 'danger')}`,
          hideItem('stacks', s),
        ])}</td></tr>`]), 'No Docker Compose stacks here. Containers started with <span class="code">docker compose up</span> show up as one stack.'),
    images: (regions, list) => table(regions, 'img-table', '<th>Tag</th><th>Used by</th><th class="col-user">Last used</th><th class="col-user">Created</th><th class="col-user">Size</th><th></th>',
      list.map((im, i) => [KEY.images(im), `<tr data-key="i:${esc(im.id)}">
        <td class="col-name"><span class="path-cell"><span class="trunc" title="${esc(im.id)}">${esc(im.tags[0] || `<none> ${short(im.id)}`)}</span>${im.tags.length > 1 ? `<span class="chip" title="${esc(im.tags.join('\n'))}">+${im.tags.length - 1}</span>` : ''}${!im.tags.length ? '<span class="chip" title="Untagged, usually left over from an old build">dangling</span>' : ''}</span></td>
        <td>${used(im.containers)}</td>
        <td class="col-user">${when(im.running, im.lastUsed)}</td>
        <td class="col-user">${created(im.createdAt)}</td>
        <td class="col-user code" title="${bytes(im.unique)} not shared with other images">${bytes(im.size)}</td>
        <td class="actions-cell" style="text-align:right;">${menu(`img-${i}`, [!im.containers && item('removeImage', im.id, ICON.trash, 'Remove', 'danger'), hideItem('images', im)])}</td></tr>`]), 'No images here.'),
    volumes: (regions, list) => table(regions, 'img-table', '<th>Name</th><th>Used by</th><th class="col-user">Last used</th><th class="col-user">Created</th><th class="col-user">Size</th><th></th>',
      list.map((v, i) => [KEY.volumes(v), `<tr data-key="v:${esc(v.name)}">
        <td class="col-name"><span class="path-cell"><span class="trunc code" title="${esc(v.name)}">${esc(v.anonymous ? short(v.name) : v.name)}</span>${v.anonymous ? '<span class="chip" title="Created by a container, no name given">anonymous</span>' : ''}${v.project ? `<span class="chip" title="Compose project">${esc(v.project)}</span>` : ''}</span></td>
        <td>${used(v.containers)}</td>
        <td class="col-user">${when(v.running, v.lastUsed)}</td>
        <td class="col-user">${created(v.createdAt)}</td>
        <td class="col-user code">${bytes(v.size)}</td>
        <td class="actions-cell" style="text-align:right;">${menu(`vol-${i}`, [!v.containers && item('removeVolume', v.name, ICON.trash, 'Remove', 'danger'), hideItem('volumes', v)])}</td></tr>`]), 'No volumes here.'),
    build: d => `<div class="cache-card">
        <div><span class="stat-value">${bytes(d.buildCache.size)}</span> <span class="stat-label">in ${plural(d.buildCache.count, 'entry', 'entries')}</span></div>
        <div class="stat-label">${bytes(d.buildCache.reclaimable)} not in use${d.buildCache.lastUsed ? ` · last used ${timeAgo(d.buildCache.lastUsed)}` : ''}</div>
        <div class="stat-label">Layers <span class="code">docker build</span> keeps to make the next build faster. Safe to clear; the next build is just slower.</div>
      </div>`,
  };

  const appsBtn = `<button class="tool-btn" onclick="AppMarket.open()" title="Databases, tools and media servers, one click each">${ICON.apps}Browse apps</button>`;
  // an install whose page is gone (a reload, another window) still shows, and can still be stopped
  const goingHTML = d => (d.installs || []).map(j => `<div class="am-going" role="status"><i></i><span class="trunc"><b>${esc(j.name)}</b> · ${esc(j.text)}</span><button class="hbtn" data-v="${esc(j.name)}" data-id="${esc(j.id)}" onclick="sourceAction('containers', 'appCancel', { name: this.dataset.v, id: this.dataset.id })">Cancel</button></div>`).join('');

  function cleanupMenuHTML(r) {
    return `<div class="cleanup-wrapper">
      <button class="cleanup-btn ${cleanupOpen ? 'open' : ''}" onclick="event.stopPropagation();HuntViews.containers.toggleCleanup()" aria-haspopup="menu" aria-expanded="${cleanupOpen}">${ICON.broom}Clean up${ICON.chevron}</button>
      <div class="export-menu cleanup-menu ${cleanupOpen ? 'open' : ''}" role="menu">
        ${CLEANUPS.map((c, i) => {
          const t = total(c.kinds, r);
          return `${c.strong || c.danger ? '<div class="actions-divider"></div>' : ''}<button role="menuitem" class="${c.danger ? 'danger' : ''} ${c.strong ? 'strong' : ''}" ${t.count ? '' : 'disabled'} onclick="HuntViews.containers.prune(${i})">
            <span class="cleanup-text"><span>${c.label}${inclHidden(c.kinds)}</span><span class="cleanup-cli">${c.cli}</span></span>
            <span class="cleanup-size">${t.count ? bytes(t.size) : 'none'}</span>
          </button>`;
        }).join('')}
        <div class="cleanup-note">Anything in use stays. Volumes are never part of "everything unused".</div>
      </div>
    </div>`;
  }

  // ── Kubernetes mode: kubectl runs once per ask (POST k8s/fetch): opening it, a pick, a tab, Refresh. No polling. ──
  const kubectl = () => Hunt.sourceData.k8s?.kubectl === true;
  // without kubectl the mode is there too when Docker is: it's where a first cluster is made
  const k8sOn = () => kubectl() || Hunt.sourceData.k8s?.kubectl === false && !!Hunt.sourceData.containers?.available;
  const KGROUPS = [['Workloads', ['pods', 'deployments', 'statefulsets', 'daemonsets', 'jobs', 'cronjobs']], ['Network', ['services', 'ingresses']], ['Config', ['configmaps', 'secrets']], ['Cluster', ['nodes', 'events']]];
  // the shortcuts panel (index.html) names the groups ⌃n picks, from here
  for (const el of document.querySelectorAll('[data-k8s-groups]')) el.textContent = KGROUPS.map(g => g[0]).join(', ');
  for (const el of document.querySelectorAll('[data-k8s-n]')) el.textContent = KGROUPS.length;
  const KLABEL = { pods: 'Pods', deployments: 'Deployments', statefulsets: 'StatefulSets', daemonsets: 'DaemonSets', jobs: 'Jobs', cronjobs: 'CronJobs', services: 'Services', ingresses: 'Ingresses', configmaps: 'ConfigMaps', secrets: 'Secrets', nodes: 'Nodes', events: 'Events' };
  let kind = 'pods';
  try { kind = KLABEL[sessionStorage.getItem('hunt:k8s-kind')] ? sessionStorage.getItem('hunt:k8s-kind') : kind; } catch {}
  const lastIn = {}; // group -> the type last shown in it
  // This page's own pick and rows: a fetch answers in its HTTP response, so another window never touches them.
  // The published k8s source carries only what's global: kubectl present, the contexts.
  const page = { context: '', namespace: '', namespaces: null, nsError: null, nsAt: 0 };
  const kv = () => ({ ...Hunt.sourceData.k8s, ...page });
  // rows per (type, context, namespace), nodes per context alone; the 30 last used are kept
  const cache = new Map();
  const cacheKey = t => `${t}:${page.context}/${t === 'nodes' ? '' : `${page.namespace}/`}`;
  const cur = () => { const key = cacheKey(kind), c = cache.get(key); if (c) { cache.delete(key); cache.set(key, c); } return c; };
  const failed = new Map(); // context -> the title of its last failed fetch, this session only
  function remember(r) {
    const key = `${r.kind}:${r.context}/${r.kind === 'nodes' ? '' : `${r.namespace}/`}`, old = cache.get(key);
    const f = r.fail || null;
    // forbidden and notfound still prove the cluster answered: no dot for those
    if (f && !['forbidden', 'notfound'].includes(f.kind)) failed.set(r.context, f.title); else failed.delete(r.context);
    cache.delete(key);
    // a failed refresh keeps the rows it had, shown stale under a slim banner
    // except notfound and config: those rows no longer mean anything, so the card shows instead
    const keep = f && old?.rows.length && !['notfound', 'config'].includes(f.kind);
    cache.set(key, keep ? { ...old, fail: f } : { rows: r.rows || [], truncated: r.truncated, fail: f, at: r.at });
    while (cache.size > 30) cache.delete(cache.keys().next().value);
  }
  // a type opened again refetches only when its rows are over a minute old; Refresh always does
  const fetchIfStale = () => { const c = cur(); if (!c || Date.now() - c.at > 60_000) fetchK8s(); };
  let opened = false, pending = 0, probed = false, cfgFail = null;
  async function fetchK8s(extra = {}) {
    const want = { kind, context: page.context, namespace: page.namespace, ...extra };
    pending++; view.querySelector?.('.k8s-refresh')?.classList?.add('spinning');
    if (!ss && (cur()?.fail || cfgFail || kv().fail)) render(); // Retry spins and disables until the answer
    let r;
    try { r = await sourceAction('k8s', 'fetch', want, () => {}); } finally { pending--; }
    // no context resolved (the kubeconfig failed), or no structured answer at all: still a card
    cfgFail = r?.kind ? (!r.context && r.fail) || null
      : r?.fail || { kind: /not found/i.test(r?.error || '') ? 'kubectl_missing' : 'other', title: /not found/i.test(r?.error || '') ? "kubectl isn't installed" : 'kubectl failed', detail: r?.error || 'No answer from Hunt', hint: '', raw: r?.error || '' };
    if (r?.kind && r.context) {
      remember(r);
      // still this page's pick (an empty one takes the kubeconfig's default)
      if ((!page.context || r.context === page.context) && (!page.namespace || r.namespace === page.namespace || r.kind === 'nodes')) {
        Object.assign(page, { context: r.context, namespace: page.namespace || r.namespace });
        if (r.namespaces !== undefined) Object.assign(page, { namespaces: r.namespaces, nsError: r.nsError || null, nsAt: Date.now() });
      }
    }
    // a cluster that doesn't answer may be one of this Mac's, stopped: worth one look
    if (['network', 'timeout'].includes(r?.fail?.kind) && window.HuntClusters) HuntClusters.load();
    if (!ss) render(); else if (!pending) view.querySelector?.('.k8s-refresh')?.classList?.remove('spinning');
  }
  // a Retry after a failure also rereads the kubeconfig; a plain Refresh doesn't
  // no kubectl or context yet: look again for both, one may have just been added in a terminal
  const refreshK8s = async () => {
    if (kv().kubectl === false || kv().none) await sourceAction('k8s', 'probe', {}, () => {});
    return fetchK8s({ refresh: true, ...(cur()?.fail || cfgFail || kv().fail ? { retry: true } : {}) });
  };
  function setKind(k) {
    if (!KLABEL[k] || k === kind) return;
    det = null; // a type shortcut leaves the detail
    ssClose(); // a shortcut while a picker is open: close it, then render in full
    kind = k;
    try { sessionStorage.setItem('hunt:k8s-kind', k); } catch {}
    window.HuntSelection?.clear();
    render();
    fetchIfStale();
  }
  const setGroup = g => setKind(lastIn[g] || KGROUPS.find(x => x[0] === g)[1][0]);
  const groupOf = k => KGROUPS.find(g => g[1].includes(k))[0];
  // ←→ Home End move between tabs like the main nav; Enter or Space picks
  view.addEventListener('keydown', e => {
    const tabs = e.target.closest?.('.k8s-tabs [role="tablist"]');
    if (!tabs || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    const all = [...tabs.querySelectorAll('[role="tab"]')], i = all.indexOf(e.target);
    const next = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: all.length - 1 }[e.key];
    if (i < 0 || next === undefined) return;
    e.preventDefault();
    all[(next + all.length) % all.length].focus();
  });
  const modeSwitch = () => k8sOn() ? `<div class="seg" role="tablist" aria-label="Runtime">${[['docker', 'Docker'], ['k8s', 'Kubernetes']].map(([k, l]) =>
    `<button role="tab" aria-selected="${state.mode === k}" class="${state.mode === k ? 'active' : ''}" onclick="HuntViews.containers.setMode('${k}')">${l}</button>`).join('')}</div>` : '';
  const ago = ts => created(ts && Date.parse(ts));
  const refreshIcon = svg('<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><polyline points="21 3 21 8 16 8"/>');

  // ── searchSelect: a button showing the value; it opens a list with a search box, focused, ↑↓ Enter Esc ──
  const comboFilter = (list, q) => {
    q = (q || '').trim().toLowerCase();
    if (!q) return list;
    const rank = x => (x = x.toLowerCase()) === q ? 0 : x.startsWith(q) ? 1 : 2;
    return list.filter(x => x.toLowerCase().includes(q)).sort((a, b) => rank(a) - rank(b));
  };
  const selOptions = name => { const k = kv();
    return name === 'context' ? (k.contexts || []).map(c => c.name) : k.namespaces ? [...new Set([k.namespace, ...k.namespaces])] : [k.namespace].filter(Boolean); };
  const CHEVRON = svg('<polyline points="6 9 12 15 18 9"/>', 14), CHECK = svg('<polyline points="20 6 9 17 4 12"/>', 13), SEARCH = svg('<circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.65" y2="16.65"/>', 13);
  const searchSelect = (name, label, cur, hint = '', key = '') => `<div class="ssel" data-ssel="${name}"><button type="button" class="ssel-btn" aria-haspopup="listbox" aria-expanded="false" aria-label="${label}" title="${esc(cur || '')}${key ? `  ${key}` : ''}"${key ? ` aria-keyshortcuts="${key}"` : ''}><span class="trunc">${esc(cur || label)}</span>${key ? `<kbd class="ssel-kbd">${key}</kbd>` : ''}${CHEVRON}</button>${hint ? `<span class="combo-hint" title="${esc(hint)}">${esc(hint)}</span>` : ''}</div>`;
  let ss = null; // the open select: { root, name, cur, q, items: [{ v, label }], i }
  function ssItems() {
    const all = selOptions(ss.name), q = ss.q.trim();
    const items = comboFilter(all, q).map(v => ({ v, label: v }));
    // a namespace that can't be listed is typed in by hand
    if (ss.name === 'namespace' && !page.namespaces && q && !all.includes(q)) items.push({ v: q, label: `Use '${q}'` });
    return items;
  }
  function ssOpen(root) {
    ssClose();
    const name = root.dataset.ssel, cur = page[name];
    ss = { root, name, cur, q: '', i: 0 };
    ss.items = ssItems();
    ss.i = Math.max(0, ss.items.findIndex(x => x.v === cur)); // the active row starts on the current value
    const pop = document.createElement('div');
    pop.className = 'ssel-pop';
    pop.innerHTML = `<label class="ssel-search">${SEARCH}<input placeholder="Search…" spellcheck="false" autocomplete="off" aria-label="Search ${name}s"></label><ul role="listbox"></ul>`;
    root.appendChild(pop);
    root.classList.add('open');
    root.querySelector('.ssel-btn').setAttribute('aria-expanded', 'true');
    ssPaint();
    pop.querySelector('input').focus();
    if (name === 'namespace' && Date.now() - page.nsAt > 30_000) refreshNamespaces();
  }
  function ssPaint() {
    const ul = ss.root.querySelector('ul');
    ul.innerHTML = ss.items.length ? ss.items.map((x, n) => `<li role="option" data-n="${n}" aria-selected="${x.v === ss.cur}" class="${n === ss.i ? 'active' : ''}"${ss.name === 'context' && failed.has(x.v) ? ` title="${esc(failed.get(x.v))}"` : ''}>${CHECK}<span class="trunc">${esc(x.label)}</span>${ss.name === 'context' && failed.has(x.v) ? '<span class="k8s-dot" aria-label="Last fetch failed"></span>' : ''}</li>`).join('') : '<li class="ssel-none">No matches</li>';
    ul.children[ss.i]?.scrollIntoView?.({ block: 'nearest' });
  }
  function ssClose() {
    if (!ss) return;
    const { root } = ss; ss = null;
    root.querySelector('.ssel-pop')?.remove();
    root.classList.remove('open');
    root.querySelector('.ssel-btn')?.setAttribute('aria-expanded', 'false');
  }
  // the namespace list, once more when the picker opens on one over 30s old; an open list repaints
  async function refreshNamespaces() {
    page.nsAt = Date.now();
    const ctx = page.context, r = await sourceAction('k8s', 'namespaces', { context: ctx }, () => {});
    if (!r || ctx !== page.context) return;
    Object.assign(page, { namespaces: r.namespaces ?? null, nsError: r.nsError || null });
    if (ss?.name === 'namespace') { const at = ss.items[ss.i]?.v; ss.items = ssItems(); ss.i = Math.max(0, ss.items.findIndex(x => x.v === at)); ssPaint(); }
  }
  function ssChoose(n) {
    const x = ss.items[n], { name, cur } = ss;
    ssClose();
    render(); // the bar held still while open: show the latest
    if (!x || x.v === cur) return;
    window.HuntSelection?.clear();
    if (name === 'context') Object.assign(page, { context: x.v, namespace: '', namespaces: null, nsError: null, nsAt: 0 });
    else page.namespace = x.v;
    render();
    fetchIfStale();
  }
  view.addEventListener('click', e => {
    const btn = e.target.closest?.('.ssel-btn');
    if (btn) { const root = btn.closest('.ssel'); if (ss?.root === root) { ssClose(); render(); } else ssOpen(root); }
  });
  view.addEventListener('mousedown', e => { const li = e.target.closest?.('.ssel-pop li[data-n]'); if (li) { e.preventDefault(); ssChoose(+li.dataset.n); } });
  view.addEventListener('mouseover', e => { const li = e.target.closest?.('.ssel-pop li[data-n]'); if (li && ss && ss.i !== +li.dataset.n) { ss.i = +li.dataset.n; ssPaint(); } });
  view.addEventListener('input', e => { if (ss && e.target.closest?.('.ssel-search')) { ss.q = e.target.value; ss.items = ssItems(); ss.i = 0; ssPaint(); } });
  view.addEventListener('keydown', e => {
    if (!ss || !ss.root.contains(e.target)) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); if (ss.items.length) { ss.i = Math.min(Math.max(ss.i + (e.key === 'ArrowDown' ? 1 : -1), 0), ss.items.length - 1); ssPaint(); } }
    else if (e.key === 'Enter') { e.preventDefault(); ssChoose(ss.i); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); const b = ss.root.querySelector('.ssel-btn'); ssClose(); render(); b?.focus?.(); }
  });
  document.addEventListener('mousedown', e => { if (ss && !ss.root.contains(e.target)) { ssClose(); render(); } });
  view.addEventListener('focusout', e => { if (ss && !ss.root.contains(e.relatedTarget)) { ssClose(); render(); } });
  // ⌥← ⌥→ (or ⌥[ ⌥]) step through the groups, ⌃1–n (keys.js) jumps to one; ⌥1–9 (keys.js) picks a type inside the group
  document.addEventListener('keydown', e => {
    const step = { ArrowLeft: -1, BracketLeft: -1, ArrowRight: 1, BracketRight: 1 }[e.code];
    if (!step || !e.altKey || e.metaKey || e.ctrlKey || e.shiftKey || Hunt.tab !== 'containers' || state.mode !== 'k8s' || !kubectl() || det) return;
    if (e.target?.closest?.('input, textarea, select, [contenteditable="true"]')) return;
    e.preventDefault();
    const i = KGROUPS.findIndex(g => g[0] === groupOf(kind));
    setGroup(KGROUPS[(i + step + KGROUPS.length) % KGROUPS.length][0]);
  });
  // bare c / n open the context / namespace picker, like Iris; never while typing, with a modifier, or under a dialog
  document.addEventListener('keydown', e => {
    const name = { c: 'context', n: 'namespace' }[e.key];
    if (!name || e.repeat || window.HuntSelection?.blocked?.() || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || ss || Hunt.tab !== 'containers' || state.mode !== 'k8s') return;
    if (e.target?.closest?.('input, textarea, select, [contenteditable="true"]')) return;
    const root = view.querySelector?.(`.ssel[data-ssel="${name}"]`);
    if (root) { e.preventDefault(); ssOpen(root); }
  });

  // ── one column spec per type: [header, cell(row), class]; the name column comes first for all ──
  // [header, cell(row), class]: num = right-aligned, mono = IPs, ports, ages, versions
  const num = k => r => esc(r[k] ?? '—');
  const txt = k => r => `<span class="trunc" title="${esc(r[k] || '')}">${esc(r[k] || '—')}</span>`;
  // one pill for every status: green fine, amber partial or pending, red broken, grey done or unknown
  const tone = s => /CrashLoop|Error|Fail|OOMKilled|NotReady|ImagePull|ErrImage|Evicted|BackOff|Invalid|ExitCode:[1-9]|Signal:/i.test(s) ? 'bad'
    : /^(Running|Ready|Succeeded|Active|Normal|Bound|Available)$/.test(s) ? 'ok' : /Completed|Unknown|Terminating|^No$/.test(s) ? 'muted' : 'warn';
  const pill = (v, t = tone(String(v))) => `<span class="kpill kpill-${t}">${esc(v)}</span>`;
  const frac = (a, b) => pill(`${a}/${b}`, +a < +b ? 'warn' : 'ok');
  const shortAge = ms => { const s = Math.max(0, Math.round(ms / 1000)); return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m` : s < 86400 ? `${Math.floor(s / 3600)}h` : `${Math.floor(s / 86400)}d`; };
  const age = ts => ts && !isNaN(Date.parse(ts)) ? `<span title="${esc(new Date(Date.parse(ts)).toLocaleString())}">${shortAge(Date.now() - Date.parse(ts))}</span>` : '—';
  const AGE = ['Age', r => age(r.age), 'mono col-user'];
  const secs = s => s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m${s % 60 ? ` ${s % 60}s` : ''}` : `${Math.floor(s / 3600)}h ${Math.floor(s % 3600 / 60)}m`;
  const dur = r => !r.start ? '—' : r.end ? secs(Math.round((Date.parse(r.end) - Date.parse(r.start)) / 1000)) : `running ${secs(Math.max(0, Math.round((Date.now() - Date.parse(r.start)) / 1000)))}`;
  const replicas = [['Ready', r => frac(r.ready, r.desired)], ['Up to date', num('updated'), 'num'], ['Available', num('available'), 'num'], AGE];
  const KCOLS = {
    pods: [['Status', r => pill(r.phase)], ['Ready', r => frac(...String(r.ready).split('/'))], ['Restarts', num('restarts'), 'num'], ['Node', txt('node'), 'mono'], AGE],
    deployments: replicas, statefulsets: replicas,
    daemonsets: [['Desired', num('desired'), 'num'], ['Current', num('current'), 'num'], ['Ready', r => frac(r.ready, r.desired)], AGE],
    jobs: [['Completions', r => r.failed ? pill('Failed', 'bad') : r.end ? pill(r.completions, 'ok') : frac(...r.completions.split('/'))], ['Duration', dur, 'mono'], AGE],
    cronjobs: [['Schedule', txt('schedule'), 'mono'], ['Suspend', r => r.suspend ? pill('Suspended', 'warn') : pill('No', 'muted')], ['Last schedule', r => age(r.lastSchedule), 'mono'], AGE],
    services: [['Type', txt('type')], ['Cluster IP', txt('clusterIP'), 'mono'], ['External IP', txt('externalIP'), 'mono'], ['Ports', txt('ports'), 'mono'], AGE],
    ingresses: [['Class', txt('class')], ['Hosts', txt('hosts')], ['Address', txt('address'), 'mono'], AGE],
    configmaps: [['Keys', num('keys'), 'num'], AGE],
    secrets: [['Type', txt('type')], ['Keys', num('keys'), 'num'], AGE],
    nodes: [['Status', r => pill(r.status)], ['Roles', txt('roles')], ['Version', txt('version'), 'mono'], AGE],
    events: [['Type', r => pill(r.type, r.type === 'Normal' ? 'ok' : 'warn')], ['Reason', txt('reason')], ['Message', r => `<span class="trunc" title="${esc(r.message || '')}">${esc(r.message || '')}</span>`, 'wide'], AGE],
  };
  // a muted second line under the name, where it says something
  const SUB = { pods: r => r.owner, services: r => r.selector || 'no selector', events: r => r.object };
  const EMPTY_ICON = svg('<path d="M21 8l-9-5-9 5v8l9 5 9-5z"/><polyline points="3 8 12 13 21 8"/>', 22);
  const strip = h => String(h).replace(/<[^>]*>/g, '');
  // each row as rendered: search matches what's on screen, not the raw fields
  const prep = (t, r, n) => { const hk = k8sHideKey(t, r, page); return { r, hk, sub: SUB[t]?.(r), tds: KCOLS[t].map(([, f]) => f(r)), menu: kMenu(t, r, page, n, hk) }; };
  // ⋯ on each row: read-only, the commands pinned to the context and namespace the rows came from
  const kubectlFor = (t, at) => `kubectl --context ${shq(at.context)}${t === 'nodes' ? '' : ` -n ${shq(at.namespace)}`}`;
  const KIND1 = { pods: 'pod', deployments: 'deployment', statefulsets: 'statefulset', daemonsets: 'daemonset', jobs: 'job', cronjobs: 'cronjob', services: 'service', ingresses: 'ingress', configmaps: 'configmap', secrets: 'secret', nodes: 'node', events: 'event' };
  const copyBtn = (v, what, text, cls = '') => `<button${cls ? ` class="${cls}"` : ''} onclick="copyText(this.dataset.v, '${what}')" data-v="${esc(v)}">${ICON.copy}${text}</button>`;
  const kMenu = (t, r, at, n, hk) => `<td class="actions-cell" style="text-align:right;">${menu(`k8s-${n}`, [
    copyBtn(r.name, 'Name', 'Copy name'),
    at?.context && copyBtn(`${kubectlFor(t, at)} describe ${shq(`${KIND1[t] || t}/${r.name}`)}`, 'kubectl command', 'Copy describe command'),
    `<button onclick="HuntViews.containers.openDetail('${t}', this.dataset.v, 'describe')" data-v="${esc(r.name)}">${ICON.file}Describe</button>`,
    t === 'pods' && `<button onclick="HuntViews.containers.openDetail('${t}', this.dataset.v, 'logs')" data-v="${esc(r.name)}">${ICON.list}Logs</button>`,
    t === 'pods' && at?.context && !Hunt.sourceData.k8s?.demo && `<button onclick="HuntViews.containers.k8sLogs(this.dataset.v)" data-v="${esc(r.name)}">${ICON.term}Logs in terminal</button>`,
    hk && hidden.item('k8s', hk, `${hk.slice(k8sScope(t, at).length)}${t === 'nodes' ? '' : ` · ${at.namespace}`}`),
  ])}</td>`;
  // a pod by its owner (js/rowmenu.js k8sWho), so its restarts stay hidden; anything else by its name
  const k8sScope = (t, at) => `${at.context}/${t === 'nodes' ? '' : at.namespace}/${t}/`;
  const k8sHideKey = (t, r, at) => at?.context ? k8sScope(t, at) + (t === 'pods' ? k8sWho(r) : `${KIND1[t] || t}/${r.name}`) : null;
  const kTable = (t, rows, key, none) => rows.length ? `<div class="scroll"><table class="img-table k8s-table"><thead><tr><th>Name</th>${KCOLS[t].map(([h, , c]) => `<th${c ? ` class="${c}"` : ''}>${h}</th>`).join('')}<th></th></tr></thead><tbody>${rows.map(({ r, sub, tds, menu }) =>
    `<tr class="k8s-row" data-key="${esc(key + r.name)}" data-kname="${esc(r.name)}"><td class="col-name"><span class="trunc" title="${esc(r.name)}">${esc(r.name)}</span>${sub ? `<span class="trunc k8s-sub" title="${esc(sub)}">${esc(sub)}</span>` : ''}</td>${tds.map((td, i) => { const c = KCOLS[t][i][2]; return `<td${c ? ` class="${c}"` : ''}>${td}</td>`; }).join('')}${menu}</tr>`).join('')}</tbody></table></div>`
    : `<div class="empty-view k8s-empty">${EMPTY_ICON}<span>${none}</span></div>`;
  const tabsHtml = () => `<div class="k8s-tabs">
      <div class="subtabs k8s-groups" role="tablist" aria-label="Resource group  ⌃1–${KGROUPS.length}  ⌥← ⌥→">${KGROUPS.map(([g]) => `<button role="tab" class="txt" aria-selected="${groupOf(kind) === g}" tabindex="${groupOf(kind) === g ? 0 : -1}" onclick="HuntViews.containers.setGroup('${g}')">${g}</button>`).join('')}</div>
      <div class="subtabs" role="tablist" aria-label="${groupOf(kind)}">${KGROUPS.find(g => g[0] === groupOf(kind))[1].map(t => `<button role="tab" class="txt" aria-selected="${t === kind}" tabindex="${t === kind ? 0 : -1}" onclick="HuntViews.containers.setKind('${t}')">${KLABEL[t]}${(c => c && (c.rows.length > 0 || !c.fail) ? `<span class="seg-n">${c.rows.length}</span>` : '')(cache.get(cacheKey(t)))}</button>`).join('')}</div></div>`;

  // ── a failed kubectl, drawn: an icon per kind, what happened, what to do, the raw stderr on demand ──
  const FICON = {
    network: '<path d="M22.61 16.95A5 5 0 0 0 18 10h-1.26a8 8 0 0 0-7.05-6M5 5a8 8 0 0 0 4 15h9a5 5 0 0 0 1.7-.3"/><line x1="1" y1="1" x2="23" y2="23"/>',
    timeout: '<path d="M5 22h14M5 2h14M17 22v-4.17a2 2 0 0 0-.59-1.42L12 12l-4.41 4.41A2 2 0 0 0 7 17.83V22M7 2v4.17a2 2 0 0 0 .59 1.42L12 12l4.41-4.41A2 2 0 0 0 17 6.17V2"/>',
    auth: '<circle cx="7.5" cy="15.5" r="5.5"/><path d="M11.4 11.6 21 2M16 7l3 3M18.5 4.5l2 2"/>',
    forbidden: '<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>',
    config: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>',
    notfound: '<circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.65" y2="16.65"/>',
    other: '<circle cx="12" cy="12" r="10"/><line x1="12" y1="8" x2="12" y2="12"/><line x1="12" y1="16" x2="12.01" y2="16"/>',
  };
  // no automatic retries: Retry is one more fetch, and it spins and disables until that answers
  const retryBtn = (cls = 'btn-primary', act = 'onclick="HuntViews.containers.refreshK8s()"', busy = pending) =>
    `<button class="${cls} k8s-retry${busy ? ' spinning' : ''}" ${act}${busy ? ' disabled' : ''}>${refreshIcon}Retry</button>`;
  // the open "Show details" survives re-renders: the morph would close it
  let rawOpen = '';
  const sigOf = f => `${f.kind}|${f.title}|${f.detail}`;
  view.addEventListener('toggle', e => { const d = e.target; if (d.classList?.contains('k8s-fail-raw')) rawOpen = d.open ? d.dataset.sig : ''; }, true);
  function errCard(f, compact = false, busy) {
    const login = !compact && f.kind === 'auth' && (kv().contexts || []).find(c => c.name === page.context)?.login;
    let title = f.kind === 'forbidden' && !compact ? `You don't have access to ${KLABEL[kind]}${kind === 'nodes' ? '' : ` in ${page.namespace}`}` : f.title;
    // one of this Mac's clusters that is just stopped: say so, and start it from here
    const down = !compact && ['network', 'timeout'].includes(f.kind) && window.HuntClusters?.down(page.context);
    if (down) f = { ...f, title: `${down.name} is stopped`, detail: 'It is one of the clusters on this Mac.', hint: '' }, title = f.title;
    const acts = [
      down && '<button class="btn-primary" onclick="HuntClusters.start(HuntViews.containers.context())">Start it</button>',
      compact ? retryBtn('bulk-btn', 'data-kd="refresh"', busy) : retryBtn(down ? 'bulk-btn' : undefined),
      !compact && f.kind !== 'forbidden' && (kv().contexts || []).length > 1 && '<button class="bulk-btn" onclick="HuntViews.containers.pickContext()">Switch context</button>',
      login && copyBtn(login, 'Login command', 'Copy login command', 'bulk-btn'),
    ].filter(Boolean).join('');
    return `<section class="k8s-fail k8s-fail-${esc(f.kind)}${compact ? ' compact' : ''}">
      <div class="k8s-fail-icon">${svg(FICON[f.kind] || FICON.other, compact ? 18 : 24)}</div>
      <h3>${esc(title)}</h3>
      <p class="k8s-fail-detail" title="${esc(f.detail)}">${esc(f.kind === 'forbidden' && !compact ? 'Other types and namespaces still work.' : f.detail)}</p>
      ${f.hint ? `<p class="k8s-fail-hint">${esc(f.hint)}</p>` : ''}
      <div class="k8s-fail-acts">${acts}</div>
      ${f.raw ? `<details class="k8s-fail-raw" data-sig="${esc(sigOf(f))}"${rawOpen === sigOf(f) ? ' open' : ''}><summary>Show details</summary><pre>${esc(f.raw)}</pre>${copyBtn(f.raw, 'Error', 'Copy', 'link-btn')}</details>` : ''}
    </section>`;
  }
  // a cluster just made or started, or picked from the list: show it, read fresh
  function openContext(ctx) {
    det = null; ssClose(); window.HuntClusters?.leave();
    state.mode = 'k8s'; save();
    for (const key of [...cache.keys()]) if (key.includes(`:${ctx}/`)) cache.delete(key);
    failed.delete(ctx); cfgFail = null; opened = true;
    Object.assign(page, { context: ctx, namespace: '', namespaces: null, nsError: null, nsAt: 0 });
    render();
    return fetchK8s({ retry: true });
  }
  // a deleted cluster's context is no longer a pick; a started one is worth reading again
  function clusterChanged(ctx, op) {
    if (page.context !== ctx) return;
    if (op === 'delete') { Object.assign(page, { context: '', namespace: '', namespaces: null, nsError: null, nsAt: 0 }); cache.clear(); }
    fetchK8s({ retry: true });
  }
  function pickContext() { const root = view.querySelector?.('[data-ssel="context"]'); if (root) ssOpen(root); }

  function renderK8s(stats, tools) {
    const k = kv();
    stats.html = tools.html = '';
    if (det) return renderDetail();
    const local = window.HuntClusters?.page();
    if (local) { setViewResult(0, 0); view.html = local; return; }
    const c = cur();
    if (c) c.prepped ||= c.rows.map((r, n) => prep(kind, r, n)); // once per fetch, not per render
    lastIn[groupOf(kind)] = kind;
    const bar = `<div class="subbar k8s-bar">${modeSwitch()}
      ${k.contexts?.length ? searchSelect('context', 'Context', k.context, '', 'c') : ''}
      ${k.context ? searchSelect('namespace', 'Namespace', k.namespace, k.nsError, 'n') : ''}
      ${c?.truncated ? '<span class="subbar-count">Showing the first 500</span>' : ''}
      <span class="k8s-hidden">${k.context ? hidden.control('k8s', k8sScope(kind, page), c?.prepped?.map(p => p.hk)) : ''}</span>
      <span class="k8s-right">${c ? `<span class="subbar-count k8s-at" title="${new Date(c.at).toLocaleString()}">Updated ${new Date(c.at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' })}</span>` : ''}
      <button class="icon-btn k8s-refresh ${pending ? 'spinning' : ''}" title="Refresh" aria-label="Refresh" onclick="HuntViews.containers.refreshK8s()">${refreshIcon}</button>
      ${window.HuntClusters ? `<button class="icon-btn k8s-refresh" title="Clusters on this Mac" aria-label="Clusters on this Mac" onclick="HuntClusters.open()">${HuntClusters.icons.stack}</button><button class="bulk-btn kc-new" title="New cluster" onclick="HuntClusters.create()">${HuntClusters.icons.plus}<span>New cluster</span></button>` : ''}</span></div>
      ${window.HuntClusters?.strip() || ''}${k.context && !k.none ? tabsHtml() : ''}`;
    // an open picker stays as it is: only the table below it changes
    const keep = ss && view.querySelector?.('.k8s-body');
    const show = body => { if (keep) { keep.html = body; const h = view.querySelector('.k8s-hidden'); if (h && k.context) h.html = hidden.control('k8s', k8sScope(kind, page), c?.prepped?.map(p => p.hk)); } else view.html = `${bar}<div class="k8s-body" aria-live="polite">${body}</div>`; };
    // no kubectl or no context at all: the way to a first cluster, not an error
    if (window.HuntClusters && (k.kubectl === false || k.none)) { setViewResult(0, 0); return show(HuntClusters.hero()); }
    if (cfgFail && !c) { setViewResult(0, 0); return show(errCard(cfgFail)); }
    if (k.fail && !k.contexts?.length && !c) { setViewResult(0, 0); return show(errCard(k.fail)); }
    // known to be stopped: no need to wait for kubectl to give up on it
    if (!c) return show(window.HuntClusters?.down(page.context) ? errCard({ kind: 'network', title: '', detail: '' }) : skeleton());
    if (c.fail && !c.rows.length) { setViewResult(0, 0); return show(errCard(c.fail)); }
    const q = searchInput.value.trim().toLowerCase();
    const scope = k8sScope(kind, page);
    const shown = c.prepped.filter(p => !hidden.has('k8s', p.hk));
    const rows = shown.filter(p => hit(q, p.r.name, p.sub || '', ...p.tds.map(strip)));
    setViewResult(rows.length, shown.length);
    if (!shown.length && c.rows.length) return show(hidden.empty('k8s', c.rows.length, scope));
    const where = kind === 'nodes' ? 'in this cluster' : 'in this namespace';
    const sf = c.fail || k.fail; // a list or scan-level failure over rows already here
    const stale = sf ? `<div class="k8s-stale">${svg(FICON[sf.kind] || FICON.other, 13)}<span class="trunc">Showing data from ${esc(timeAgo(c.at))} · couldn't refresh: ${esc(sf.title)}</span>${retryBtn('link-btn')}</div>` : '';
    show(`${stale}<div class="${sf ? 'k8s-dim' : ''}">${kTable(kind, rows, `k8s:${cacheKey(kind)}`, q ? 'No matches' : `No ${KLABEL[kind].toLowerCase()} ${where}`)}</div>`);
  }


  function render() {
    if (Hunt.tab !== 'containers') return;
    if (!probed) { probed = true; sourceAction('k8s', 'probe', {}, () => {}); }
    if (state.mode === 'k8s' && k8sOn() && !opened) { opened = true; if (kubectl()) fetchIfStale(); window.HuntClusters?.load(); } // opening Kubernetes mode: one scan
    const raw = Hunt.sourceData.containers, d = visible(raw);
    const stats = document.getElementById('viewStats'), tools = document.getElementById('viewTools');
    if (state.mode === 'k8s' && k8sOn()) return renderK8s(stats, tools);
    if (!d?.available) {
      stats.html = tools.html = '';
      view.html = (d && modeSwitch() ? `<div class="subbar">${modeSwitch()}</div>` : '') + (!d ? '<div class="empty-view">Looking for Docker…</div>' : emptyHero({ title: d.reason,
        text: 'Start your container runtime and its containers, images, volumes and Kubernetes pods show up here on their own.',
        act: ['Browse apps', 'AppMarket.open()'],
        hints: [['OrbStack', 'open -a OrbStack'], ['Docker Desktop', 'open -a Docker'], ['Colima', 'colima start']] }));
      return;
    }
    const r = d.reclaimable, up = HuntViews.containers.running(d), n = d.containers.length;
    stats.html = `
      <div class="stat"><span class="stat-value">${up}/${n}</span><span class="stat-label">running</span></div>
      <div class="stat"><span class="stat-value">${bytes(total(['containers', 'images', 'build', 'volumes'], r).size)}</span><span class="stat-label">reclaimable</span></div>`;
    tools.html = appsBtn + cleanupMenuHTML(r);

    const tab = TABS[state.tab] ? state.tab : 'containers';
    const filters = TABS[tab].filters;
    const f = filters.some(([k]) => k === state.filter[tab]) ? state.filter[tab] : 'all';
    const q = searchInput.value.trim().toLowerCase();
    const meta = {
      containers: `${d.containers.length} · ${bytes(d.containers.reduce((n, c) => n + c.size, 0))}`,
      stacks: `${(d.stacks || []).length} · ${(d.stacks || []).filter(s => s.running).length} running`,
      images: `${d.images.length} · ${bytes(imagesSize(raw, d.images))}`,
      volumes: `${d.volumes.length} · ${bytes(d.volumes.reduce((n, v) => n + Math.max(0, v.size), 0))}`,
      build: bytes(d.buildCache.size),
    };
    const ctx = CLEANUPS[CONTEXT[tab]], ctxTotal = total(ctx.kinds, r);
    const all = { containers: d.containers.filter(c => !c.k8s?.sandbox), stacks: d.stacks || [], images: d.images, volumes: d.volumes }[tab];
    const scope = `containers:${tab}`;
    const patterns = PATTERNS[tab] ? HuntPatterns.find(scope, all, KEY[tab], PATTERNS[tab]) : [];
    const list = LISTS[tab] && HuntPatterns.filter(scope, LISTS[tab](d, f, q), KEY[tab]);
    const pattern = HuntPatterns.on(scope);
    if (list) setViewResult(list.length, all.length);
    // Searching: act on the matches you could remove anyway, like Servers' "Kill N matching"
    const matching = q && list ? list.filter(REMOVABLE[tab]) : null;

    const regions = Live.regions();
    regions.render(view, `
      <div class="subbar">
        ${modeSwitch()}
        <div class="subtabs" role="tablist">${Object.entries(TABS).map(([k, t], i) => `
        <button role="tab" aria-selected="${k === tab}" onclick="HuntViews.containers.setTab('${k}')" aria-label="${t.label}" title="${t.label} \u00B7 ${meta[k]}  \u2325${i + 1}">${svg(t.icon, 16)}<span class="tab-label">${t.label}</span></button>`).join('')}
        </div>
        ${filters.length ? `<div class="seg">${filters.map(([k, label]) => `<button class="${k === f ? 'active' : ''}" onclick="HuntViews.containers.setFilter('${k}')">${label}</button>`).join('')}</div>` : ''}
        ${tab === 'build' ? '' : hidden.control(`containers:${tab}`, '', (raw[tab] || []).map(HIDE[tab]))}
        ${patterns.length ? `<div class="patterns">${HuntPatterns.html(scope, patterns)}</div>` : ''}
        ${list && !q && (f !== 'all' || pattern) ? `<span class="subbar-count">${list.length} of ${all.length}</span>` : ''}
        ${matching ? `<button class="kill-all-btn subbar-action" ${matching.length ? '' : 'disabled'} onclick="HuntViews.containers.removeMatching()" title="Only items nothing uses">
          ${ICON.trash}${matching.length ? `Remove ${matching.length} matching` : 'Nothing matching to remove'}</button>` : `<button class="${ctx.danger ? 'orphan-btn' : 'kill-all-btn'} subbar-action" ${ctxTotal.count ? '' : 'disabled'} onclick="HuntViews.containers.prune(${CONTEXT[tab]})" title="Same as: ${ctx.cli}">
          ${ICON.trash}${!ctxTotal.count ? `No ${ctx.label.toLowerCase()}`
            : tab === 'build' ? `Clear build cache · ${bytes(ctxTotal.size)}`
            : `Remove ${plural(ctxTotal.count, ctx.label.toLowerCase().replace(/s$/, ''), ctx.label.toLowerCase())}${inclHidden(ctx.kinds)} · ${bytes(ctxTotal.size)}`}
        </button>`}
      </div>
      ${goingHTML(d)}
      ${empty(tab, d, list, f, q, pattern) || (tab === 'build' ? BODIES.build(d) : BODIES[tab](regions, list, d.k8sContext))}`);
  }

  // Nothing to list: a search or filter says so with the way back; a truly empty tab gets the full screen
  const NOUN = { containers: 'containers', stacks: 'stacks', images: 'images', volumes: 'volumes' };
  const HEROES = {
    containers: { title: 'No containers yet', text: 'Run one and it shows up here with its CPU, memory, ports and a shell.', hints: [['Try one', 'docker run -d -p 8080:80 nginx'], ['Or a project', 'docker compose up -d']], act: ['Browse apps', 'AppMarket.open()'] },
    stacks: { title: 'No Compose stacks', text: 'Containers started with docker compose show up here as one stack you can start, stop or tear down together.', hints: [['In a project with a compose file', 'docker compose up -d']], act: ['Browse apps', 'AppMarket.open()'] },
    images: { title: 'No images yet', text: 'Images you pull or build land here, with what uses each one and how much space it takes.', hints: [['Pull one', 'docker pull alpine'], ['Or build', 'docker build -t my-app .']] },
    volumes: { title: 'No volumes', text: 'Named volumes keep a container\'s data between runs. They show up here with what uses them.', hints: [['Make one', 'docker volume create my-data']] },
    build: { title: 'Build cache is empty', text: 'docker build keeps layers here so the next build is faster. Nothing to clear.', tone: 'green' },
  };
  function empty(tab, d, list, f, q, pattern) {
    const icon = svg(TABS[tab].icon, 26);
    if (tab === 'build') return d.buildCache.size ? '' : emptyHero({ icon, ...HEROES.build });
    if (!list || list.length) return '';
    if (q) return emptyMatch(NOUN[tab]);
    if (f !== 'all' || pattern) return emptyMatch(NOUN[tab], 'Show all', `HuntViews.containers.setFilter('all')`);
    const n = (Hunt.sourceData.containers[tab] || []).filter(x => hidden.has(`containers:${tab}`, HIDE[tab](x))).length;
    if (n) return hidden.empty(`containers:${tab}`, n);
    return emptyHero({ icon, ...HEROES[tab] });
  }

  // What a single remove would accept: stopped plain containers, anything nothing uses
  const REMOVABLE = {
    stacks: () => false, // a stack goes down from its own menu, with its own warning
    containers: c => stopped(c) && !c.k8s,
    images: i => !i.containers,
    volumes: v => !v.containers,
  };
  const REMOVE = {
    containers: c => ['removeContainer', { id: c.id }, c.name],
    images: i => ['removeImage', { id: i.id }, i.tags[0] || short(i.id)],
    volumes: v => ['removeVolume', { name: v.name }, v.anonymous ? short(v.name) : v.name],
  };

  async function removeMatching() {
    const d = visible(Hunt.sourceData.containers);
    const tab = state.tab, f = state.filter[tab] || 'all';
    const items = LISTS[tab](d, f, searchInput.value.trim().toLowerCase()).filter(REMOVABLE[tab]).map(REMOVE[tab]);
    if (!items.length) return;
    const kind = { containers: 'container', images: 'image', volumes: 'volume' }[tab];
    const ok = await confirmDialog(`Remove ${plural(items.length, kind)} matching "${searchInput.value.trim()}"?`,
      items.map(x => x[2]).join(', ') + (tab === 'volumes' ? '\nVolume data cannot be recovered.' : ''), 'Remove');
    if (!ok) return;
    let done = 0;
    for (const [action, params] of items) if (await sourceAction('containers', action, params)) done++;
    showToast(`Removed ${plural(done, kind)}`);
  }

  // Single-item actions; removals ask first and name exactly what goes
  async function act(action, value) {
    closeAllMenus();
    const d = Hunt.sourceData.containers;
    const params = action === 'removeVolume' ? { name: value } : { id: value };
    const name = action === 'removeVolume' ? value
      : action === 'removeImage' ? (d.images.find(i => i.id === value)?.tags[0] || short(value))
      : d.containers.find(c => c.id === value)?.name || short(value);
    if (action.startsWith('remove')) {
      const kind = { removeContainer: 'container', removeImage: 'image', removeVolume: 'volume' }[action];
      const detail = kind === 'volume' ? 'Its data is deleted for good.' : 'This cannot be undone.';
      if (!await confirmDialog(`Remove ${kind} ${name}?`, detail, 'Remove')) return;
    }
    if (await sourceAction('containers', action, params)) showToast(`${action === 'start' ? 'Started' : action === 'stop' ? 'Stopped' : 'Removed'} ${name}`);
  }

  async function prune(i) {
    const c = CLEANUPS[i];
    const r = Hunt.sourceData.containers?.reclaimable;
    cleanupOpen = false;
    render();
    if (!c || !r) return;
    const t = total(c.kinds, r);
    if (!t.count) return;
    const parts = {
      containers: r.containers.count && plural(r.containers.count, 'stopped container')
        + (k8sStopped() ? ` (${k8sStopped()} are old Kubernetes restarts the cluster no longer needs)` : ''),
      dangling: r.dangling.count && plural(r.dangling.count, 'dangling image'),
      images: r.images.count && plural(r.images.count, 'unused image'),
      build: r.build.count && `build cache (${bytes(r.build.size)})`,
      volumes: r.volumes.count && `${plural(r.volumes.count, 'unused volume')} and their data`,
    };
    const ok = await confirmDialog(`Remove ${c.label.toLowerCase()}?`,
      `${c.kinds.map(k => parts[k]).filter(Boolean).join(', ')}${hiddenIn(c.kinds) ? `, including ${hiddenIn(c.kinds)} you hid from the list` : ''}${c.strong && hiddenByStopped() ? `. Also ${plural(hiddenByStopped(), 'hidden image')} only stopped containers use` : ''}. About ${bytes(t.size)}. Anything in use stays.${c.danger ? ' Volume data cannot be recovered.' : ''}\nSame as: ${c.cli}`, 'Remove');
    if (!ok) return;
    showToast('Cleaning up…', 'info', 'prune');
    const res = await sourceAction('containers', 'prune', { kinds: c.kinds });
    if (res) showToast(`Freed ${bytes(res.reclaimed)}`, 'success', 'prune');
  }

  // Stack-wide actions. Update runs in Hunt's terminal so you see the pull happen.
  async function stack(op, name) {
    closeAllMenus();
    if (op === 'show') { state.tab = 'containers'; save(); searchInput.value = name; searchInput.dispatchEvent(new Event('input')); return; }
    if (op === 'update') return openSession({ kind: 'update', stack: name }, `Update ${name}: docker compose pull && up -d`, 'containers');
    if (op === 'down' && !await confirmDialog(`Take down ${name}?`, 'Its containers and network are removed. Volumes and their data stay, and Update or docker compose up brings it back.\nSame as: docker compose down', 'Take down')) return;
    showToast(`${{ start: 'Starting', stop: 'Stopping', restart: 'Restarting', down: 'Taking down' }[op]} ${name}…`, 'info', 'stack');
    if (await sourceAction('containers', 'stack', { stack: name, op })) showToast(`${{ start: 'Started', stop: 'Stopped', restart: 'Restarted', down: 'Took down' }[op]} ${name}`, 'success', 'stack');
  }
  async function locate(name) {
    closeAllMenus();
    const r = await sourceAction('containers', 'locateCompose', { stack: name });
    if (r?.file) showToast(`${name} updates from ${tildify(r.file)} now`, 'success');
  }
  function openCompose(name) {
    closeAllMenus();
    const s = Hunt.sourceData.containers?.stacks?.find(x => x.name === name);
    if (s?.filesFound[0]) openEditor(s.filesFound[0]);
  }
  // A shell inside a running container, if its image ships one (distroless and scratch don't)
  async function shell(id) {
    closeAllMenus();
    const c = Hunt.sourceData.containers?.containers.find(x => x.id === id);
    const r = await sourceAction('containers', 'canShell', { id });
    if (!r) return;
    if (!r.ok) return showToast(`${c?.name || 'This container'} has no shell: its image ships without one`, 'warn');
    openSession({ kind: 'shell', id }, `${c?.name || short(id)} · shell`, 'containers');
  }

  function toggleCleanup(open = !cleanupOpen) { cleanupOpen = open; render(); }
  document.addEventListener('click', e => { if (cleanupOpen && !e.target.closest('.cleanup-wrapper')) toggleCleanup(false); });
  document.addEventListener('keydown', e => { if (cleanupOpen && e.key === 'Escape') toggleCleanup(false); });


  // ── selection (js/selection.js): what a row is, and what can be done to many ──
  // Keys carry the kind, so a selection can span sub-tabs: c:<id>, i:<id>, v:<name>
  // hidden rows are never picked: selection drops them, bulk actions never see them
  const SCOPES = { c: 'containers', i: 'images', v: 'volumes', s: 'stacks' };
  function pick(key) {
    const p = pickAny(key), t = SCOPES[key[0]];
    if (!p) return null;
    const hid = key.startsWith('k8s:') ? hidden.has('k8s', k8sHideKey(kind, p.raw, page)) : t && p.raw && hidden.has(`containers:${t}`, HIDE[t](p.raw));
    return hid ? null : p;
  }
  function pickAny(key) {
    const k = kv();
    if (key.startsWith('k8s:')) {
      const pre = `k8s:${cacheKey(kind)}`, c = cur();
      if (!key.startsWith(pre) || !c) return null; // picked in another context, namespace or type
      const name = key.slice(pre.length), r = c.rows.find(x => x.name === name);
      if (!r) return null;
      const { name: _, hash: __, ...facts } = r;
      return { kind: kind.replace(/s$/, '').replace(/sse$/, 'ss'), name, raw: r, facts: { context: k.context, ...(kind === 'nodes' ? {} : { namespace: k.namespace }), ...facts } };
    }
    const d = Hunt.sourceData.containers;
    if (!d?.available) return null;
    const id = key.slice(2);
    const ago = ts => ts ? timeAgo(ts) : 'never';
    if (key.startsWith('c:')) {
      const c = d.containers.find(x => x.id === id);
      return c && { kind: 'container', name: c.k8s ? c.k8s.pod : c.name, ref: c.id, raw: c, k8sContext: c.k8s ? d.k8sContext : null, facts: {
        id: short(c.id), image: c.image, state: c.state, status: c.status, ports: c.ports.join(', '), 'compose project': c.project,
        kubernetes: c.k8s && `pod ${c.k8s.pod}, namespace ${c.k8s.namespace}, container ${c.k8s.container}`,
        'last ran': stopped(c) ? ago(c.lastUsed) : 'running now', 'disk (writable layer)': bytes(c.size), volumes: c.volumes.join(', '),
      } };
    }
    if (key.startsWith('i:')) {
      const im = d.images.find(x => x.id === id);
      return im && { kind: 'image', name: im.tags[0] || short(im.id), raw: im, facts: {
        id: short(im.id), tags: im.tags.join(', ') || '(none, dangling)', size: bytes(im.size), 'not shared with other images': bytes(im.unique),
        'used by containers': im.containers, running: im.running ? 'yes' : 'no', 'last used': im.running ? 'now' : ago(im.lastUsed), created: ago(im.createdAt),
      } };
    }
    const v = d.volumes.find(x => x.name === id);
    return v && { kind: 'volume', name: v.anonymous ? short(v.name) : v.name, raw: v, facts: {
      name: v.name, size: bytes(v.size), 'used by containers': v.containers, 'compose project': v.project, anonymous: v.anonymous ? 'yes' : '',
      'last used': v.running ? 'now' : ago(v.lastUsed),
    } };
  }
  // Bulk actions offer only what Docker would accept, and say how many of the rest stay
  function bulk(items) {
    const of = k => items.filter(i => i.kind === k).map(i => i.raw);
    const running = of('container').filter(c => !stopped(c) && !c.k8s);
    const idle = of('container').filter(c => stopped(c) && !c.k8s);
    // Kubernetes owns its pods: Hunt hands over the kubectl commands instead of changing them
    const pods = of('container').filter(c => c.k8s), ctx = Hunt.sourceData.containers?.k8sContext;
    const removable = [
      ...of('container').filter(REMOVABLE.containers).map(REMOVE.containers),
      ...of('image').filter(REMOVABLE.images).map(REMOVE.images),
      ...of('volume').filter(REMOVABLE.volumes).map(REMOVE.volumes),
    ];
    const run = async (verb, list, detail) => {
      if (verb !== 'Start' && !await confirmDialog(`${verb} ${plural(list.length, 'item')}?`, list.map(x => x[2]).join(', ') + (detail ? `\n${detail}` : ''), verb)) return false;
      let done = 0;
      for (const [action, params] of list) if (await sourceAction('containers', action, params)) done++;
      showToast(`${{ Start: 'Started', Stop: 'Stopped', Restart: 'Restarted' }[verb] || 'Removed'} ${plural(done, 'item')}`);
      return true;
    };
    const k = c => `kubectl --context ${shq(ctx)} -n ${shq(c.k8s.namespace)}`;
    return [
      idle.length && { label: `Start ${idle.length}`, icon: ICON.play, run: () => run('Start', idle.map(c => ['start', { id: c.id }, c.name])) },
      running.length && { label: `Restart ${running.length}`, icon: ICON.restart, run: () => run('Restart', running.map(c => ['restart', { id: c.id }, c.name])) },
      running.length && { label: `Stop ${running.length}`, icon: ICON.stop, run: () => run('Stop', running.map(c => ['stop', { id: c.id }, c.name])) },
      pods.length && ctx && { label: 'Copy kubectl logs', icon: ICON.copy, run: () => copyText([...new Set(pods.map(c => `${k(c)} logs ${shq(c.k8s.pod)} -c ${shq(c.k8s.container)}`))].join('\n'), 'kubectl commands') },
      pods.length && ctx && { label: 'Copy restart', icon: ICON.copy, title: 'kubectl delete pod: its Deployment starts a fresh one',
        // one line per pod: a pod's sidecars and old restarts are the same pod, deleted once
        run: () => copyText([...new Set(pods.map(c => `${k(c)} delete pod ${shq(c.k8s.pod)}`))].join('\n'), 'kubectl commands') },
      pods.length && Hunt.sourceData.containers?.k8sStop && { label: 'Stop Kubernetes', icon: ICON.stop, danger: true, title: 'Stops the whole cluster: Kubernetes restarts any single pod you kill', run: stopK8s },
      removable.length && { label: `Remove ${removable.length}`, icon: ICON.trash, danger: true,
        run: () => run('Remove', removable, of('volume').length ? 'Volume data cannot be recovered.' : 'This cannot be undone.') },
    ].filter(Boolean);
  }

  // A pod you kill comes straight back, so the way to stop them is stopping the cluster
  async function stopK8s() {
    const n = new Set((Hunt.sourceData.containers?.containers || []).filter(c => c.k8s && !stopped(c)).map(c => `${c.k8s.namespace}/${c.k8s.pod}`)).size; // pods, not their containers
    if (!await confirmDialog('Stop Kubernetes?', `Stops the cluster and its ${plural(n, 'pod')}. Start it again from OrbStack or with orbctl start k8s.`, 'Stop')) return false;
    showToast('Stopping Kubernetes\u2026');
    if (await sourceAction('containers', 'stopK8s')) { showToast('Kubernetes stopped'); }
    return true;
  }

  // ── detail: one resource, read on demand (sources/k8s.rs object). Overview, Describe, YAML, and Logs for pods ──
  let det = null; // { kind, name, context, namespace, tab, container, previous, q, wrap, data: { tab: answer }, scroll }
  const DTABS = t => ['overview', 'describe', 'yaml', ...(t === 'pods' ? ['logs'] : [])];
  const DLABEL = { overview: 'Overview', describe: 'Describe', yaml: 'YAML', logs: 'Logs' };
  // one answer per request: a reply for another resource, tab, container or run is dropped
  async function loadDetail(tab) {
    const d = det; if (!d) return;
    const body = { context: d.context, namespace: d.namespace, kind: d.kind, name: d.name, view: tab };
    if (tab === 'logs') Object.assign(body, { container: d.container, previous: d.previous });
    const prev = d.req[tab], was = d.data[tab];
    const token = d.req[tab] = JSON.stringify(body);
    // the same request again (Retry) keeps its card, spinning; another container or run starts clean
    d.data[tab] = was?.error && prev === token ? { ...was, retrying: true } : { loading: true };
    if (det === d && d.tab === tab) render();
    let error;
    const r = await sourceAction('k8s', 'object', body, e => { error = e; });
    if (det !== d || d.req[tab] !== token) return;
    d.data[tab] = r ? (r.error ? { error: r.error, fail: r.fail } : r) : { error: error || 'Failed' };
    // the overview names the containers: a logs tab with none picked takes the first
    if (tab === 'overview' && !d.container && d.kind === 'pods') {
      d.container = containersOf(r?.object)[0]?.name || '';
      if (d.container && d.data.logs) loadDetail('logs'); // it went out before the containers were known
    }
    if (d.tab === tab || tab === 'overview') render();
  }
  function openDetail(t, name, tab = 'overview') {
    window.closeAllMenus?.();
    const sc = view.querySelector?.('.k8s-body .scroll');
    det = { kind: t, name, context: page.context, namespace: page.namespace, tab, container: '', previous: false, q: '', wrap: true, data: {}, req: {}, scroll: sc ? sc.scrollTop : 0 };
    loadDetail('overview'); // its containers fill the logs picker
    if (tab !== 'overview') loadDetail(tab); // in parallel, its skeleton shows at once
    render();
  }
  function closeDetail() {
    const top = det?.scroll || 0;
    det = null;
    render();
    const sc = view.querySelector?.('.k8s-body .scroll');
    if (sc) sc.scrollTop = top;
  }
  const containersOf = o => (o?.spec?.containers || o?.spec?.template?.spec?.containers || o?.spec?.jobTemplate?.spec?.template?.spec?.containers || []);
  const kvChips = m => m && Object.keys(m).length ? Object.entries(m).map(([k, v]) => `<span class="chip chip-mux" title="${esc(k)}=${esc(v)}">${esc(k)}=${esc(v)}</span>`).join(' ') : '<span class="code">—</span>';
  // keys only: values are in YAML (a Secret's come back masked)
  const keySizes = o => Object.entries(o.data).map(([k, v]) => `<span class="chip chip-mux">${esc(k)}${o.kind === 'Secret' ? '' : ` · ${String(v).length} B`}</span>`).join(' ');
  function overviewHTML(r) {
    const o = r.object || {}, m = o.metadata || {}, spec = o.spec || {};
    const row = (k, v) => v ? `<div><span>${k}</span><div>${v}</div></div>` : '';
    const ann = m.annotations && Object.keys(m.annotations).length ? `<details><summary>${Object.keys(m.annotations).length} annotations</summary><pre>${esc(Object.entries(m.annotations).map(([k, v]) => `${k}: ${v}`).join('\n'))}</pre></details>` : '';
    const conds = (o.status?.conditions || []).map(c => pill(c.type, c.status === 'True' ? 'ok' : 'warn')).join(' ');
    const cts = containersOf(o).map(c => `<div class="k8s-ct"><b>${esc(c.name)}</b> <code>${esc(c.image || '')}</code>${(c.ports || []).map(p => ` <span class="chip chip-mux">${esc(p.containerPort)}/${esc(p.protocol || 'TCP')}</span>`).join('')}</div>`).join('');
    const ports = (spec.ports || []).map(p => `<span class="chip chip-mux">${esc(p.port)}${p.targetPort ? `→${esc(p.targetPort)}` : ''}/${esc(p.protocol || 'TCP')}</span>`).join(' ');
    const sel = spec.selector?.matchLabels || (spec.selector && !spec.selector.matchExpressions ? spec.selector : null);
    const owner = (m.ownerReferences || []).map(x => `${x.kind}/${x.name}`).join(', ');
    const evs = (r.events || []).length ? `<table class="img-table"><tbody>${r.events.map(e => `<tr><td>${pill(e.type, e.type === 'Normal' ? 'ok' : 'warn')}</td><td>${esc(e.reason || '')}</td><td>${esc(e.message || '')}</td><td class="mono">${age(e.age)}</td></tr>`).join('')}</tbody></table>` : '<span class="code">No recent events</span>';
    return `<div class="app-facts k8s-facts">${row('Kind', esc(o.kind || det.kind))}${row('Namespace', esc(m.namespace || ''))}${row('Created', esc(m.creationTimestamp || ''))}${row('Owner', esc(owner))}
      ${row('Labels', kvChips(m.labels))}${row('Annotations', ann)}${row('Conditions', conds)}${row('Containers', cts)}${row('Ports', ports)}${row('Selector', sel ? kvChips(sel) : '')}${row('Data', o.data ? keySizes(o) : '')}</div>
      <h4 class="k8s-h">Events</h4>${evs}`;
  }
  const logLines = (text, q) => { const lines = (text || '').split('\n'); q = q.trim().toLowerCase(); return q ? lines.filter(l => l.toLowerCase().includes(q)) : lines; };
  function renderDetail() {
    const d = det, r = d.data[d.tab] || {}, cts = containersOf(d.data.overview?.object);
    const tabs = `<div class="subtabs" role="tablist">${DTABS(d.kind).map(t => `<button role="tab" class="txt" aria-selected="${t === d.tab}" data-kd="tab" data-v="${t}">${DLABEL[t]}</button>`).join('')}</div>`;
    const logBar = d.tab === 'logs' ? `<div class="subbar k8s-logbar">
      ${cts.length > 1 ? `<select data-kd="container" aria-label="Container">${cts.map(c => `<option${c.name === d.container ? ' selected' : ''}>${esc(c.name)}</option>`).join('')}</select>` : ''}
      <label class="k8s-chk"><input type="checkbox" data-kd="previous"${d.previous ? ' checked' : ''}> Previous</label>
      <label class="k8s-chk"><input type="checkbox" data-kd="wrap"${d.wrap ? ' checked' : ''}> Wrap</label>
      <input class="k8s-logq" data-kd="q" placeholder="Filter lines…" value="${esc(d.q)}" spellcheck="false">
      <button class="bulk-btn" data-kd="copy">Copy</button></div>` : '';
    const body = r.loading ? skeleton() : r.error ? errCard(r.fail || { kind: 'other', title: `Couldn't load ${DLABEL[d.tab]}`, detail: r.error, hint: '', raw: r.error }, true, r.retrying)
      : d.tab === 'overview' ? overviewHTML(r)
      : `<pre class="k8s-pre${d.wrap || d.tab !== 'logs' ? ' wrap' : ''}">${esc((d.tab === 'logs' ? logLines(r.text, d.q) : [r.text || '']).join('\n'))}</pre>`;
    view.html = `<div class="k8s-detail"><div class="subbar k8s-bar"><button class="bulk-btn" data-kd="back" title="Back (Esc)">← Back</button>
      <span class="k8s-title"><span class="code">${esc(d.kind)}/</span>${esc(d.name)}</span>${tabs}
      <span class="k8s-right"><button class="icon-btn k8s-refresh" title="Refresh" aria-label="Refresh" data-kd="refresh">${refreshIcon}</button></span></div>${logBar}<div class="k8s-dbody" aria-live="polite">${body}</div></div>`;
  }
  // a plain click opens a row; a drag, a text selection, a modifier or a button does not
  // a single click, after a beat: a double-click selects text instead
  let downAt = null, openTimer = 0;
  view.addEventListener('mousedown', e => { downAt = [e.clientX, e.clientY]; });
  view.addEventListener('dblclick', () => clearTimeout(openTimer));
  view.addEventListener('click', e => {
    const kd = e.target.closest?.('[data-kd]');
    if (det && kd) {
      const a = kd.dataset.kd;
      if (a === 'back') closeDetail();
      else if (a === 'tab') { det.tab = kd.dataset.v; if (!det.data[det.tab]) loadDetail(det.tab); else render(); }
      else if (a === 'refresh') loadDetail(det.tab);
      else if (a === 'copy') copyText(logLines(det.data.logs?.text, det.q).join('\n'), 'Logs');
      return;
    }
    const row = e.target.closest?.('tr.k8s-row');
    if (!row || det || e.target.closest('button, a, input, .actions-cell')) return;
    const moved = downAt && Math.hypot(e.clientX - downAt[0], e.clientY - downAt[1]) > 4;
    clearTimeout(openTimer);
    if (moved || e.detail > 1 || e.metaKey || e.shiftKey || document.body?.classList?.contains('selecting') || String(window.getSelection?.() || '')) return;
    const name = row.dataset.kname;
    openTimer = setTimeout(() => { if (!det && !String(window.getSelection?.() || '')) openDetail(kind, name); }, 250);
  });
  view.addEventListener('change', e => {
    const a = det && e.target.dataset?.kd;
    if (a === 'container') { det.container = e.target.value; loadDetail('logs'); }
    else if (a === 'previous') { det.previous = e.target.checked; loadDetail('logs'); }
    else if (a === 'wrap') { det.wrap = e.target.checked; render(); }
  });
  // the filter repaints only the lines, so the box keeps focus
  view.addEventListener('input', e => {
    if (!det || e.target.dataset?.kd !== 'q') return;
    det.q = e.target.value;
    const pre = view.querySelector('.k8s-pre');
    if (pre) pre.innerHTML = esc(logLines(det.data.logs?.text, det.q).join('\n'));
  });
  document.addEventListener('keydown', e => {
    // keys.js's test: the page keeps hidden overlays around, an open one has display set
    const modal = [...(document.querySelectorAll?.('.modal-overlay') || [])].some(m => m.style.display && m.style.display !== 'none');
    if (e.key !== 'Escape' || !det || Hunt.tab !== 'containers' || modal || document.querySelector?.('.actions-menu.open, #floatingMenu.open')) return;
    e.preventDefault();
    if (e.target?.dataset?.kd === 'q' && det.q) { // a filled filter clears first, the next Esc goes back
      e.target.value = det.q = '';
      const pre = view.querySelector('.k8s-pre');
      if (pre) pre.innerHTML = esc(logLines(det.data.logs?.text, '').join('\n'));
      return;
    }
    closeDetail(); e.stopImmediatePropagation();
  });

  // `kubectl logs -f` in Hunt's terminal, in the context and namespace on screen
  function k8sLogs(pod) {
    // every container, each line prefixed (sources/k8s.rs logs_args)
    if (page.context) openSession({ kind: 'logs', context: page.context, namespace: page.namespace, pod }, `${pod} · logs`, 'k8s');
  }

  HuntViews.containers = {
    // the headline's "running" (onboarding shows it too); 0 while Docker is unavailable
    running: d => d.available ? d.containers.filter(c => !stopped(c)).length : 0,
    openContext, clusterChanged, context: () => page.context,
    stopK8s, k8sLogs, kMenu, openDetail, closeDetail, detailOpen: () => det,
    leave() { det = null; window.HuntClusters?.leave(); cleanupOpen = false; probed = false; opened = false; ssClose(); },
    setMode(m) { ssClose(); det = null; window.HuntClusters?.leave(); state.mode = m; save(); if (m !== 'k8s') opened = false; render(); },
    k8sMode: () => state.mode === 'k8s',
    refreshK8s, pickContext, comboFilter, setKind, setGroup,
    render, act, prune, toggleCleanup, removeMatching, pick, bulk, stack, openCompose, shell, locate,
    setTab(t) { state.tab = t; save(); render(); },
    setFilter(f) { state.filter[state.tab] = f; save(); render(); },
  };
})();
