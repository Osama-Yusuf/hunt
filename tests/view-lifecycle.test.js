const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { loadDashboardBase } = require('./helpers/dashboard');
const { Session } = require('node:inspector');
const { spawnSync } = require('node:child_process');

const publicDir = path.join(__dirname, '../public');
const read = file => fs.readFileSync(path.join(publicDir, file), 'utf8');
const settle = () => new Promise(resolve => setImmediate(resolve));

// A DOM for the dashboard's mounting paths. Listener registrations count until explicitly
// removed, including on detached nodes. Timers, animation frames and observations count
// independently of the DOM. Network reads always return synthetic fixtures.
function dashboard(through) {
  const listeners = new Map(), observations = new Set(), timers = new Map(), collections = [];
  let nextId = 0;
  const schedule = type => (fn, delay) => { timers.set(++nextId, { type, fn, delay }); return nextId; };
  class Target {
    addEventListener(type, fn, options) {
      if (options?.signal?.aborted) return;
      if (!listeners.has(this)) listeners.set(this, new Map());
      const events = listeners.get(this);
      if (!events.has(type)) events.set(type, new Set());
      events.get(type).add(fn);
      options?.signal?.addEventListener('abort', () => this.removeEventListener(type, fn), { once: true });
    }
    removeEventListener(type, fn) {
      const events = listeners.get(this);
      events?.get(type)?.delete(fn);
      if (!events?.get(type)?.size) events?.delete(type);
      if (!events?.size) listeners.delete(this);
    }
    dispatchEvent(event) {
      for (const fn of listeners.get(this)?.get(event.type) || []) fn.call(this, event);
    }
  }
  class Observer {
    constructor(callback) { this.callback = callback; }
    observe(node) { observations.add(this); (this.targets ||= new Set()).add(node); }
    disconnect() { observations.delete(this); this.targets?.clear(); }
  }
  class Node extends Target {
    constructor(tag) {
      super();
      this.nodeName = tag.toUpperCase();
      this.nodeType = 1;
      this.children = [];
      this.attrs = {};
      this.style = { setProperty() {} };
      const attrName = key => 'data-' + key.replace(/[A-Z]/g, c => '-' + c.toLowerCase());
      this.dataset = new Proxy({}, {
        set: (values, key, value) => { this.attrs[attrName(key)] = values[key] = String(value); return true; },
        deleteProperty: (values, key) => { delete this.attrs[attrName(key)]; return delete values[key]; },
      });
      this.value = this.textContent = this.className = '';
      this.classList = {
        contains: name => this.className.split(/\s+/).includes(name),
        add: (...names) => { this.className = [...new Set([...this.className.split(/\s+/), ...names])].join(' ').trim(); },
        remove: (...names) => { this.className = this.className.split(/\s+/).filter(n => !names.includes(n)).join(' '); },
        toggle: (name, on) => on ? this.classList.add(name) : this.classList.remove(name),
      };
    }
    setAttribute(k, v) {
      this.attrs[k] = String(v);
      if (k === 'class') this.className = v;
      if (k === 'id') this.id = v;
      if (this.nodeName === 'INPUT' && (k === 'value' || k === 'name')) this[k] = v;
      if (k.startsWith('data-')) this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = v;
    }
    getAttribute(k) { return this.attrs[k] ?? null; }
    hasAttribute(k) { return k in this.attrs; }
    removeAttribute(k) {
      delete this.attrs[k];
      if (k.startsWith('data-')) delete this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())];
    }
    get attributes() { return Object.entries(this.attrs).map(([name, value]) => ({ name, value })); }
    focus() { document.activeElement = this; }
    blur() { if (document.activeElement === this) document.activeElement = document.body; }
    setSelectionRange(start, end, direction) { Object.assign(this, { selectionStart: start, selectionEnd: end, selectionDirection: direction }); }
    get hidden() { return this.hasAttribute('hidden'); }
    set hidden(value) { if (value) this.setAttribute('hidden', ''); else this.removeAttribute('hidden'); }
    getElementsByTagName(tag) { return this.querySelectorAll(tag); }
    get childNodes() { return this.children; }
    get childElementCount() { return this.children.length; }
    get firstChild() { return this.children[0]; }
    get firstElementChild() { return this.firstChild; }
    get lastElementChild() { return this.children.at(-1); }
    get lastChild() { return this.lastElementChild; }
    get nextElementSibling() { return this.parentNode?.children[this.parentNode.children.indexOf(this) + 1] || null; }
    get previousElementSibling() { return this.parentNode?.children[this.parentNode.children.indexOf(this) - 1] || null; }
    get parentElement() { return this.parentNode; }
    get isConnected() { return document.contains(this); }
    get tHead() { return this.querySelector('thead'); }
    get tBodies() { return this.querySelectorAll('tbody'); }
    get rows() { return this.children; }
    get cells() { return this.children; }
    insertAdjacentHTML(position, html) {
      const fragment = new Node('fragment');
      fragment.innerHTML = html;
      for (const child of [...fragment.children]) this.appendChild(child);
    }
    appendChild(n) { return this.insertBefore(n, null); }
    append(...nodes) { for (const n of nodes) this.appendChild(n); }
    insertBefore(n, next) {
      n.remove();
      this.children.splice(next ? this.children.indexOf(next) : this.children.length, 0, n);
      n.parentNode = this;
      return n;
    }
    remove() {
      if (this.parentNode) this.parentNode.children.splice(this.parentNode.children.indexOf(this), 1);
      this.parentNode = null;
    }
    replaceChildren(...nodes) { for (const n of [...this.children]) n.remove(); this.append(...nodes); }
    replaceChild(n, old) { this.insertBefore(n, old); old.remove(); }
    contains(n) { return !!n && (n === this || this.contains(n.parentNode)); }
    matches(selector) {
      if (selector === '*') return true;
      const parts = selector.match(/^[\w-]+|[.#][\w-]+|\[[\w-]+(?:="?[\w-]+"?)?\]/g) || [];
      return parts.join('') === selector && parts.every(p => {
        if (p[0] === '#') return this.id === p.slice(1);
        if (p[0] === '.') return this.classList.contains(p.slice(1));
        if (p[0] !== '[') return this.nodeName === p.toUpperCase();
        const [key, value] = p.slice(1, -1).replaceAll('"', '').split('=');
        return this.hasAttribute(key) && (value === undefined || this.getAttribute(key) === value);
      });
    }
    closest(selector) {
      return selector.split(',').some(s => this.matches(s.trim())) ? this : this.parentNode?.closest(selector);
    }
    querySelectorAll(selector) {
      const result = [];
      const descend = (node, parts) => {
        for (const c of node.children) {
          if (c.matches(parts[0])) {
            if (parts.length === 1) result.push(c); else descend(c, parts.slice(1));
          }
          descend(c, parts);
        }
      };
      for (const part of selector.split(',')) descend(this, part.trim().split(/\s+/));
      return result;
    }
    querySelector(s) { return this.querySelectorAll(s)[0] || null; }
    get innerHTML() {
      return this.children.map(child => {
        const attrs = Object.entries(child.attrs).map(([k, v]) => ` ${k}="${v}"`).join('');
        return `<${child.nodeName.toLowerCase()}${attrs}>${child.innerHTML}</${child.nodeName.toLowerCase()}>`;
      }).join('');
    }
    set innerHTML(html) {
      this.replaceChildren();
      const stack = [this.content || this];
      for (const [, end, tag, attrs] of html.matchAll(/<(\/?)([\w-]+)((?:[^<>"']|"[^"]*"|'[^']*')*)>/g)) {
        if (end) { if (stack.at(-1).nodeName === tag.toUpperCase()) stack.pop(); continue; }
        const n = new Node(tag);
        for (const [, key, value] of attrs.matchAll(/([\w:-]+)(?:="([^"]*)")?/g)) n.setAttribute(key, value || '');
        stack.at(-1).appendChild(n);
        if (!attrs.endsWith('/') && !['img','input','link','meta','br','hr','stop'].includes(tag)) stack.push(n);
      }
    }
    scrollIntoView() {}
    get clientWidth() { return 400; }
    getBoundingClientRect() { return { left: 0, top: 0, width: 400, height: 300 }; }
    getContext() { return new Proxy({}, { get: () => () => ({ width: 1, addColorStop() {} }) }); }
  }
  const document = new Node('document');
  document.createElement = tag => {
    const node = new Node(tag);
    if (tag === 'template') node.content = new Node('fragment');
    return node;
  };
  document.innerHTML = read('index.html').replace('{{appearance}}', 'data-theme="dark" data-palette="hunt"').replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, '');
  document.body = document.querySelector('body');
  document.head = document.querySelector('head');
  document.documentElement = document.querySelector('html');
  document.getElementById = id => document.querySelector('#' + id);
  document.hasFocus = () => true;
  const replies = new Map();
  const context = vm.createContext(new Target());
  Object.assign(context, {
    window: context, document, location: { search: '', hash: '' }, URLSearchParams,
    performance, devicePixelRatio: 1, matchMedia: () => ({ matches: false }),
    localStorage: { getItem: () => null, setItem() {} }, scrollX: 0, scrollY: 0, scrollTo(x, y) { context.scrollX = x; context.scrollY = y; },
    getComputedStyle: () => ({ getPropertyValue: () => '' }),
    MutationObserver: Observer, ResizeObserver: Observer, IntersectionObserver: Observer, AbortController, Event, CustomEvent,
    setTimeout: schedule('timeout'), setInterval: schedule('interval'), requestAnimationFrame: schedule('frame'),
    clearTimeout: id => timers.delete(id), clearInterval: id => timers.delete(id),
    cancelAnimationFrame: id => timers.delete(id), queueMicrotask,
    fetch: async url => ({ ok: true, json: async () => replies.get(url) ?? {} }),
    Element: Node,
  });
  const run = js => vm.runInContext(js, context);
  // Capture long-lived collections when the real modules initialize. Render-local maps are
  // intentionally ephemeral and aren't rooted by the test.
  let registering = true;
  for (const [name, Type] of Object.entries({ Map, Set })) {
    context[name] = class extends Type {
      constructor(entries) { super(entries); if (registering) collections.push(this); }
    };
  }
  loadDashboardBase(context);
  for (const file of ['appearance', 'runtime-icons', 'live', 'tooltip', 'menus', 'tabprefs', 'connection', 'terminal', 'view-helpers', 'view-registry', 'views/servers', 'settings', 'dashboard', 'selection', 'rowmenu', ...[
    'home','vitals','sessions','containers','apps','coding','machines','dupes','uninstall','bin','compress','large','storage','jobs',
  ].map(v => 'views/' + v), 'agents', 'shortcuts', 'keys']) {
    vm.runInContext(read('js/' + file + '.js'), context, { filename: file + '.js' });
    if (file === through) break;
  }
  registering = false;
  const counts = () => ({
    listeners: [...listeners.values()].flatMap(events => [...events.values()]).reduce((n, set) => n + set.size, 0),
    observers: observations.size,
    timeouts: [...timers.values()].filter(t => t.type === 'timeout').length,
    intervals: [...timers.values()].filter(t => t.type === 'interval').length,
    frames: [...timers.values()].filter(t => t.type === 'frame').length,
    sizes: collections.map(c => c.size),
  });
  return { context, document, replies, counts, run, timers, observations };
}

test('dashboard functions can run as soon as their owning script loads', async () => {
  const socket = dashboard('connection');
  assert.equal(connectDashboard(socket.context).length, 1);

  const terminal = dashboard('terminal').context;
  terminal.openSession({ mux: 'tmux', id: 'main' }, 'main');
  terminal.attachTmux('main', 'main:0.0');
  terminal.handleTermMessage({ type: 'term-out', gen: 1, data: 'ready' });

  const views = dashboard('view-registry').context;
  views.setInitialTab('servers');
  views.setTab('sessions');
  views.renderActiveView(true);
  views.refreshPortsView();
  views.setViewResult(1, 2);
  views.handleSourceData({ id: 'sessions', data: { count: 2 } });
  assert.equal(views.Hunt.sourceData.sessions.count, 2);

  const { context, document, replies } = dashboard('settings');
  replies.set('/api/sources/home/usageInfo', { bytes: 0, path: '/tmp/usage' });
  await context.openSettings();
  context.showPane('general');
  context.showUpdate({ state: 'ready', latest: '2.0' });
  context.closeSettings();
  assert.equal(document.getElementById('settingsModal').style.display, 'none');
});

test('chip and theme icons retain their exact SVG markup', () => {
  const { context, document, run } = dashboard();
  assert.equal(run('CHIP_ICO.folder'),
    '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>');
  assert.equal(run('CHIP_ICO.branch'),
    '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10a6 6 0 0 1-6 6H8"/></svg>');
  const icon = document.getElementById('themeIcon');
  Object.defineProperty(icon, 'innerHTML', { writable: true });
  context.applyAppearance('system', 'hunt');
  assert.equal(icon.innerHTML,
    '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9z"/></svg>');
  context.applyAppearance('dark', document.documentElement.dataset.palette);
  assert.equal(icon.innerHTML,
    '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/></svg>');
});

test('repeated dashboard tab visits retain DOM, suspend work and release expired views', async () => {
  const { context, document, replies, counts, run } = dashboard();
  const tabs = ['home', 'servers', 'sessions', 'containers', 'apps', 'coding', 'machines', 'storage', 'jobs'];
  const source = context.Hunt.sourceData;
  source.home = { items: [] };
  source.sessions = { muxes: [], sessions: [{ key: 'demo', name: 'demo', mux: 'tmux', agents: [], ports: [] }] };
  source.apps = { apps: [{ pid: '42', name: 'Demo', kind: 'app', processes: [], ports: [], cpu: 1, memMB: 10 }] };
  source.machines = { machines: [{ id: 'demo', name: 'Demo', host: 'demo.invalid', status: 'online', scope: { ports: true }, snap: { ports: [] } }] };
  source.containers = {
    available: true, images: [], volumes: [], buildCache: { size: 0 },
    containers: [{ id: 'demo', name: 'Demo', image: 'demo', state: 'running', size: 10, ports: [] }],
    reclaimable: Object.fromEntries(['containers', 'images', 'volumes', 'build', 'dangling'].map(k => [k, { size: 0, count: 0 }])),
  };
  source.storage = { scan: { at: 1 } };
  source.jobs = { jobs: [{ id: 'j', kind: 'cron', scope: 'user', label: 'demo', program: 'demo', schedule: { cron: '@daily' } }] };
  replies.set('/api/sources/storage/tree', { path: '/', s: 9, kids: [{ n: 'first', s: 4 }, { n: 'second', s: 5 }] });
  replies.set('/api/sources/storage/clean', { items: [] });
  replies.set('/api/sources/storage/freed', { log: [] });
  replies.set('/api/sources/coding/worktrees', { worktrees: [] });
  replies.set('/api/sources/home/top', {
    by: 'cpu', total: { cpu: 1 },
    groups: [{ key: 'demo', kind: 'process', name: 'Demo', pid: '42', cpu: 1, pids: ['42'], procs: [] }],
  });
  run(`allPorts = [{ pid: '42', port: 3000, runtime: 'node', runtimeName: 'Node', command: 'node' }];
       portsLoaded = true; runtimeFilter.value = 'all'; setTab('servers')`);
  const baseline = counts();
  const detached = [], shells = {};
  function checkRetained(index, node) {
    if (detached[index]) assert.ok(node === detached[index].deref(), node.nodeName + ' retained');
    else detached[index] = new WeakRef(node);
  }
  let now = Date.now();
  context.Date = class extends Date { static now() { return now; } };

  for (let cycle = 0; cycle < 6; cycle++) {
    for (const tab of tabs) {
      context.setTab(tab);
      await settle();
      const view = context.HuntViews[tab];
      const root = document.getElementById(tab === 'servers' ? 'tableBody' : tab + 'View');
      assert.ok(root.firstChild, tab + ' rendered');
      if (shells[tab]) assert.ok(root.firstChild === shells[tab].deref(), tab + ' reused its mounted content');
      const ids = document.querySelectorAll('*').map(el => el.id).filter(Boolean);
      assert.deepEqual(ids.filter((id, i) => ids.indexOf(id) !== i), [], 'unique document IDs on ' + tab);
      if (tab === 'home') {
        if (!context.HuntViews.vitals.isOpen) context.HuntViews.vitals.show('cpu');
        await settle();
        assert.ok(counts().timeouts > baseline.timeouts, 'vitals polling started');
        assert.ok(counts().sizes.some((n, i) => n > baseline.sizes[i]), 'sparkline history populated');
        checkRetained(0, document.getElementById('hpanelSlot').firstChild);
      }
      if (tab === 'sessions') {
        assert.ok(counts().sizes.some((n, i) => n > baseline.sizes[i]), 'session index populated');
        context.HuntSelection.set(['demo']);
      }
      if (tab === 'containers') {
        assert.equal(document.getElementById('viewTools').querySelector('.cleanup-btn').getAttribute('aria-expanded'), 'false');
        view.toggleCleanup(true);
      }
      if (tab === 'apps') { view.noIcon('42'); assert.deepEqual([...view.matchingKeys()], ['a:42']); }
      if (tab === 'coding') view.setFilter('worktrees');
      if (tab === 'machines') {
        view.open('demo'); view.tab('ports'); view.toggleProcess(42);
        await settle();
        assert.ok(counts().timeouts > baseline.timeouts, 'port checks started');
      }
      if (tab === 'storage') {
        assert.equal(root.querySelectorAll('.st-row').length, 2);
        assert.equal(counts().observers, 5, 'only the canvas is observed, besides the three nav observers and the one for dialogs');
        assert.ok(counts().intervals > baseline.intervals);
        checkRetained(1, root.querySelector('.bin'));
        checkRetained(2, root.querySelector('#stCanvas'));
        const beforeRefresh = counts();
        document.getElementById('searchInput').value = 'first';
        view.render();
        assert.equal(root.querySelectorAll('.st-row').length, 1);
        assert.deepEqual(counts(), beforeRefresh, 'filtering the map registered no row listeners');
        document.getElementById('searchInput').value = '';
        view.render();
        const tipTarget = root.querySelector('#stModes button');
        tipTarget.setAttribute('title', 'Map actions');
        tipTarget.title = 'Map actions';
        document.dispatchEvent({ type: 'mouseover', target: tipTarget });
        assert.equal(counts().timeouts, beforeRefresh.timeouts + 1, 'tooltip pending');
        const mounted = counts();
        context.HuntBin.drag({ button: 0, clientX: 1, clientY: 1 }, { path: '/demo' });
        assert.equal(counts().listeners, mounted.listeners + 2);
      }
      shells[tab] = new WeakRef(root.firstChild);
      if (tab === 'servers') {
        context.setTab('sessions');
        assert.ok(root.closest('section').hidden && root.firstChild === shells[tab].deref());
      }
      context.setTab('servers');
      await settle();
      if (tab !== 'servers') assert.ok(root.hidden && root.firstChild === shells[tab].deref());
      for (const metric of ['listeners', 'observers', 'timeouts', 'intervals', 'frames']) {
        assert.equal(counts()[metric], baseline[metric], tab + ' suspended ' + metric + ', cycle ' + cycle);
      }
    }
  }
  now += 10 * 60_000;
  context.setTab('sessions');
  assert.equal(document.getElementById('storageView').childElementCount, 0);
  assert.equal(document.getElementById('homeView').childElementCount, 0);
  // A disconnected node can have zero listeners and still be held by a module or tooltip.
  await settle();
  const inspector = new Session();
  inspector.connect();
  try {
    await new Promise((resolve, reject) => inspector.post('HeapProfiler.collectGarbage', e => e ? reject(e) : resolve()));
    assert.equal(detached.filter(ref => ref.deref()).length, 0, 'panel, bin and canvas collectible');
  } finally { inspector.disconnect(); }
  context.setTab('storage');
  await settle(); await settle();
  assert.ok(document.querySelector('#storageView .st-row[data-path]'), 'a released Storage reloads its tree');
});

test('a closed gallery is collectible while its feature still holds the handle', async () => {
  const { context, document, run, timers } = dashboard();
  run(read('js/gallery.js'));
  // unlike a browser, this DOM holds every node that has a listener or had the focus
  context.Element.prototype.addEventListener = context.Element.prototype.focus = () => {};
  const item = id => ({ id, name: id, blurb: '', category: 'c' });
  const [shop, el] = (() => {
    const shop = context.HuntGallery.open({ title: 'T', items: [item('a')], categories: [{ id: 'c', name: 'C', blurb: '', icon: '' }] });
    shop.update({ items: [item('b')] });
    const ov = document.querySelector('.gal-ov');
    assert.ok(ov.querySelector('[data-item="b"]'));
    context.HuntGallery.close();
    shop.update({ items: [] }); shop.close(); // both do nothing now
    for (const { type, fn } of timers.values()) if (type === 'timeout') fn(); // the leaving animation ends
    timers.clear();
    assert.ok(!document.querySelector('.gal-ov') && ov.querySelector('[data-item="b"]'));
    return [shop, new WeakRef(ov)];
  })();
  await settle();
  const inspector = new Session();
  inspector.connect();
  try { await new Promise((resolve, reject) => inspector.post('HeapProfiler.collectGarbage', e => e ? reject(e) : resolve())); }
  finally { inspector.disconnect(); }
  assert.ok(!el.deref(), 'still held');
  assert.ok(shop);
});

test('Storage releases Duplicates and Uninstall fully', () => {
  const { context } = dashboard();
  const calls = [];
  for (const name of ['HuntDupes', 'HuntUninstall']) {
    const unmount = context[name].unmount;
    context[name].unmount = keep => { calls.push([name, !!keep]); return unmount(keep); };
  }
  context.HuntViews.storage.release();
  assert.deepEqual(calls, [['HuntDupes', false], ['HuntUninstall', false]]);
});

test('Vitals menu ids follow the group, not its row position', async () => {
  const { context, document, replies } = dashboard();
  const sample = (a, b) => replies.set('/api/sources/home/top', { by: 'cpu', groups: [
    { key: 'a', kind: 'process', name: 'A', cpu: a, procs: [], count: 1, pids: ['1'] },
    { key: 'b', kind: 'process', name: 'B', cpu: b, procs: [], count: 1, pids: ['2'] },
  ].sort((x, y) => y.cpu - x.cpu) });
  context.Hunt.sourceData.home = { items: [] };
  context.setTab('home');
  sample(8, 2);
  context.HuntViews.vitals.show('cpu');
  await settle();
  const menuOf = key => document.querySelector(`.tp-row[data-key="${key}"]`).querySelector('.actions-menu').id;
  const before = menuOf('a');
  sample(2, 8);
  document.dispatchEvent({ type: 'visibilitychange' });
  await settle();
  assert.equal(menuOf('a'), before);
});

test('an idle dashboard still releases tabs hidden past the limit', () => {
  const { context, document, timers } = dashboard();
  let now = Date.now();
  context.Date = class extends Date { static now() { return now; } };
  context.setTab('sessions');
  context.setTab('home');
  now += 11 * 60_000;
  for (const t of [...timers.values()].filter(t => t.type === 'interval')) t.fn();
  assert.equal(document.getElementById('sessionsView').childElementCount, 0);
});

test('Storage Apps shares an in-flight scan across pane visits', async () => {
  const { context, document, replies, counts } = dashboard();
  context.Hunt.sourceData.storage = { demo: false };
  replies.set('/api/sources/storage/freed', { log: [] });
  const root = document.getElementById('storageView');
  const pane = name => root.dispatchEvent({ type: 'click', target: root.querySelector(`[data-v="${name}"]`) });
  replies.set('/api/sources/storage/fdaNow', { fda: true });
  const app = id => ({ id, name: id, size: 100, left: [] });
  const fetch = context.fetch;
  let scans = 0;
  context.fetch = (...args) => { if (args[0] === '/api/sources/storage/apps') scans++; return fetch(...args); };
  const baseline = counts();
  for (let visit = 0; visit < 3; visit++) {
    context.setTab('storage');
    pane('map');
    const mounted = counts();
    let finish;
    replies.set('/api/sources/storage/apps', new Promise(resolve => { finish = resolve; }));
    pane('apps');
    context.HuntUninstall.reload();
    await settle();
    pane('map');
    assert.equal(counts().listeners, mounted.listeners);
    pane('apps');
    assert.equal(scans, visit + 1);
    assert.ok(root.querySelector('.un-loading'));
    finish({ apps: [app('result-' + visit), { ...app('self'), bid: 'com.hunt.desktop' }], sandbox: true });
    await settle();
    assert.ok(root.querySelector(`.un-row[data-id="result-${visit}"]`));
    assert.equal(root.querySelector('.un-row[data-id="self"]'), null);
    replies.set('/api/sources/storage/dupes', { at: 1, running: false, groups: [
      { id: 'pair', size: 1, files: [{ path: '/demo/a' }, { path: '/demo/b' }] },
    ] });
    pane('dupes');
    await settle();
    assert.ok(counts().sizes.some((n, i) => n > mounted.sizes[i]), 'default duplicate picks populated');
    pane('map');
    assert.deepEqual(counts().sizes, mounted.sizes, 'default paths released');
    replies.set('/api/sources/storage/dupes', { running: true });
    pane('dupes');
    await settle();
    assert.equal(counts().timeouts, mounted.timeouts + 1, 'duplicate scan polling');
    context.setTab('servers');
    await settle();
    assert.deepEqual(counts(), baseline);
  }
});

test('Storage Apps caches a scan completed while unmounted up to the item cap', async () => {
  for (const leftovers of [1023, 1024]) {
    const { context, document } = dashboard();
    const host = document.createElement('div');
    const pane = context.HuntUninstall;
    let finish, scans = 0;
    context.sourceAction = (_, action) => {
      if (action === 'fdaNow') return { fda: true };
      assert.equal(action, 'apps');
      scans++;
      return new Promise(resolve => { finish = resolve; });
    };
    pane.show(host);
    pane.unmount();
    finish({ apps: [{ id: 'demo', name: 'Demo', size: 1, left: Array(leftovers).fill({}) }], sandbox: true });
    await settle();
    assert.equal(host.childElementCount, 0);
    pane.show(host);
    assert.equal(scans, leftovers === 1023 ? 1 : 2);
    assert.ok(host.querySelector(leftovers === 1023 ? '.un-row[data-id="demo"]' : '.un-loading'));
  }
});

test('a late worktree listing cannot replace the next visit’s results', async () => {
  const { context, document, replies } = dashboard();
  const endpoint = '/api/sources/coding/worktrees';
  let finish;
  replies.set(endpoint, new Promise(resolve => { finish = resolve; }));
  context.setTab('coding');
  context.HuntViews.coding.setFilter('worktrees');
  await settle();
  context.setTab('home');
  const tree = name => ({ path: '/demo/' + name, repo: '/demo', state: 'merged', branch: name });
  replies.set(endpoint, { worktrees: [tree('new')] });
  context.setTab('coding');
  await settle();
  finish({ worktrees: [tree('old')] });
  await settle();
  const paths = document.getElementById('codingView').querySelectorAll('[data-path]').map(n => n.dataset.path);
  assert.deepEqual(paths, ['/demo/new']);
});

test('agent notifications retain current runs as old runs disappear from snapshots', () => {
  const { context, document, counts } = dashboard();
  const announcements = [];
  context.notify = title => announcements.push(title);
  context.setTab('home');
  const start = counts().sizes;
  const push = (id, state) => context.handleSourceData({ id: 'agents', data: {
    agents: [], runs: id ? [{ id, state, label: 'Demo', request: 'Example' }] : [],
  } });
  for (let i = 1; i <= 64; i++) {
    const id = i.toString(16).padStart(8, '0');
    push(id, 'running');
    push(id, 'done');
    push(id, 'done');
    assert.equal(document.querySelectorAll('.ad-pill.unseen').length, 1);
  }
  assert.equal(announcements.length, 64);
  push('0000abcd', 'running');
  for (let i = 0; i < 3; i++) push(null);
  assert.deepEqual(counts().sizes, start);
  push('0000abcd', 'done');
  assert.equal(announcements.length, 64);
  assert.equal(document.querySelectorAll('.ad-pill.unseen').length, 0);
});

test('moving an alert window updates its age while reusing its card markup', () => {
  const { context, document, run } = dashboard();
  const live = run('Live'), markup = live.markup;
  let cards = 0;
  live.markup = (node, html) => {
    if (html.includes('class="hcard sev-critical"')) cards++;
    return markup(node, html);
  };
  context.setTab('home');
  const subject = { kind: 'server', pid: '42', name: 'demo' };
  function push(minutes, name) {
    context.handleSourceData({ id: 'home', data: { items: [{
      id: 'mem:42', type: 'mem', severity: 'critical', subject: { ...subject, name },
      since: Date.now() - minutes * 60000, value: 2048, rate: 16, from: 1024,
    }] } });
  }
  for (let i = 1; i <= 32; i++) push(i, 'demo');
  assert.equal(cards, 1);
  assert.equal(document.querySelector('.hcard-kicker em').textContent, 'climbing for 32m');
  push(33, 'renamed');
  assert.equal(cards, 2);
  const finish = since => context.handleSourceData({ id: 'home', data: { items: [{
    id: 'done:42', type: 'finished', severity: 'done', subject, since,
  }] } });
  const start = Date.now();
  finish(start);
  const label = document.querySelector('.hdone time').getAttribute('title');
  finish(start + 60000);
  assert.notEqual(document.querySelector('.hdone time').getAttribute('title'), label);
});

test('Apps updates its stat values without reparsing markup between metric samples', () => {
  const { context, document } = dashboard();
  context.setTab('apps');
  const push = memMB => context.handleSourceData({ id: 'apps', data: { apps: [
    { pid: '1', name: 'Demo', kind: 'app', processes: [], ports: [], cpu: 1, memMB },
  ] } });
  push(1);
  const create = document.createElement;
  let templates = 0;
  document.createElement = tag => { if (tag === 'template') templates++; return create(tag); };
  for (let i = 2; i <= 32; i++) push(i);
  assert.equal(templates, 0);
  assert.deepEqual(document.getElementById('viewStats').querySelectorAll('.stat-value').map(n => n.textContent),
    ['1', '0', '32 MB']);
});

test('Home reconciles populated and disappearing sections and reuses capped crash dots', () => {
  const { context, document, run } = dashboard();
  context.setTab('home');
  const live = run('Live'), reconcile = live.reconcile;
  let lists = 0;
  live.reconcile = (...args) => { lists++; return reconcile(...args); };
  const push = value => context.handleSourceData({ id: 'home', data: { items: value ? [{
    id: 'crash:demo', severity: 'critical', type: 'crash', value,
    subject: { kind: 'container', id: 'demo', name: 'Example', image: 'example' },
  }] : [] } });
  push(12);
  const dots = document.querySelector('.hcard .hdots');
  const setHTML = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(dots), 'html').set;
  let dotUpdates = 0;
  Object.defineProperty(dots, 'html', { set(html) { dotUpdates++; setHTML.call(this, html); } });
  push(17);
  assert.equal(dotUpdates, 0);
  assert.equal(dots.childElementCount, 12);
  assert.equal(document.querySelector('.hval span').textContent, '17');
  push(2);
  assert.equal(dotUpdates, 1);
  assert.equal(dots.childElementCount, 2);
  push(0);
  push(0);
  assert.equal(lists, 4);
  assert.equal(document.querySelector('.hdots'), null);
});

test('spark updates match fresh geometry and remount after missing samples', () => {
  const { context, document } = dashboard();
  for (const limit of [0, 200]) {
    const slot = document.createElement('span');
    const options = { color: 'red', limit };
    context.updateSpark(slot, [0, 40], options);
    const svg = slot.firstElementChild;
    context.updateSpark(slot, [50, 300], options);
    assert.equal(slot.firstElementChild, svg);
    const fresh = document.createElement('span');
    context.updateSpark(fresh, [50, 300], options);
    assert.deepEqual(svg.children.map(n => n.attrs), fresh.firstElementChild.children.map(n => n.attrs));
    context.updateSpark(slot, [], options);
    assert.equal(slot.children.length, 0);
    context.updateSpark(slot, [50, 300], options);
    assert.deepEqual(slot.firstElementChild.children.map(n => n.attrs), svg.children.map(n => n.attrs));
  }
});

test('export refresh skips unchanged toolbar writes and updates a hovered title', () => {
  const { context, document, run } = dashboard();
  context.setTab('home');
  const button = document.getElementById('exportBtn');
  const wrapper = button.closest('.export-wrapper'), menu = document.getElementById('exportMenu');
  button.setAttribute('data-tip', button.getAttribute('title'));
  button.removeAttribute('title');
  const writes = [];
  function track(object, key) {
    let value = object[key];
    Object.defineProperty(object, key, { get: () => value, set(v) { writes.push(key); value = v; } });
  }
  track(button, 'disabled');
  track(wrapper.style, 'display');
  const set = button.setAttribute.bind(button), remove = menu.classList.remove;
  button.setAttribute = (k, v) => { writes.push(k); set(k, v); };
  menu.classList.remove = k => { writes.push(k); remove(k); };
  context.refreshExport();
  assert.deepEqual(writes, []);
  context.HuntViews.home.exportRows = () => 2;
  context.refreshExport();
  assert.equal(button.getAttribute('data-tip'), 'Copy 2 rows from this tab');
  assert.equal(button.hasAttribute('title'), false);
  menu.classList.add('open');
  run('updateExportVisibility(false)');
  context.refreshExport();
  assert.deepEqual(writes, ['disabled', 'data-tip', 'display', 'disabled', 'data-tip', 'open']);
});

test('Home persists limit notifications on change, retries failed saves and removes expired entries', () => {
  const { context, document, run } = dashboard();
  const writes = [], notices = [];
  context.notify = title => notices.push(title);
  run('currentSettings.notifications = true');
  let now = Date.now();
  context.Date = class extends Date { static now() { return now; } };
  context.localStorage.setItem = (key, value) => {
    assert.equal(key, 'hunt:limit-told');
    writes.push(JSON.parse(value));
    if (writes.length === 1) throw Error('storage unavailable');
  };
  const trigger = items => {
    context.Hunt.sourceData.home = { items };
    document.dispatchEvent({ type: 'hunt:source', detail: 'home' });
  };
  const limit = { id: 'limit:demo', type: 'limit', severity: 'limit', label: 'Weekly', tool: 'Demo', used: 90, resetsAt: now + 10000 };
  trigger([]);
  trigger([limit]);
  trigger([limit]);
  trigger([limit]);
  now += 10001;
  trigger([]);
  trigger([]);
  assert.equal(notices.length, 1);
  assert.deepEqual(writes, [{ 'limit:demo': limit.resetsAt }, { 'limit:demo': limit.resetsAt }, {}]);
});

test('Home updates the hero count in place across alert and clear states', () => {
  const { context, document } = dashboard();
  context.setTab('home');
  const push = count => context.handleSourceData({ id: 'home', data: { items: Array.from({ length: count }, (_, id) => ({
    id: 'waiting:' + id, severity: 'needs-you', type: 'needs-you', since: Date.now(),
    subject: { kind: 'agent', pid: String(id), name: 'Example', agent: 'Demo' },
  })) } });
  push(0);
  const orb = document.querySelector('.horb');
  assert.equal(orb.firstElementChild.nodeName, 'SVG');
  push(1);
  const counter = orb.firstElementChild;
  // A markup update would parse another template even if the span survived morphing.
  const setHTML = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(orb), 'html').set;
  let orbMarkup = 0;
  Object.defineProperty(orb, 'html', { set(html) { orbMarkup++; setHTML.call(this, html); } });
  push(2);
  assert.equal(orbMarkup, 0);
  assert.equal(orb.firstElementChild, counter);
  assert.equal(counter.textContent, '2');
  push(0);
  assert.equal(orb.firstElementChild.nodeName, 'SVG');
  push(3);
  assert.equal(orb.firstElementChild.textContent, '3');
});

test('The alert orb breathes without repainting the page', () => {
  const css = read('css/dashboard.css');
  const names = [...css.matchAll(/\.horb[^{}]*\{[^}]*?animation: (\w+)/g)].map(m => m[1]);
  assert.ok(names.length);
  for (const name of names) {
    const frames = css.match(new RegExp(`@keyframes ${name} \\{((?:[^{}]*\\{[^}]*\\})+)`))[1];
    const moved = [...frames.matchAll(/([\w-]+):/g)].map(m => m[1]);
    assert.deepEqual(moved.filter(p => p !== 'transform' && p !== 'opacity'), [], name);
  }
});

function openMachine(context, fields) {
  const machine = { id: 'demo', name: 'Demo', host: 'demo.invalid', status: 'online', ...fields };
  context.Hunt.sourceData.machines = { machines: [machine] };
  context.setTab('machines');
  context.HuntViews.machines.open(machine.id);
  return context.HuntViews.machines;
}

test('Machine Overview clears the Ports table when its container becomes a live slot', () => {
  const { context, document } = dashboard();
  const view = openMachine(context, { scope: { ports: true }, snap: { ports: [{ port: 3000, proto: 'tcp' }] } });
  view.tab('ports');
  assert.ok(document.querySelector('#machinesView .scroll table'));
  view.tab('overview');
  const slot = document.getElementById('machinePanelSlot');
  assert.equal(slot.childElementCount, 0);
  const panel = document.createElement('section');
  slot.append(panel);
  context.Hunt.sourceData.machines.machines[0].name = 'Renamed';
  view.render();
  assert.equal(document.getElementById('machinePanelSlot').firstChild, panel);
});

test('expanding a hovered vitals group keeps the displayed order after a rank change', async () => {
  const { context, document } = dashboard();
  const processes = [{ name: 'first', pid: 1, cpu: 8, mem: 0 }, { name: 'second', pid: 2, cpu: 2, mem: 0 }];
  const view = openMachine(context, { snap: { processes } });
  view.metric('cpu');
  await settle();
  const panel = document.querySelector('#machinePanelSlot .hpanel');
  const rows = () => panel.querySelectorAll('.tp-row').map(row => row.dataset.key);
  assert.deepEqual(rows(), ['p:first', 'p:second']);
  processes[1].cpu = 12;
  context.Hunt.sourceData.machines.machines[0].lastSeen = 2;
  view.render();
  await settle();
  const displayed = rows();
  panel.dispatchEvent({ type: 'pointerenter' });
  view.panel.toggle(displayed[0]);
  assert.deepEqual(rows(), displayed);
  assert.ok(panel.querySelector('.tp-row').nextElementSibling.classList.contains('tp-procs'));
});

test('Machine Settings restores a rejected SSH target without reparsing the shell', async () => {
  const { context, document, run } = dashboard();
  const view = openMachine(context, { ssh: 'saved' });
  view.tab('settings');
  await settle(); // the SSH reachability check lands first
  const input = document.querySelector('input[placeholder="Automatic"]');
  input.value = 'rejected';
  context.fetch = async () => ({ ok: false, json: async () => ({ error: 'Invalid target' }) });
  const create = document.createElement;
  document.createElement = tag => {
    assert.notEqual(tag, 'template', 'unchanged shell was reparsed');
    return create(tag);
  };
  await run('(function () { return ' + input.getAttribute('onchange') + ' })').call(input);
  assert.equal(input.value, 'saved');
});

test('a Storage row too small for a ring still drags to the bin after switching from boxes', async () => {
  const { context, document, replies } = dashboard();
  context.Hunt.sourceData.storage = { scan: { at: 1 } };
  replies.set('/api/sources/storage/freed', { log: [] });
  replies.set('/api/sources/storage/tree', { path: '/', s: 10000, kids: [{ n: 'large', s: 9999 }, { n: 'tiny', s: 1 }] });
  context.setTab('storage');
  const root = document.getElementById('storageView');
  const mode = v => root.dispatchEvent({ type: 'click', target: root.querySelector(`#stModes [data-v="${v}"]`) });
  mode('tree');
  await settle();
  mode('sun');
  const list = root.querySelector('#stList');
  const target = list.querySelector('[data-i="1"] .st-row-name');
  assert.ok(target);
  let dragged;
  context.HuntBin.drag = (_, item) => { dragged = item; };
  list.dispatchEvent({ type: 'mousedown', target, button: 0, preventDefault() {} });
  assert.deepEqual([dragged?.path, dragged?.name, dragged?.size], ['/tiny', 'tiny', 1]);
});

test('Demo Storage shows a static preview and clicking Scan sends no scan or toast', async () => {
  const { context, document } = dashboard();
  const { storage } = JSON.parse(fs.readFileSync(path.join(__dirname, '../src-tauri/src/demo.json'), 'utf8'));
  const calls = [];
  context.sourceAction = async (_, action) => { calls.push(action); return null; };
  context.showToast = message => calls.push(message);
  context.setTab('storage');
  context.handleSourceData({ id: 'storage', data: storage });
  await settle();
  assert.ok(storage.scan.at > 0); // a seeded scan: map and Clean list show, nothing rescans
  const line = document.getElementById('stScan');
  const scan = line.querySelector('[data-act="scan"]');
  assert.ok(scan.hasAttribute('disabled'));
  assert.match(line.firstChild._parentHTML, /Static preview/);
  // the seeded map and Clean list load on their own; no freed log, no toast
  assert.deepEqual(calls, ['tree', 'clean']);
  document.getElementById('storageView').dispatchEvent({ type: 'click', target: scan });
  await settle();
  assert.deepEqual(calls, ['tree', 'clean']);
});

test('Hidden storage expands from the map and legend, and thinning requires confirmation', async () => {
  const { context, document, replies } = dashboard();
  const { storage, storageTree } = JSON.parse(fs.readFileSync(path.join(__dirname, '../src-tauri/src/demo.json'), 'utf8'));
  const hidden = storage.hidden;
  assert.equal(hidden.total, storage.disk.data - storage.scan.scanned);
  // the demo has Full Disk Access; this one doesn't, and skipped 8 home folders
  storage.fda = false;
  hidden.other -= 5.1e9;
  hidden.folders.home = { count: 8, measured: 2, measuredBytes: 5.1e9, bytes: 5.1e9, paths: [] };
  const folderBytes = Object.values(hidden.folders).reduce((sum, group) => sum + group.bytes, 0);
  assert.equal(hidden.other + hidden.snapshots.bytes + folderBytes, hidden.total);
  storage.demo = false;
  storage.scan.at = 1;
  hidden.folders.home.paths = ['/Users/me/<private>'];
  context.Hunt.sourceData.storage = storage;
  replies.set('/api/sources/storage/tree', storageTree);
  replies.set('/api/sources/storage/freed', { log: [] });
  context.setTab('storage');
  await settle();
  const root = document.getElementById('storageView'), details = root.querySelector('#stHiddenDetails');
  const click = selector => root.dispatchEvent({ type: 'click', target: root.querySelector(selector) });
  let html, confirms = 0, approved = false;
  const actions = [];
  const render = Object.getOwnPropertyDescriptor(context.Element.prototype, 'html').set;
  Object.defineProperty(details, 'html', { set(value) { html = value; render.call(this, value); } });
  details.focus = details.scrollIntoView = () => {};
  root.querySelector('#stLegend [data-act="hidden"]').focus = () => {};
  context.confirmDialog = async () => { confirms++; return approved; };
  context.sourceAction = async (_, action, payload) => { actions.push([action, payload]); return action === 'freed' ? { log: [] } : {}; };
  context.showToast = () => {};
  assert.equal(details.hidden, true);
  click('#stLegend [data-act="hidden"]');
  assert.equal(details.hidden, false);
  assert.match(html, /&lt;private&gt;/);
  assert.match(html, /8 skipped folders/);
  assert.match(html, /Unmeasured/);
  assert.match(html, /2 of 3/);
  assert.match(html, /9.6 GB/);
  assert.match(html, /25.3 GB/);
  assert.match(html, /Earlier scans measured 2 of 8/);
  assert.match(html, /Purgeable space<\/div>.*about 19.0 GB/);
  assert.match(html, /Preboot<\/div>.*13.0 GB/);
  assert.match(html, /Swap files<\/div><div class="st-row-sub">[^<]*1.2 GB in use of 1.5 GB allocated[^<]*<\/div><\/div><b class="st-row-size">1.5 GB<\/b>.*Sleep image.*500 MB/);
  assert.doesNotMatch(html, /Reserved swap|Other swap/);
  click('#stHiddenDetails [data-act="fda"]');
  click('#stHiddenDetails [data-act="thinSnapshots"]');
  await settle();
  assert.equal(confirms, 1);
  assert.deepEqual(actions.map(a => a[0]), ['fda']);
  approved = true;
  click('#stHiddenDetails [data-act="thinSnapshots"]');
  await settle();
  assert.equal(confirms, 2);
  assert.equal(actions[1][0], 'thinSnapshots');
  assert.equal(actions[1][1].confirmed, true);
  assert.equal(actions[1][1].bytes, 1e9);
  assert.equal(actions[2][0], 'freed');
  click('#stHiddenDetails .modal-close');
  assert.equal(details.hidden, true);
  click('#stList [data-act="hidden"]');
  assert.equal(details.hidden, false);
  click('#stList [data-act="hidden"]');
  assert.equal(details.hidden, true);
  // The fixture's hidden slice follows Users and Applications on the first ring.
  const angle = 2 * Math.PI * (247 + 46 + 20) / 392;
  root.querySelector('#stCanvas').dispatchEvent({ type: 'click', clientX: 200 + 80 * Math.sin(angle), clientY: 200 - 80 * Math.cos(angle) });
  assert.equal(details.hidden, false);
  hidden.total = hidden.snapshots.bytes = 9e9;
  hidden.folders.home.bytes = hidden.other = 0;
  context.HuntViews.storage.render();
  assert.match(html, /9.0 GB attributed to hidden space/);
  assert.match(html, /about 9.6 GB/);
  assert.match(html, /0 B attributed to hidden space/);
  assert.match(html, /about 5.1 GB/);
  // rows with a count or an action stay even when they measured 0 bytes
  const [snapsBefore, homeBefore, fdaBefore] = [hidden.snapshots, hidden.folders.home, storage.fda];
  hidden.snapshots = { count: 2, measured: 2, measuredBytes: 0, bytes: 0 };
  hidden.folders.home = { count: 3, measured: 1, measuredBytes: 0, bytes: 0, paths: [] };
  storage.fda = false;
  context.HuntViews.storage.render();
  assert.ok(details.querySelector('[data-act="thinSnapshots"]'));
  assert.ok(details.querySelector('[data-act="fda"]'));
  Object.assign(hidden, { snapshots: snapsBefore }); hidden.folders.home = homeBefore; storage.fda = fdaBefore;
  // an empty breakdown leaves macOS and Swap plain
  const partsBefore = storage.parts;
  storage.parts = { macos: [], swap: { total: 0, used: 0, sleepimage: 0 } };
  context.HuntViews.storage.render();
  assert.equal(root.querySelectorAll('#stLegend [data-act="hidden"]').length, 1);
  // the first volume read still running: macOS opens on a Measuring row
  storage.parts = { macos: null, swap: { total: 0, used: 0, sleepimage: 0 }, pending: true };
  context.HuntViews.storage.render();
  assert.ok(root.querySelector('#stLegend [data-sec="system"]'));
  assert.ok(details.querySelector('#stPartSystem'));
  assert.match(html, /Measuring…/);
  const fig = root.querySelector('#stLegend [data-sec="system"] b');
  assert.equal(fig.getAttribute('title'), 'Measuring…');
  assert.equal(root.querySelector('#stLegend [data-sec="swap"]'), null, 'pending alone opens only macOS');
  // the read failed: no macOS section
  storage.parts = { macos: [], swap: { total: 1, used: 1, sleepimage: 0 }, pending: false };
  context.HuntViews.storage.render();
  assert.equal(details.querySelector('#stPartSystem'), null);
  assert.doesNotMatch(html, /Measuring…/);
  assert.equal(root.querySelector('#stLegend [data-sec="system"]'), null, 'no volumes: macOS is not a disclosure');
  assert.ok(root.querySelector('#stLegend [data-sec="swap"]'));
  storage.parts = partsBefore;
  context.HuntViews.storage.render();
  assert.equal(root.querySelectorAll('#stLegend [data-act="hidden"]').length, 3);
  storage.demo = true;
  context.HuntViews.storage.render();
  assert.equal(details.querySelector('[data-act="thinSnapshots"]'), null);
  storage.demo = false;
  hidden.folders = null;
  hidden.snapshots = { count: null, bytes: 0, measured: 0 };
  hidden.other = hidden.total;
  context.HuntViews.storage.render();
  assert.match(html, /Scan again to list skipped folders/);
  assert.match(html, /snapshot list was unavailable/);
  assert.equal(details.querySelector('[data-act="thinSnapshots"]'), null);
});

test('A remote trash refreshes the root and hidden slice at the same scan timestamp', async () => {
  const { context, document, replies } = dashboard();
  const disk = { data: 100e9, total: 120e9, free: 20e9, system: 0, swap: 0 };
  const push = scanned => context.handleSourceData({ id: 'storage', data: {
    disk, scan: { at: 1, scanned }, hidden: { total: disk.data - scanned },
  } });
  const endpoint = '/api/sources/storage/tree';
  const kept = { n: 'kept', s: 60e9 };
  replies.set(endpoint, { path: '/', s: 80e9, kids: [kept, { n: 'trashed', s: 20e9 }] });
  replies.set('/api/sources/storage/freed', { log: [] });
  context.setTab('storage');
  push(80e9);
  await settle();
  const list = document.getElementById('stList');
  const paths = () => list.querySelectorAll('.st-row').map(row => row.dataset.path).filter(Boolean);
  assert.deepEqual(paths(), ['/kept', '/trashed']);
  const renderList = Object.getOwnPropertyDescriptor(context.Element.prototype, 'html').set;
  const renders = [];
  Object.defineProperty(list, 'html', { set(html) { renders.push(html); renderList.call(this, html); } });
  replies.set(endpoint, { path: '/', s: 60e9, kids: [kept] });
  push(60e9);
  await settle();
  assert.deepEqual(paths(), ['/kept']);
  for (const html of renders) assert.match(html, /Macintosh HD<\/span><b>100 GB/);
  assert.match(renders.at(-1), /class="st-row-size">40.0 GB/);
  assert.match(document.getElementById('stLegend').firstChild._parentHTML, /Hidden by macOS<b>40.0 GB/);
});

test('Local snapshots with zero hidden bytes have a disclosure without a slice', () => {
  const { context, document } = dashboard();
  const { storage } = JSON.parse(fs.readFileSync(path.join(__dirname, '../src-tauri/src/demo.json'), 'utf8'));
  storage.demo = false;
  storage.scan.at = 0; // no map to load
  storage.scan.scanned = storage.disk.data;
  storage.hidden = { total: 0, snapshots: { count: 1, measured: 0, measuredBytes: 0, bytes: 0 }, other: 0 };
  context.sourceAction = async () => ({ log: [] });
  context.Hunt.sourceData.storage = storage;
  context.setTab('storage');
  assert.equal(document.querySelector('#stGauge [data-act="hidden"]'), null);
  const details = document.getElementById('stHiddenDetails');
  details.focus = details.scrollIntoView = () => {};
  const disclosure = document.querySelector('#stLegend [data-act="hidden"]');
  assert.ok(disclosure);
  document.getElementById('storageView').dispatchEvent({ type: 'click', target: disclosure });
  assert.equal(details.hidden, false);
  assert.ok(details.querySelector('[data-act="thinSnapshots"]'));
});

test('Storage floating menu runs all four actions on the originating path', async () => {
  const { context, document, replies } = dashboard();
  context.Hunt.sourceData.storage = { scan: { at: 1 } };
  replies.set('/api/sources/storage/freed', { log: [] });
  replies.set('/api/sources/storage/clean', { items: [] });
  replies.set('/api/sources/storage/tree', { path: '/', s: 10, kids: [{ n: 'folder', s: 10, d: true }] });
  context.setTab('storage');
  await settle();
  const row = document.querySelector('.st-row');
  const actions = [];
  context.HuntBin.add = item => actions.push(['bin', item.path, item.name, item.size]);
  context.sourceAction = (_, act, { path }) => { actions.push([act, path]); };
  context.copyText = path => actions.push(['copy', path]);
  const source = row.querySelector('.actions-menu'), menu = document.getElementById('floatingMenu');
  for (const act of ['bin', 'reveal', 'copy', 'open']) {
    context.toggleActionsMenu(source.id.slice(5), row.querySelector('.actions-trigger'));
    const target = menu.querySelector(`[data-st-action="${act}"], [data-act="${act}"]`);
    assert.ok(target);
    menu.dispatchEvent({ type: 'click', target });
    context.closeAllMenus();
  }
  assert.deepEqual(actions, [['bin', '/folder', 'folder', 10], ['reveal', '/folder'], ['copy', '/folder'], ['tree', '/folder']]);
});

test('Vitals ranks process rows on new samples and holds them under the pointer', async () => {
  const { context, document, replies } = dashboard();
  const sample = (a, b) => {
    const procs = [{ pid: '1', name: 'first', cpu: a }, { pid: '2', name: 'second', cpu: b }].sort((x, y) => y.cpu - x.cpu);
    replies.set('/api/sources/home/top', { by: 'cpu', groups: [
      { key: 'demo', kind: 'process', name: 'Demo', cpu: a + b, procs, count: 2, pids: ['1', '2'] },
    ] });
  };
  context.Hunt.sourceData.home = { items: [] };
  context.setTab('home');
  sample(8, 2);
  context.HuntViews.vitals.show('cpu');
  await settle();
  context.HuntViews.vitals.toggle('demo');
  const panel = document.querySelector('.hpanel');
  const rows = () => panel.querySelectorAll('.tp-proc');
  const first = rows()[0];
  assert.deepEqual(rows().map(n => n._liveKey), ['1', '2']);
  sample(2, 8);
  panel.dispatchEvent({ type: 'pointerenter' });
  document.dispatchEvent({ type: 'visibilitychange' });
  await settle();
  assert.deepEqual(rows().map(n => n._liveKey), ['1', '2']);
  panel.dispatchEvent({ type: 'pointerleave' });
  document.dispatchEvent({ type: 'visibilitychange' });
  await settle();
  assert.deepEqual(rows().map(n => n._liveKey), ['2', '1']);
  assert.ok(rows()[1] === first);
});

for (const metric of ['cpu', 'memMB']) {
  test(`Ports follows ${metric} rank changes and holds hovered rows`, () => {
    const { context, document, run } = dashboard();
    const body = document.getElementById('tableBody');
    let hover = false;
    const matches = body.matches.bind(body);
    body.matches = selector => selector === ':hover' ? hover : matches(selector);
    run(`sortColumn = '${metric}'; sortDirection = 'desc'; runtimeFilter.value = 'all'`);
    const push = (a, b) => context.handlePortsData({ ports: [a, b].map((v, i) => ({
      pid: String(i + 1), port: 3000 + i, runtime: 'node', runtimeName: 'Node', command: 'node', [metric]: v,
    })) });
    push(8, 2);
    const first = body.firstChild;
    hover = true;
    push(2, 8);
    assert.equal(body.firstChild.dataset.key, '1:3000');
    hover = false;
    push(1, 9);
    assert.equal(body.firstChild.dataset.key, '2:3001');
    assert.ok(body.lastChild === first);
  });
}

const appFixture = pid => ({ pid, name: 'App ' + pid, kind: 'app', processes: [], ports: [], cpu: 1, memMB: 1 });

test('Apps keeps a manual selection hidden by search until the app exits', () => {
  const { context, document } = dashboard();
  const apps = [appFixture('1'), appFixture('2')];
  const push = apps => context.handleSourceData({ id: 'apps', data: { apps } });
  context.setTab('apps');
  push(apps);
  const selection = context.HuntSelection;
  selection.set(['a:1']);
  const search = document.getElementById('searchInput');
  search.value = 'App 2';
  search.dispatchEvent({ type: 'input' });
  assert.deepEqual([...context.HuntViews.apps.matchingKeys()], ['a:2']);
  push([{ ...apps[0], memMB: 42 }, apps[1]]);
  assert.equal(selection.size, 1);
  assert.equal(selection.items()[0].raw.memMB, 42);
  push([apps[1]]);
  assert.equal(selection.size, 0);
});

test('Apps pattern bulk actions target only the current page', async () => {
  const { context, document } = dashboard();
  context.Hunt.sourceData.apps = { apps: Array.from({ length: 15 }, (_, i) => ({ ...appFixture(String(i)), electron: i < 14 })) };
  context.setTab('apps');
  const calls = [];
  context.confirmDialog = async () => true;
  context.showToast = () => {};
  context.sourceAction = (_, action, { pid }) => { calls.push([action, pid]); return true; };
  const dock = document.getElementById('selDock');
  const visible = () => document.querySelector('.apps-table').tBodies[0].rows.map(row => row.dataset.key.slice(2));
  for (const [i, action] of ['quit', 'forceQuit'].entries()) {
    context.HuntPatterns.toggle('apps', 'electron');
    const pids = visible();
    assert.equal(pids.length, 12);
    dock.dispatchEvent({ type: 'click', target: dock.querySelector(`[data-act="${i}"]`) });
    await settle();
    assert.deepEqual(calls.splice(0), pids.map(pid => [action, pid]));
    context.HuntPatterns.toggle('apps', 'electron');
  }
  context.HuntPatterns.toggle('apps', 'electron');
  context.HuntViews.apps.page(1);
  assert.equal(visible().length, 2);
  assert.deepEqual([...context.HuntSelection.items()], []);
});

test('Agent finishes survive a missing snapshot and notify once', () => {
  const { context, document } = dashboard();
  const notices = [];
  context.notify = title => notices.push(title);
  const push = state => context.handleSourceData({ id: 'agents', data: { agents: [], runs: state ? [
    { id: 'abcd1234', state, label: 'Demo', request: 'Example' },
  ] : [] } });
  push('running');
  push(null);
  push('done');
  assert.deepEqual(notices, ['Demo finished']);
  push(null);
  push('done');
  assert.equal(document.querySelectorAll('.ad-pill.unseen').length, 1);
  assert.equal(notices.length, 1);
});

test('the agent window attaches to the session returned before the first snapshot', () => {
  const { context, document } = dashboard();
  const id = 'abcd1234';
  const session = 'devdock-agent-' + id;
  let target;
  context.openSession = params => { target = params.id; };
  context.HuntAgents.show(id, { session, agent: 'codex', label: 'Codex', request: 'Example' });
  const win = document.querySelector('.agent-win');
  win.dispatchEvent({ type: 'click', target: win.querySelector('[data-do="term"]') });
  assert.equal(target, session);
});

test('Agent replies retain explicit read-only access until dismissal succeeds', async () => {
  const { context, document } = dashboard();
  const id = 'abcd1234';
  const agent = { id, state: 'done', label: 'Demo', request: 'Example', readOnly: false, events: [{ t: 'session' }] };
  const push = runs => context.handleSourceData({ id: 'agents', data: { agents: [], runs } });
  const open = () => { push([agent]); context.HuntAgents.show(id); };
  open();
  const win = document.querySelector('.agent-win');
  const click = action => win.dispatchEvent({ type: 'click', target: win.querySelector(`[data-do="${action}"]`) });
  const sent = [];
  let dismissed = false;
  context.sourceAction = (_, action, payload) => {
    if (action === 'dismiss') return dismissed;
    sent.push(payload.readOnly);
    return false;
  };
  click('access');
  click('dismiss');
  await settle();
  for (let i = 0; i < 4; i++) push([]);
  open();
  win.querySelector('textarea').value = 'Next turn';
  click('send');
  await settle();
  assert.deepEqual(sent, [true]);
  dismissed = true;
  click('dismiss');
  await settle();
  open();
  assert.ok(win.querySelector('.aw-acc.full'));
});

test('Agent pending replies and access survive repeated missing snapshots', async () => {
  const { context, document } = dashboard();
  const id = 'abcd1234';
  const agent = { id, state: 'done', label: 'Demo', request: 'Example', events: [{ t: 'session' }] };
  const push = runs => context.handleSourceData({ id: 'agents', data: { agents: [], runs } });
  push([agent]);
  context.HuntAgents.show(id);
  const win = document.querySelector('.agent-win');
  const click = action => win.dispatchEvent({ type: 'click', target: win.querySelector(`[data-do="${action}"]`) });
  click('access');
  win.querySelector('textarea').value = 'Next turn';
  click('send');
  await settle();
  assert.ok(win.querySelector('.bubble.sending'));
  for (let i = 0; i < 10; i++) push([]);
  push([agent]);
  context.HuntAgents.show(id);
  assert.ok(win.querySelector('.bubble.sending'));
  assert.ok(win.querySelector('.aw-acc.ro'));
  agent.events.push({ t: 'user', text: 'Next turn' });
  push([agent]);
  assert.equal(win.querySelector('.bubble.sending'), null);
});

test('Home follows server ranking with keyed card moves', () => {
  const { context, document } = dashboard();
  context.setTab('home');
  const push = ids => context.handleSourceData({ id: 'home', data: { items: ids.map(id => ({
    id, severity: 'critical', type: 'crash', value: 2,
    subject: { kind: 'container', id, name: id, image: 'demo' },
  })) } });
  push(['a', 'b']);
  const [a, b] = document.querySelectorAll('.hcard');
  const list = a.parentNode, insert = list.insertBefore.bind(list);
  let moves = 0;
  list.insertBefore = (...args) => { moves++; return insert(...args); };
  push(['b', 'a']);
  assert.ok(list.firstChild === b && list.lastChild === a);
  push(['b', 'a']);
  assert.equal(moves, 1);
});

for (const name of ['Storage Apps', 'Worktrees']) {
  test(`${name} reuses a completed listing on return`, async () => {
    const { context, document, replies } = dashboard();
    const storage = name === 'Storage Apps';
    if (storage) context.Hunt.sourceData.storage = { demo: false };
    const endpoint = storage ? '/api/sources/storage/apps' : '/api/sources/coding/worktrees';
    replies.set(endpoint, storage ? { apps: [{ id: 'demo', name: 'Demo', size: 1, left: [] }], sandbox: true }
      : { worktrees: [{ path: '/demo/wt', repo: '/demo', state: 'merged' }] });
    replies.set('/api/sources/storage/fdaNow', { fda: true });
    replies.set('/api/sources/storage/freed', { log: [] });
    let now = Date.now(), scans = 0;
    context.Date = class extends Date { static now() { return now; } };
    const fetch = context.fetch;
    context.fetch = (...args) => { if (args[0] === endpoint) scans++; return fetch(...args); };
    const tab = storage ? 'storage' : 'coding';
    const root = document.getElementById(tab + 'View');
    context.setTab(tab);
    if (storage) root.dispatchEvent({ type: 'click', target: root.querySelector('[data-v="apps"]') });
    else context.HuntViews.coding.setFilter('worktrees');
    await settle();
    const selector = storage ? '.un-row' : '[data-path]';
    assert.ok(root.querySelector(selector));
    context.setTab('home');
    const row = root.querySelector(selector);
    assert.ok(root.hidden && row);
    context.setTab(tab);
    await settle();
    assert.ok(root.querySelector(selector) === row);
    assert.equal(scans, 1);
    context.setTab('home');
    now += (storage ? 300_000 : 30_000) + 1;
    context.setTab(tab);
    await settle();
    assert.equal(scans, 2, 'expired listing refreshed');

    const large = storage
      ? { apps: [{ id: 'large', name: 'Large', size: 1, left: Array(1024).fill({ kind: 'cache', size: 0 }) }], sandbox: true }
      : { worktrees: [{ path: '/demo/large', repo: '/demo', state: 'merged', keep: Array(256).fill('ignored') }] };
    replies.set(endpoint, large);
    if (storage) context.HuntUninstall.reload(); else context.HuntViews.coding.wtRefresh();
    await settle();
    assert.equal(scans, 3, 'manual refresh');
    context.setTab('home');
    context.setTab(tab);
    await settle();
    assert.equal(scans, 4, 'oversized listing evicted');
  });
}

test('Apps restores expanded rows on return and forgets departed apps', () => {
  const { context, document } = dashboard();
  const app = appFixture('42');
  const push = apps => context.handleSourceData({ id: 'apps', data: { apps } });
  push([app]);
  context.setTab('apps');
  context.HuntViews.apps.toggle('42');
  const detail = () => document.querySelector('#appsView .app-detail');
  assert.ok(detail());
  context.setTab('home');
  assert.ok(detail().closest('[hidden]'));
  context.setTab('apps');
  assert.ok(detail());
  context.setTab('home');
  push([]);
  push([app]);
  context.setTab('apps');
  assert.ok(!detail());
});

test('Ports keeps a loading skeleton on return before the first payload', () => {
  const { context, document } = dashboard();
  const body = document.getElementById('tableBody');
  assert.ok(body.querySelector('.skeleton-row'));
  context.HuntViews.servers.render();
  context.setTab('home');
  context.setTab('servers');
  assert.ok(body.querySelector('.skeleton-row'));
  context.handlePortsData({ ports: [] });
  assert.equal(body.childElementCount, 0);
  assert.ok(document.getElementById('emptyState').firstChild);
});

test('a port group counts a process once however many ports it has', () => {
  const { context, document, run } = dashboard();
  run("runtimeFilter.value = 'all'; setTab('servers')");
  context.setGroupBy('project');
  const port = (port, pid, cpu, memMB) => ({ port, pid, cpu, memMB, command: 'node', runtime: 'node', runtimeName: 'Node.js', scriptPath: '/r/shop' });
  const ports = [port(3000, '7', 40, 300), port(3001, '7', 40, 300), port(3002, '8', 5, 100)];
  context.handlePortsData({ ports });
  const body = document.getElementById('tableBody');
  assert.equal(body.querySelector('.group-usage').textContent, '45.0% CPU · 400 MB');
  assert.equal(body.querySelector('.group-count').textContent, '3');
});

for (const [tab, sample] of Object.entries({
  machines: flip => ({ machines: (flip ? ['b', 'a'] : ['a', 'b']).map(id => ({
    id, name: id, host: id, status: 'online',
  })) }),
  coding: flip => ({ agents: ['a', 'b'].map((pid, i) => ({
    pid, name: pid, agent: 'Codex', ports: [], memMB: (i === Number(flip)) ? 8 : 2,
  })) }),
  sessions: flip => ({ muxes: [], sessions: ['a', 'b'].map((key, i) => ({
    key, name: key, mux: 'tmux', agents: [], ports: [], lastActive: (i === Number(flip)) ? 8 : 2,
  })) }),
})) {
  test(`${tab} reorders existing rows on a data refresh`, () => {
    const { context, document } = dashboard();
    context.setTab(tab);
    if (tab === 'coding') context.HuntViews.coding.sort('mem', true);
    const push = flip => context.handleSourceData({ id: tab, data: sample(flip) });
    push(false);
    const list = document.querySelector(`#${tab}View [data-live-list]`);
    assert.deepEqual(list.children.map(n => n._liveKey), ['a', 'b']);
    const [a, b] = list.children;
    const insert = list.insertBefore.bind(list);
    let moves = 0;
    list.insertBefore = (...args) => { moves++; return insert(...args); };
    push(true);
    assert.deepEqual(list.children.map(n => n._liveKey), ['b', 'a']);
    assert.ok(list.firstChild === b && list.lastChild === a);
    push(true);
    assert.equal(moves, 1);
  });
}

test('a new live list clears placeholder text and preserves mounted rows on refresh', () => {
  const { document } = dashboard();
  const root = document.createElement('section');
  root.html = '<div class="tp-empty">Measuring…</div>';
  const host = root.firstChild;
  // The fixture parser only builds elements. Supply the browser's text node.
  const placeholder = Object.assign(document.createElement('text'), { nodeType: 3, nodeName: '#text', nodeValue: 'Measuring…' });
  host.append(placeholder);
  root.html = '<div class="tp-list" data-live-list="0"></div>';
  assert.ok(root.firstChild === host);
  assert.equal(host.childNodes.length, 0);
  const row = document.createElement('div');
  host.append(row);
  root.html = '<div class="tp-list updated" data-live-list="0"></div>';
  assert.ok(host.firstChild === row);
});

test('crash cards distinguish restarts that share a snooze ID', () => {
  const { context, document, run } = dashboard();
  context.setTab('home');
  const push = ids => context.handleSourceData({ id: 'home', data: { items: ids.map(id => ({
    id: 'crash:demo', type: 'crash', severity: 'critical', value: 2,
    subject: { kind: 'container', pod: 'demo', namespace: 'default', name: 'worker', id },
  })) } });
  push(['first', 'second']);
  const cards = () => document.querySelectorAll('.hcard');
  const [first, second] = cards();
  push(['second', 'first']);
  assert.ok(cards()[0] === second && cards()[1] === first);
  push(['first']);
  assert.equal(cards().length, 1);
  run(first.querySelector('.ghost').getAttribute('onclick').replaceAll('&quot;', '"'));
  assert.equal(cards().length, 0);
  push(['second']);
  assert.equal(cards().length, 0);
});

test('worktree removal off-tab invalidates the cached listing', async () => {
  const { context, document, replies } = dashboard();
  const endpoint = '/api/sources/coding/worktrees';
  const tree = { path: '/demo/wt', repo: '/demo', state: 'merged' };
  replies.set(endpoint, { worktrees: [tree] });
  context.setTab('coding');
  const view = context.HuntViews.coding;
  view.setFilter('worktrees');
  await settle();
  context.Element.prototype.focus = function () { document.activeElement = this; };
  context.CSS = { escape: value => value };
  let finish;
  replies.set('/api/sources/coding/worktreeRemove', new Promise(resolve => { finish = resolve; }));
  view.wtRemove(tree.path);
  const removing = document.getElementById('wtGo').onclick();
  context.setTab('home');
  finish({});
  await removing;
  replies.set(endpoint, { worktrees: [{ ...tree, path: '/demo/left' }] });
  context.setTab('coding');
  await settle();
  assert.deepEqual(document.querySelectorAll('#codingView [data-path]').map(n => n.dataset.path), ['/demo/left'], 'the new list, at once');
});

test('perfcheck readiness waits for visible demo content before sampling each scenario', async t => {
  // The exact script perfcheck.py runs before its profile() call, via the same python3 as npm run perfcheck.
  const py = spawnSync('python3',
    ['-E', '-s', '-B', '-c', 'import sys, perfcheck; sys.stdout.write(perfcheck.profile_source())'],
    { cwd: path.join(__dirname, '../scripts/memgate'), encoding: 'utf8' });
  if (py.error || (py.status && /xcode-select|developer tools/i.test(py.stderr)))
    return t.skip(`python3 unavailable: ${py.error?.message || py.stderr.trim().split('\n')[0]}`);
  assert.equal(py.status, 0, py.stderr);
  const seed = JSON.parse(fs.readFileSync(path.join(__dirname, '../src-tauri/src/demo.json')));
  const profile = py.stdout;
  const tabs = ['home', 'servers', 'apps', 'storage', 'coding', 'machines', 'sessions', 'containers'];
  for (const scenario of [...tabs.map(tab => [tab]), tabs]) {
    const { context, document, replies, run } = dashboard();
    replies.set('/api/sources/storage/freed', { log: [] });
    context.setTab(scenario[0]);
    let clock = 0, samples = 0;
    context.performance = { now: () => clock };
    context.setTimeout = (resolve, ms) => { clock += ms; queueMicrotask(resolve); };
    context.webkit = { messageHandlers: { perfSample: { postMessage(message) {
      assert.equal(document.hidden, false);
      if (message === 'sample') samples++;
    } } } };
    // This fixture models element nodes; the live WebKit walker includes text and comments too.
    document.createTreeWalker = root => {
      function* descendants(node) {
        for (const child of node.children) { yield child; yield* descendants(child); }
      }
      const nodes = descendants(root);
      return { nextNode: () => nodes.next().value };
    };
    context.NodeFilter = { SHOW_ALL: -1 };
    run(profile);
    const first = scenario[0];
    if (scenario.length === 1) {
      document.hidden = false;
      await assert.rejects(context.profile(scenario, 0, 0, 2), new RegExp('Timed out waiting for rendered ' + first));
      assert.equal(samples, 0);
    }
    document.hidden = true;
    Object.assign(context.Hunt.sourceData, seed, {
      storage: { disk: { total: 1000, free: 600, data: 400 }, scan: {} },
    });
    run("runtimeFilter.value = 'all'");
    context.handlePortsData({ ports: seed.ports }, false);
    context.setTab(first);
    await assert.rejects(context.profile(scenario, 0, 0, 2), /Timed out waiting for rendered/);
    assert.equal(samples, 0, 'a populated but hidden page cannot sample');
    document.hidden = false;
    const { nodes } = await context.profile(scenario, 0, 2 * (scenario.length - 1), 2);
    assert.equal(samples, 2 * scenario.length - 1);
    console.log((scenario.length === 1 ? first : 'tab-cycle') + ': ' + nodes + ' fixture DOM nodes');
  }
});

test('tab shortcuts restore search, caret, scroll and selection and reconcile the latest snapshot once', () => {
  const { context, document, run } = dashboard();
  const go = key => document.dispatchEvent({ type: 'keydown', key, code: 'Digit' + key, metaKey: true, shiftKey: false,
    target: document.body, preventDefault() {} });
  const app = appFixture('42');
  const push = cpu => context.handleSourceData({ id: 'apps', data: { apps: [{ ...app, cpu }] } });
  push(1);
  go('5');
  const search = document.getElementById('searchInput');
  search.value = 'App 42';
  search.dispatchEvent({ type: 'input' });
  context.HuntSelection.set(['a:42']);
  search.focus();
  search.setSelectionRange(1, 4, 'backward');
  context.scrollTo(0, 300);
  const root = document.getElementById('appsView'), row = root.querySelector('tbody tr');
  const live = run('Live'), reconcile = live.reconcile;
  let patches = 0;
  live.reconcile = (parent, ...args) => {
    if (root.contains(parent)) patches++;
    return reconcile(parent, ...args);
  };
  go('3');
  assert.ok(root.hidden);
  assert.equal(search.value, '');
  assert.equal(context.scrollY, 0);
  assert.equal(context.HuntSelection.size, 0);
  search.value = 'tmux';
  push(5);
  push(9);
  assert.equal(patches, 0);
  assert.equal(row.cells[4].textContent, '1.0%');
  go('5');
  assert.equal(patches, 1);
  assert.equal(document.activeElement, search);
  assert.deepEqual([search.value, search.selectionStart, search.selectionEnd, search.selectionDirection], ['App 42', 1, 4, 'backward']);
  assert.equal(context.scrollY, 300);
  assert.ok(root.querySelector('tbody tr') === row);
  assert.equal(row.cells[4].textContent, '9.0%');
  assert.equal(context.HuntSelection.items()[0].raw.cpu, 9);
  const pager = document.querySelector('#viewTools .apps-pager');
  const control = root.querySelector('.subtabs button');
  control.focus();
  const tabs = document.getElementById('tabs'), sessions = tabs.querySelector('[data-tab="sessions"]');
  tabs.dispatchEvent({ type: 'pointerdown', target: sessions });
  sessions.focus();
  tabs.dispatchEvent({ type: 'click', target: sessions, detail: 1 });
  assert.equal(search.value, 'tmux');
  assert.ok(!pager.isConnected);
  go('5');
  assert.ok(pager === document.querySelector('#viewTools .apps-pager'));
  assert.equal(document.activeElement, control);
});

test('leaving an oversized tab drops its DOM and the next visit rebuilds from current data', () => {
  const { context, document, run } = dashboard();
  context.setTab('sessions');
  const root = document.getElementById('sessionsView');
  const old = root.firstChild;
  const cap = run('MAX_TAB_ELEMENTS');
  for (let i = 0; i < cap; i++) root.append(document.createElement('i'));
  context.setTab('servers');
  assert.equal(root.childElementCount, 0);
  context.handleSourceData({ id: 'sessions', data: { muxes: [], sessions: [
    { key: 'fresh', name: 'fresh', mux: 'tmux', agents: [], ports: [] },
  ] } });
  assert.equal(root.childElementCount, 0);
  context.setTab('sessions');
  assert.ok(!old.isConnected && root.querySelector('tr[data-key="fresh"]'));
});

test('leaving Storage cancels animation frames and ignores a late scan until return', async () => {
  const { context, document, counts, replies } = dashboard();
  const baseline = counts();
  context.matchMedia = q => ({ matches: q.includes('no-preference') });
  const tree = '/api/sources/storage/tree';
  let finish;
  replies.set(tree, new Promise(resolve => { finish = resolve; }));
  replies.set('/api/sources/storage/clean', { items: [] });
  replies.set('/api/sources/storage/freed', { log: [] });
  context.Hunt.sourceData.storage = { scan: { at: 1 }, disk: { total: 100, free: 80, data: 20 } };
  context.setTab('storage');
  const root = document.getElementById('storageView'), canvas = root.querySelector('canvas');
  root.dispatchEvent({ type: 'click', target: root.querySelector('[data-v="map"]') });
  assert.ok(counts().frames > baseline.frames + 1);
  context.setTab('home');
  const idle = counts();
  assert.equal(idle.frames, baseline.frames);
  assert.equal(idle.intervals, baseline.intervals);
  finish({ path: '/', s: 7, kids: [{ s: 7, n: 'old' }] });
  await settle();
  assert.equal(root.querySelector('.st-row'), null);
  assert.deepEqual(counts(), idle);
  replies.set(tree, { path: '/', s: 9, kids: [{ s: 9, n: 'new' }] });
  context.setTab('storage');
  await settle();
  assert.ok(canvas === root.querySelector('canvas'));
  assert.deepEqual(root.querySelectorAll('.st-row[data-path]').map(row => row.dataset.path), ['/new']);
});

test('Duplicates keeps its results and picks across a visit, even if the return poll fails', async () => {
  const { context, document, replies } = dashboard();
  const host = document.createElement('div');
  document.body.append(host);
  replies.set('/api/sources/storage/dupes', { at: 1, groups: [{ id: 'g', size: 2e6, files: [{ path: '/a/x', mtime: 1 }, { path: '/b/x', mtime: 2 }] }] });
  context.HuntDupes.show(host);
  await settle(); await settle();
  assert.ok(host.querySelector('.dp-g'));
  context.HuntDupes.unmount(true);
  const fetch = context.fetch;
  context.fetch = async () => ({ ok: false, json: async () => ({}) });
  context.HuntDupes.show(host);
  host.dispatchEvent({ type: 'change', target: { dataset: { dpPick: '/a/x' }, checked: true } });
  assert.ok(host.querySelector('.dp-g'));
  await settle(); await settle();
  assert.ok(host.querySelector('.dp-g'));
  context.fetch = fetch;
});

test('Duplicates counts what the extra copies hold on disk, never a shared one', async () => {
  const { context, document, replies } = dashboard();
  const host = document.createElement('div');
  document.body.append(host);
  replies.set('/api/sources/storage/dupes', { at: 1, groups: [
    { id: 'clip', size: 12e6, files: [{ path: '/a/clone', mtime: 1, shared: true, size: 12e6 }, { path: '/a/clip', mtime: 2, shared: true, size: 12e6 }, { path: '/a/copy', mtime: 3, size: 12e6 }] },
    { id: 'raw', size: 500e6, files: [{ path: '/b/x.raw', mtime: 1, size: 3e6 }, { path: '/b/y.raw', mtime: 2, size: 3e6 }] },
  ] });
  const shown = [], { fmtBytes } = context;
  context.fmtBytes = n => { shown.push(n); return fmtBytes(n); };
  context.HuntDupes.show(host);
  await settle(); await settle();
  assert.equal(shown[0], 15e6, 'in extra copies');
  assert.deepEqual(shown.slice(-4), [12e6, 12e6, 3e6, 3e6], 'each group: its copies, then the extra');
  context.HuntDupes.unmount();
});

test('the bin believes a 0: a file whose space another name keeps frees nothing', async () => {
  const { context, document, replies } = dashboard();
  storageWithTreeCount(context, replies);
  context.setTab('storage');
  await settle(); await settle();
  replies.set('/api/sources/storage/trashCheck', { size: 0 });
  context.HuntBin.add({ path: 'linked', size: 5e6 });
  await settle();
  const shown = [], { fmtBytes } = context;
  context.fmtBytes = n => { shown.push(n); return fmtBytes(n); };
  document.querySelector('.bin-review').onclick();
  assert.deepEqual([...new Set(shown)], [0]);
  replies.set('/api/sources/storage/trash', { size: 0 });
  await document.querySelector('#binGo').onclick();
  assert.equal(document.querySelector('#binTotal').textContent, fmtBytes(0));
});

test('holding ⌘ across a tab switch keeps the shortcut badges up', () => {
  const { document } = dashboard();
  const key = (key, extra) => document.dispatchEvent({ type: 'keydown', key, code: 'Digit' + key, metaKey: true, shiftKey: false, target: document.body, preventDefault() {}, ...extra });
  key('Meta', { code: 'MetaLeft' });
  assert.ok(document.querySelectorAll('.kbd-badge').length);
  key('3');
  assert.ok(document.querySelectorAll('.kbd-badge').length);
});

test('switching tabs from the search box keeps typing in search', () => {
  const { document } = dashboard();
  const go = key => document.dispatchEvent({ type: 'keydown', key, code: 'Digit' + key, metaKey: true, shiftKey: false, target: document.body, preventDefault() {} });
  const search = document.getElementById('searchInput');
  search.focus();
  go('3');
  assert.equal(document.activeElement, search);
});

test('Storage bin drops its pop and shake classes when the tab is left', () => {
  const { context, document } = dashboard();
  const host = document.createElement('div');
  context.HuntBin.mount(host);
  const bin = host.querySelector('.bin');
  bin.classList.add('pop', 'shake');
  context.HuntBin.unmount();
  assert.ok(!bin.classList.contains('pop') && !bin.classList.contains('shake'));
});

test('revealRow clears the target tab saved search', () => {
  const { context, document } = dashboard();
  const search = document.getElementById('searchInput');
  context.setTab('sessions');
  search.value = 'nothing-matches';
  context.setTab('home');
  context.revealRow('sessions', 'demo', 'demo');
  assert.equal(search.value, '');
});

test('returning to Storage reuses a completed tree load', async () => {
  const { context, replies } = dashboard();
  replies.set('/api/sources/storage/tree', { path: '/', s: 9, kids: [{ n: 'a', s: 9 }] });
  replies.set('/api/sources/storage/clean', { items: [] });
  replies.set('/api/sources/storage/freed', { log: [] });
  context.Hunt.sourceData.storage = { scan: { at: 1 }, disk: { total: 100, free: 80, data: 20 } };
  const fetch = context.fetch;
  let trees = 0;
  context.fetch = (url, ...rest) => { if (url.endsWith('/tree')) trees++; return fetch(url, ...rest); };
  context.setTab('storage');
  await settle(); await settle();
  context.setTab('home');
  context.setTab('storage');
  await settle();
  assert.equal(trees, 1);
});

function storageWithTreeCount(context, replies) {
  replies.set('/api/sources/storage/tree', { path: '/', s: 9, kids: [{ n: 'a', s: 9 }] });
  replies.set('/api/sources/storage/clean', { items: [{ id: 'x', name: 'X', path: '/x', size: 5, pick: true, how: 'trash' }] });
  replies.set('/api/sources/storage/freed', { log: [] });
  context.Hunt.sourceData.storage = { scan: { at: 1 }, disk: { total: 100, free: 80, data: 20 } };
  context.CSS = { escape: v => v };
  context.Element.prototype.scrollIntoView = () => {};
  const fetch = context.fetch, counter = { trees: 0, log: [] };
  context.fetch = (url, ...rest) => { counter.log.push(url); if (url.endsWith('/tree')) counter.trees++; return fetch(url, ...rest); };
  return counter;
}

test('a clean that finishes off-tab reloads Storage on return', async () => {
  const { context, document, replies } = dashboard();
  const counter = storageWithTreeCount(context, replies);
  context.setTab('storage');
  await settle(); await settle();
  const root = document.getElementById('storageView');
  root.dispatchEvent({ type: 'click', target: root.querySelector('[data-act="review"]') });
  let finish;
  replies.set('/api/sources/storage/run', new Promise(resolve => { finish = resolve; }));
  const going = document.querySelector('#stRvGo').onclick();
  context.setTab('home');
  finish({ freed: 5 });
  await going;
  const before = counter.trees;
  context.setTab('storage');
  await settle();
  assert.equal(counter.trees, before + 1);
});

test('the minimized clean pill updates in place and ends on a check', async () => {
  const { context, document, replies } = dashboard();
  storageWithTreeCount(context, replies);
  replies.set('/api/sources/storage/clean', { items: [{ id: 'x', name: 'X', path: '/x', size: 5, pick: true, how: 'trash' }, { id: 'y', name: 'Y', path: '/y', size: 4, pick: true, how: 'trash' }] });
  context.setTab('storage');
  await settle(); await settle();
  const root = document.getElementById('storageView');
  root.dispatchEvent({ type: 'click', target: root.querySelector('[data-act="review"]') });
  const runs = [];
  const real = context.fetch;
  context.fetch = (url, ...rest) => url.endsWith('/storage/run') ? new Promise(r => runs.push(() => r({ ok: true, json: async () => ({ freed: 5 }) }))) : real(url, ...rest);
  const going = document.querySelector('#stRvGo').onclick();
  document.querySelector('#stRvMin').onclick();
  const pill = document.querySelector('.st-pill'), ring = pill.querySelector('.st-pill-ring'), spin = pill.querySelector('.st-pill-spin');
  assert.equal(spin.dataset.ico, 'spark');
  const dash = () => pill.querySelector('.st-pill-arc').getAttribute('stroke-dasharray');
  const before = dash();
  runs.shift()(); await settle(); await settle();
  assert.equal(pill.querySelector('.st-pill-ring'), ring, 'the ring is the same node across steps');
  assert.equal(pill.querySelector('.st-pill-spin'), spin, 'the spinner is never rebuilt');
  assert.notEqual(dash(), before, 'the ring advances');
  assert.match(pill.querySelector('.st-pill-t b').textContent, /freed/);
  runs.shift()(); await going;
  assert.equal(pill.querySelector('.st-pill-ring'), ring);
  assert.equal(pill.querySelector('.st-pill-t em').textContent, 'Cleaned');
  assert.equal(spin.dataset.ico, 'check', 'done shows the check');
  assert.ok(pill.classList.contains('done'));
});

test('a bin trash that finishes off-tab reloads Storage on return', async () => {
  const { context, document, replies } = dashboard();
  const counter = storageWithTreeCount(context, replies);
  context.setTab('storage');
  await settle(); await settle();
  replies.set('/api/sources/storage/trashCheck', { size: 3 });
  context.HuntBin.add({ path: 'demo', size: 3 });
  await settle();
  document.querySelector('.bin-review').onclick();
  let finish;
  replies.set('/api/sources/storage/trash', new Promise(resolve => { finish = resolve; }));
  const going = document.querySelector('#binGo').onclick();
  context.setTab('home');
  finish({ size: 3 });
  await going;
  const before = counter.trees;
  context.setTab('storage');
  await settle();
  assert.equal(counter.trees, before + 1, JSON.stringify(counter.log));
});

test('releasing Storage frees a kept Uninstall listing', async () => {
  const { context, document, replies } = dashboard();
  const endpoint = '/api/sources/storage/apps';
  replies.set(endpoint, { apps: [{ id: 'demo', name: 'Demo', size: 1, left: [] }], sandbox: true });
  replies.set('/api/sources/storage/fdaNow', { fda: true });
  replies.set('/api/sources/storage/freed', { log: [] });
  let scans = 0;
  const fetch = context.fetch;
  context.fetch = (...args) => { if (args[0] === endpoint) scans++; return fetch(...args); };
  const root = document.getElementById('storageView');
  context.Hunt.sourceData.storage = { disk: { total: 1000, free: 600, data: 400 }, scan: {} };
  context.setTab('storage');
  root.dispatchEvent({ type: 'click', target: root.querySelector('[data-v="apps"]') });
  await settle();
  context.setTab('home');
  context.HuntViews.storage.release();
  context.setTab('storage');
  await settle();
  assert.equal(scans, 2);
});

test('reopening Vitals after a suspend re-adds its listeners', async () => {
  const { context, document, replies } = dashboard();
  replies.set('/api/sources/home/top', { by: 'cpu', groups: [] });
  context.Hunt.sourceData.home = { items: [] };
  context.setTab('home');
  context.HuntViews.vitals.show('cpu');
  await settle();
  context.HuntViews.vitals.suspend(); // the panel stays in the kept Home DOM
  context.HuntViews.vitals.show('mem');
  const panel = document.querySelector('.hpanel');
  assert.ok(panel.isConnected);
  await settle();
  let polls = 0;
  const fetch = context.fetch;
  context.fetch = (url, ...rest) => { if (url.includes('/home/top')) polls++; return fetch(url, ...rest); };
  document.dispatchEvent({ type: 'visibilitychange' });
  await settle();
  assert.equal(polls, 1, 'visibilitychange listener is back');
});

test('the tab pill follows setTab and the header compacts once the sentinel scrolls away', () => {
  const { document, run, observations } = dashboard();
  const tabs = document.querySelectorAll('#tabs [role="tab"]');
  tabs.forEach((tab, i) => Object.assign(tab, { offsetLeft: i * 50, offsetWidth: 40 + i }));
  const indicator = document.getElementById('tabIndicator');
  run("setTab('home'); setTab('containers')");
  assert.equal(indicator.style.transform, 'translateX(150px)');
  assert.equal(indicator.style.width, '43px');
  assert.equal(tabs[3].getAttribute('aria-selected'), 'true');
  assert.ok(indicator.classList.contains('placed'));

  const header = document.getElementById('dashboardHeader');
  const sentinel = [...observations].find(o => o.targets?.has(document.getElementById('navSentinel')));
  sentinel.callback([{ isIntersecting: false }]);
  assert.ok(header.classList.contains('is-scrolled'));
  sentinel.callback([{ isIntersecting: true }]);
  assert.ok(!header.classList.contains('is-scrolled'));
});

test('arrows move tab focus; keyboard activation keeps focus in the tablist over a saved view focus', () => {
  const { document, run } = dashboard();
  const search = document.getElementById('searchInput');
  run("setTab('servers')");
  search.focus();
  run("setTab('home')");
  const tabs = document.querySelectorAll('#tabs [role="tab"]');
  tabs[0].focus();
  const tabList = document.getElementById('tabs');
  tabList.dispatchEvent({ type: 'keydown', key: 'ArrowRight', target: tabs[0], preventDefault() {} });
  assert.equal(document.activeElement, tabs[1]);
  assert.equal(tabs[1].getAttribute('aria-selected'), 'false', 'arrows only move focus');
  tabList.dispatchEvent({ type: 'click', detail: 0, target: tabs[1] }); // Enter or Space
  assert.equal(tabs[1].getAttribute('aria-selected'), 'true');
  assert.equal(document.activeElement, tabs[1]);
});

test('Storage volume picker: shown with one disk, boot-only panes hide on another, unmount falls back', async () => {
  const { context, document, replies } = dashboard();
  const boot = { name: 'Boot', path: '/', total: 100, free: 40, boot: true };
  const ext = { name: 'Backup', path: '/Volumes/Backup', total: 50, free: 10, removable: true, kind: 'removable' };
  const storage = { scan: { at: 1 }, disk: { total: 100, free: 40, data: 50 }, vol: { path: '', scan: {} } };
  replies.set('/api/sources/storage/volumes', { ok: true, list: [boot] });
  context.Hunt.sourceData.storage = storage;
  replies.set('/api/sources/storage/tree', { path: '/', s: 9, kids: [{ n: 'first', s: 9 }] });
  replies.set('/api/sources/storage/clean', { items: [] });
  replies.set('/api/sources/storage/freed', { log: [] });
  const saved = [];
  context.localStorage.setItem = (_, value) => saved.push(JSON.parse(value).pane);
  context.setTab('storage');
  await settle();
  const root = document.getElementById('storageView'), picker = root.querySelector('#stVol');
  root.dispatchEvent({ type: 'click', target: root.querySelector('#stPanes [data-v="clean"]') });
  const pane = v => root.querySelector(`#stPanes [data-v="${v}"]`);
  assert.equal(picker.hidden, false, 'one disk: the picker still shows');
  assert.match(picker.dataset.opts, /Boot · Internal</);
  assert.match(root.querySelector('#stCrumbs').firstChild._parentHTML, /Boot/);
  replies.set('/api/sources/storage/volumes', { ok: true, list: [boot, ext] });
  context.HuntViews.storage.render();
  await settle();
  assert.doesNotMatch(picker.dataset.opts, /Backup/, 'a render alone does not ask for the disks again');
  picker.dispatchEvent({ type: 'focus' }); // opening the picker does
  await settle();
  assert.match(picker.dataset.opts, /Backup · Removable/);
  const asked = [];
  const real = context.sourceAction;
  let late;
  context.sourceAction = async (id, action, payload) => {
    asked.push([action, payload?.volume]);
    if (action === 'tree' && payload.path === '/first') return new Promise(r => { late = r; }); // the startup disk's zoom, still in flight
    return real(id, action, payload);
  };
  storage.vol = { path: ext.path, scan: { at: 2, scanned: 7, running: true } };
  root.querySelector('#stCrumbs [data-act="crumb"]').dataset.path = '/first';
  root.dispatchEvent({ type: 'click', target: root.querySelector('#stCrumbs [data-act="crumb"]') });
  replies.set('/api/sources/storage/tree', { path: ext.path, s: 7, kids: [{ n: 'Photos', s: 7, d: 1 }] });
  picker.value = ext.path;
  root.dispatchEvent({ type: 'change', target: picker });
  await settle();
  assert.deepEqual(['clean', 'apps', 'dupes'].map(v => pane(v).hidden), [true, true, true]);
  late({ path: '/first', s: 9, kids: [{ n: 'old', s: 9 }] });
  await settle();
  assert.match(root.querySelector('#stList').firstChild._parentHTML, /Photos/, 'a late reply from the old disk is dropped');
  assert.doesNotMatch(root.querySelector('#stList').firstChild._parentHTML, /old/);
  assert.match(root.querySelector('#stCrumbs').firstChild._parentHTML, /data-path="\/Volumes\/Backup">Backup/, 'the root crumb is the mount path');
  assert.deepEqual([pane('map').hidden, pane('large').hidden], [false, false]);
  assert.ok(asked.some(([a, v]) => a === 'tree' && v === ext.path), 'the tree comes from the picked disk');
  assert.ok(!asked.some(([a]) => a === 'clean'), 'no Clean list for another disk');
  const legend = root.querySelector('#stLegend').firstChild._parentHTML;
  assert.match(legend, /Used/);
  assert.doesNotMatch(legend, /macOS|Swap|Hidden/);
  let dragged = false;
  context.HuntBin.drag = () => { dragged = true; };
  const list = root.querySelector('#stList');
  list.dispatchEvent({ type: 'mousedown', target: list.querySelector('[data-i="0"] .st-row-name'), button: 0, preventDefault() {} });
  assert.equal(dragged, false, 'no bin drag on another disk');
  assert.match(list.firstChild._parentHTML, /Show in Finder/);
  document.getElementById('floatingMenu').dispatchEvent({ type: 'click', target: list.querySelector('[data-st-action="reveal"]') });
  assert.ok(asked.some(([a, v]) => a === 'reveal' && v === ext.path), 'Show in Finder names the disk');
  assert.doesNotMatch(list.firstChild._parentHTML, /Add to the bin/);
  storage.vol.scan = { at: 0 }; // the backend let the map go
  context.HuntViews.storage.render();
  assert.doesNotMatch(list.firstChild?._parentHTML || '', /Photos/, 'no stale rings');
  replies.set('/api/sources/storage/volumes', { ok: true, list: [boot] }); // unmounted
  picker.dispatchEvent({ type: 'focus' });
  await settle(); await settle();
  assert.ok(!asked.some(([a]) => a === 'stop'), 'switching disks does not stop the other scan');
  assert.doesNotMatch(picker.dataset.opts, /Backup/, 'an unmounted disk leaves the picker');
  assert.deepEqual(['clean', 'apps', 'dupes'].map(v => pane(v).hidden), [false, false, false]);
  assert.equal(pane('clean').getAttribute('aria-checked'), 'true', 'back to the pane you left');
  assert.ok(!saved.includes('map'), 'switching disks never saves the pane');
  assert.ok(asked.filter(([a]) => a === 'tree').at(-1)[1] == null, 'back on the startup disk');
});

test('Storage Large files: lists, picks, filters, and asks before a compressed file replaces its original', async () => {
  const { context, document } = dashboard();
  const zero = { count: 0, bytes: 0 }, film = { path: '/Users/me/Movies/<film>.mov', name: '<film>.mov', kind: 'video', size: 9e9, mtime: 1 }, locked = { path: '/a/b.zip', name: 'b.zip', kind: 'archive', size: 2e9, mtime: 1, lock: 'Only things in your home folder' };
  const list = { files: [film, locked], count: 2, bytes: 11e9, limit: 100, kinds: { video: { count: 1, bytes: 9e9 }, audio: zero, image: zero, archive: { count: 1, bytes: 2e9 }, disk: zero, other: zero }, folders: [] };
  const job = { id: 7, path: film.path, name: film.name, preset: 'smaller', state: 'done', progress: 1, size: 9e9, made: 3e9, lost: ['subtitles'], note: '' };
  const storage = context.Hunt.sourceData.storage = { scan: { at: 1 }, disk: { total: 100, free: 40, data: 50 }, vol: { path: '', scan: {} }, compress: [] };
  const asked = [];
  context.sourceAction = async (_, action, body) => { asked.push([action, { ...body }]); return action === 'large' ? list : action === 'freed' ? { log: [] } : action === 'tree' ? { path: '/', s: 9, kids: [] } : action === 'mediaInfo' ? { codec: 'H.264', duration: 60, width: 3840, height: 2160, presets: { same: {}, smaller: {}, smallest: {}, share: {} } } : {}; };
  context.setTab('storage');
  const root = document.getElementById('storageView'), html = () => root.querySelector('#stLarge').firstChild._parentHTML, click = q => root.querySelector('#stLarge').dispatchEvent({ type: 'click', target: root.querySelector(q) });
  root.dispatchEvent({ type: 'click', target: root.querySelector('#stPanes [data-v="large"]') });
  await settle();
  assert.match(html(), /&lt;film&gt;\.mov/);
  assert.doesNotMatch(html(), /<film>/);
  assert.equal(root.querySelectorAll('.lf-row').length, 2);
  click('[data-lf-kind="video"]');
  await settle();
  assert.equal(asked.filter(([a]) => a === 'large').at(-1)[1].kind, 'video');

  storage.compress = [job];
  context.HuntViews.storage.render();
  assert.match(html(), /67% smaller/);
  assert.match(html(), /Not carried over: subtitles/);
  let answer = false, said = '';
  context.confirmDialog = async (title, text) => { said = text; return answer; };
  click('[data-cx="replace"]');
  await settle();
  assert.match(said, /goes to the Trash[^]*subtitles/);
  assert.ok(!asked.some(([a]) => a === 'compressChoose'), 'no answer, nothing moves');
  answer = true;
  click('[data-cx="replace"]'); click('[data-cx="replace"]');
  await settle();
  assert.deepEqual(asked.filter(([a]) => a === 'compressChoose').map(x => x[1]), [{ id: 7, choice: 'replace' }], 'once, however often it is clicked');
});

test('Storage Scan a folder: the folder gets its own scan, map and Stop, and goes with its disk', async () => {
  const { context, document, replies } = dashboard();
  const boot = { name: 'Boot', path: '/', total: 100, free: 40, boot: true };
  const ext = { name: 'Backup', path: '/Volumes/Backup', total: 50, free: 10, kind: 'removable' };
  const storage = { scan: { at: 1 }, disk: { total: 100, free: 40, data: 50 }, vol: { path: '', scan: {} } };
  replies.set('/api/sources/storage/volumes', { ok: true, list: [boot, ext] });
  context.Hunt.sourceData.storage = storage;
  replies.set('/api/sources/storage/tree', { path: '/', s: 9, kids: [{ n: 'boot-stuff', s: 9 }] });
  replies.set('/api/sources/storage/clean', { items: [] });
  replies.set('/api/sources/storage/freed', { log: [] });
  context.setTab('storage');
  await settle();
  const root = document.getElementById('storageView'), picker = root.querySelector('#stVol');
  const asked = [], real = context.sourceAction;
  context.sourceAction = async (id, action, payload) => { asked.push([action, payload?.volume, payload?.folder]); return real(id, action, payload); };
  const dir = '/Volumes/Backup/Photos';
  replies.set('/api/sources/storage/chooseFolder', { path: dir, host: { path: ext.path, name: 'Backup', total: 50, free: 10 } });
  replies.set('/api/sources/storage/scan', {});
  picker.value = '#folder';
  root.dispatchEvent({ type: 'change', target: picker });
  await settle();
  assert.ok(asked.some(([a, v, f]) => a === 'scan' && v === dir && f === true), 'the folder is scanned as a root');
  assert.match(picker.dataset.opts, /Photos · Folder/);
  assert.match(picker.dataset.opts, /Scan a folder…<\/option>$/);
  // its scan runs, Stop stops that walk, then a finished scan loads its own map
  storage.vol = { path: dir, scan: { running: true } };
  context.HuntViews.storage.render();
  root.dispatchEvent({ type: 'click', target: root.querySelector('[data-act="scan"]') });
  assert.ok(asked.some(([a, v, f]) => a === 'stop' && v === dir && f === true), 'Stop stops the folder walk');
  replies.set('/api/sources/storage/tree', { path: dir, s: 7, kids: [{ n: 'Summer', s: 7, d: 1 }] });
  storage.vol = { path: dir, skipped: 2, scan: { at: 5, scanned: 7 } };
  storage.fda = false;
  context.HuntViews.storage.render();
  await settle();
  assert.ok(asked.some(([a, v]) => a === 'tree' && v === dir), 'the map comes from the folder');
  assert.match(root.querySelector('#stList').firstChild._parentHTML, /Summer/);
  assert.doesNotMatch(root.querySelector('#stList').firstChild._parentHTML, /boot-stuff/);
  assert.match(root.querySelector('#stCrumbs').firstChild._parentHTML, /Photos/);
  assert.equal(root.querySelector('#stOf').textContent, 'in this folder', 'the gauge is the folder, not its disk');
  assert.match(root.querySelector('#stVolSpace').textContent, /free on Backup/);
  assert.match(root.querySelector('#stLegend').firstChild._parentHTML, /2 folders need Full Disk Access/, 'skipped protected folders are counted');
  // its disk unmounts: the folder goes and the startup disk is back
  replies.set('/api/sources/storage/volumes', { ok: true, list: [boot] });
  replies.set('/api/sources/storage/tree', { path: '/', s: 9, kids: [{ n: 'boot-stuff', s: 9 }] });
  storage.vol = { path: dir, gone: dir, scan: {} }; // the backend saw its disk go
  picker.dispatchEvent({ type: 'focus' });
  await settle(); await settle();
  assert.doesNotMatch(picker.dataset.opts, /Photos/);
  assert.ok(asked.filter(([a]) => a === 'tree').at(-1)[1] == null, 'back on the startup disk');
});

test('Storage Scan a folder: a refused scan stays on the current disk, a disk mount picks the disk', async () => {
  const { context, document, replies } = dashboard();
  const boot = { name: 'Boot', path: '/', total: 100, free: 40, boot: true };
  const ext = { name: 'Backup', path: '/Volumes/Backup', total: 50, free: 10, kind: 'removable' };
  const storage = { scan: { at: 1 }, disk: { total: 100, free: 40, data: 50 }, vol: { path: '', scan: {} } };
  replies.set('/api/sources/storage/volumes', { ok: true, list: [boot, ext] });
  context.Hunt.sourceData.storage = storage;
  replies.set('/api/sources/storage/tree', { path: '/', s: 9, kids: [{ n: 'boot-stuff', s: 9 }] });
  replies.set('/api/sources/storage/clean', { items: [] });
  replies.set('/api/sources/storage/freed', { log: [] });
  context.setTab('storage');
  await settle();
  const root = document.getElementById('storageView'), picker = root.querySelector('#stVol');
  const asked = [], real = context.sourceAction;
  context.sourceAction = async (id, action, payload) => { asked.push([action, payload?.volume]); return action === 'scan' ? null : real(id, action, payload); };
  replies.set('/api/sources/storage/chooseFolder', { path: '/Users/me/x', host: { path: '/', name: 'Macintosh HD', total: 100, free: 40 } });
  picker.value = '#folder';
  root.dispatchEvent({ type: 'change', target: picker });
  await settle(); await settle();
  assert.doesNotMatch(picker.dataset.opts, /x · Folder/, 'refused: no folder root');
  assert.ok(!asked.some(([a, v]) => a === 'tree' && v === '/Users/me/x'));
  replies.set('/api/sources/storage/chooseFolder', { path: ext.path, disk: true });
  picker.value = '#folder';
  root.dispatchEvent({ type: 'change', target: picker });
  await settle(); await settle();
  assert.ok(!asked.some(([a, v]) => a === 'scan' && v === ext.path), 'a disk is picked, not scanned as a folder');
  assert.equal(picker.value, ext.path, 'the disk itself is picked');
});

test('Scan a folder on an unlisted mount root maps it as a folder and never bounces to the startup disk', async () => {
  const { context, document, replies } = dashboard();
  storageWithTreeCount(context, replies);
  const boot = { name: 'Macintosh HD', path: '/', kind: 'internal', boot: true, total: 100, free: 80 };
  replies.set('/api/sources/storage/volumes', { ok: true, list: [boot] });
  replies.set('/api/sources/storage/chooseFolder', { path: '/Users/me/OrbStack', host: { path: '/Users/me/OrbStack', name: 'OrbStack', total: 50, free: 40 } });
  replies.set('/api/sources/storage/scan', {});
  const fetch = context.fetch, sent = [];
  context.fetch = (url, opts) => { sent.push([url, opts?.body]); return fetch(url, opts); };
  context.setTab('storage');
  await settle(); await settle();
  const pick = document.getElementById('stVol');
  pick.value = '#folder';
  document.getElementById('storageView').dispatchEvent({ type: 'change', target: pick });
  for (let i = 0; i < 5; i++) await settle();
  const scan = sent.find(([u]) => u.endsWith('/storage/scan'));
  assert.deepEqual(JSON.parse(scan[1]), { volume: '/Users/me/OrbStack', folder: true });
  assert.equal(pick.value, '/Users/me/OrbStack', 'stays on the picked mount');
});

test('Storage Scan a folder keeps the startup disk and listed disks in the picker', async () => {
  const boot = { name: 'Macintosh HD', path: '/', kind: 'internal', boot: true, total: 100, free: 80 };
  const ext = { name: 'Backup', path: '/Volumes/Backup', kind: 'external', total: 50, free: 10 };
  const pickFolder = async (document, pick) => {
    pick.value = '#folder';
    document.getElementById('storageView').dispatchEvent({ type: 'change', target: pick });
    for (let i = 0; i < 5; i++) await settle();
  };
  for (const listed of [[boot, ext], null]) { // the disk list answered, or never did
    const { context, document, replies } = dashboard();
    storageWithTreeCount(context, replies);
    replies.set('/api/sources/storage/chooseFolder', { path: '/Users/me/src', host: { path: '/', name: 'Macintosh HD', total: 100, free: 80 } });
    replies.set('/api/sources/storage/scan', {});
    replies.set('/api/sources/storage/volumes', { ok: true, list: listed });
    context.setTab('storage');
    await settle(); await settle();
    const pick = document.getElementById('stVol');
    await pickFolder(document, pick);
    assert.equal(pick.value, '/Users/me/src');
    assert.match(pick.dataset.opts, /value="\/">Macintosh HD/, 'the startup disk stays');
    assert.match(pick.dataset.opts, /src · Folder/);
    assert.match(pick.dataset.opts, /Scan a folder/);
    if (listed) assert.match(pick.dataset.opts, /Backup · External/, 'listed disks stay');
    const asked = [], real = context.sourceAction;
    context.sourceAction = async (id, action, payload) => { asked.push([action, payload?.volume]); return real(id, action, payload); };
    pick.value = '/';
    document.getElementById('storageView').dispatchEvent({ type: 'change', target: pick });
    await settle(); await settle();
    assert.equal(pick.value, '/', 'back on the startup disk');
    const trees = asked.filter(([a]) => a === 'tree');
    assert.ok(trees.length, 'the startup disk is asked for its tree');
    assert.ok(trees.at(-1)[1] == null, 'the map comes from the startup disk');
  }
});

test('Jobs composer: pick cleaners, review, create sends only the picks for the server to build', async () => {
  const { context, document, replies, timers } = dashboard();
  const N = context.Element.prototype;
  // what the composer needs beyond the shared fake DOM: form fields by name, attribute-backed values, FormData
  const setAttr = N.setAttribute;
  N.setAttribute = function (k, v) { setAttr.call(this, k, v); if (k === 'value' || k === 'name' || k === 'type') this[k] = String(v); if (k === 'checked') this.checked = true; };
  N.toggleAttribute = function (k, on) { if (on ?? !this.hasAttribute(k)) this.setAttribute(k, ''); else this.removeAttribute(k); };
  for (const k of ['offsetHeight', 'offsetWidth', 'offsetLeft', 'scrollHeight']) Object.defineProperty(N, k, { configurable: true, get: () => 0 });
  const forms = new WeakMap(), qs = N.querySelectorAll;
  const named = f => forms.get(f) || forms.set(f, new Proxy(f, { get: (t, k) => k in t || typeof k !== 'string' ? Reflect.get(t, k) : t.querySelector(`[name=${k}]`) || undefined })).get(f);
  N.querySelectorAll = function (s) { return qs.call(this, s).map(n => n.nodeName === 'FORM' ? named(n) : n); };
  context.FormData = class {
    constructor(f) { this.e = qs.call(f, 'input, select, textarea').filter(n => n.getAttribute('name') && (!['checkbox', 'radio'].includes(n.getAttribute('type')) || n.checked)).map(n => [n.getAttribute('name'), n.value]); }
    getAll(k) { return this.e.filter(e => e[0] === k).map(e => e[1]); }
    [Symbol.iterator]() { return this.e[Symbol.iterator](); }
  };
  const sent = [], fetch0 = context.fetch;
  context.fetch = (url, o) => { sent.push([url, o?.body && JSON.parse(o.body)]); return fetch0(url, o); };
  // demo-mode probe: what sources/jobs.rs answers with HUNT_DEMO=1
  replies.set('/api/sources/jobs/probe', { tools: { pnpm: '/opt/homebrew/bin/pnpm', npm: '/opt/homebrew/bin/npm', brew: '/opt/homebrew/bin/brew', docker: '/opt/homebrew/bin/docker' }, xcode: true, cleaners: {}, home: '/Users/demo', path: '/usr/bin:/bin' });
  replies.set('/api/sources/jobs/dryrun', { command: "'/opt/homebrew/bin/pnpm' store prune" });
  replies.set('/api/sources/jobs/create', { message: 'Job created' });
  context.Hunt.sourceData.jobs = { jobs: [], schedulers: ['launchd'] };
  const flush = async () => { for (let i = 0; i < 4; i++) { await settle(); for (const [id, t] of [...timers]) if (t.type === 'timeout') { timers.delete(id); t.fn(); } } };

  await context.HuntViews.jobs.create();
  const ov = document.querySelector('.jc-ov'), f = ov.querySelector('form');
  assert.ok(f, 'the composer opens');
  f.querySelector('[data-s="pick"]').dispatchEvent({ type: 'click', target: f.querySelector('[data-tpl="clean"]') });
  await flush();
  assert.equal(f.dataset.step, 'what');
  assert.ok(f.querySelector('.jc-tpl legend'), 'What to clean heading');
  const box = v => f.querySelectorAll('[name=cleaners]').find(b => b.value === v);
  assert.deepEqual(f.querySelectorAll('[name=cleaners]').map(b => b.value), ['pnpm', 'npm', 'brew', 'docker', 'xcode', 'folder'], 'only installed tools, Xcode, a folder');
  assert.ok(box('pnpm').checked, 'the first cleaner starts picked');
  box('npm').checked = true;
  for (const type of ['input', 'change']) f.dispatchEvent({ type, target: box('npm') }); // a click fires both
  await flush();
  f.querySelector('[data-next]').onclick();
  await flush();
  assert.equal(f.dataset.step, 'when');
  f.querySelector('[data-next]').onclick();
  await flush();
  assert.equal(f.dataset.step, 'review');
  f.querySelector('[data-create]').onclick();
  await flush();
  const made = sent.filter(([u]) => u.endsWith('/jobs/create'));
  assert.equal(made.length, 1, f.querySelector('.job-form-err')?.textContent);
  const body = made[0][1];
  assert.deepEqual(body.clean, { cleaners: ['pnpm', 'npm'] }, 'picks only: the server builds and guards the command');
  assert.equal(body.command, undefined, 'no client-built command');
  assert.equal(body.scheduler, 'launchd');
  assert.match(body.label, /^dev\.hunt\.clean-caches/);
  assert.ok(sent.some(([u, b]) => u.endsWith('/jobs/dryrun') && b.clean.cleaners.includes('npm')), 'the review was built server-side');
});

function connectDashboard(context) {
  const sockets = [];
  Object.assign(context.location, { protocol: 'https:', host: 'demo.test:1234' });
  context.WebSocket = class {
    static OPEN = 1;
    constructor(url) { this.url = url; this.sent = []; this.readyState = 1; sockets.push(this); }
    send(data) { this.sent.push(JSON.parse(data)); }
    receive(data) { this.onmessage({ data: JSON.stringify(data) }); }
    close() { this.readyState = 3; this.onclose(); }
  };
  context.connectWebSocket();
  return sockets;
}

test('socket drops sends before connecting and outside OPEN', () => {
  const { context, run } = dashboard();
  const send = () => run("connection.send({ type: 'term-in', data: 'x' })");
  send();
  const [socket] = connectDashboard(context);
  for (const state of [0, 1, 2, 3]) {
    socket.readyState = state;
    send();
    assert.equal(socket.sent.length, state === 0 ? 0 : 1);
  }
  assert.deepEqual(socket.sent[0], { type: 'term-in', data: 'x' });
});

test('names from a server never reach inline JS', async () => {
  const { context, document } = dashboard();
  const evil = `"><img src=x onerror=PWNED=1>`, id = `',PWNED=1,'`;
  const box = (over) => ({ id: 'a'.repeat(64), name: 'web', image: 'web', state: 'running', status: 'Up', ports: [], cpu: 0, mem: 0, limit: 0, rx: 0, tx: 0, ...over });
  context.Hunt.sourceData.machines = { machines: [{ id: 'demo', name: 'Demo', host: 'demo.invalid', status: 'online', scope: { actions: true, containers: true, docker: true },
    snap: { ports: [], processes: [], containers: [box({ project: evil }), box({ id, name: evil }), box({ id: 'b'.repeat(64), name: 'db', project: 'my_app' })] } }] };
  context.setTab('machines');
  const view = context.HuntViews.machines;
  view.open('demo'); view.tab('containers');
  let menus = 0;
  for (const tab of ['containers', 'stacks']) {
    view.csub('tab', tab);
    await settle();
    const all = document.getElementById('machinesView').querySelectorAll('*');
    assert.ok(!all.some(el => el.getAttribute('onerror')), tab + ': no markup from a name');
    for (const el of all) {
      const click = el.getAttribute('onclick') || '';
      if (!click.includes('toggleActionsMenu')) continue;
      menus++;
      const [, menu] = click.match(/^event\.stopPropagation\(\);toggleActionsMenu\('([\w-]+)',this\)$/) || assert.fail(click);
      assert.ok(document.getElementById('menu-' + menu), 'the button still finds its menu');
    }
  }
  assert.ok(menus >= 4, `${menus} menus`);
});

test('copied kubectl commands hold a hostile pod name as one word', async () => {
  const { context } = dashboard();
  const copied = [];
  context.copyText = t => copied.push(t);
  const c = { id: 'a', name: 'x', state: 'running', k8s: { pod: 'web; echo PWNED #', container: 'app$(id)', namespace: 'default' } };
  context.Hunt.sourceData.containers = { available: true, k8sContext: 'orbstack', containers: [c] };
  for (const b of context.HuntViews.containers.bulk([{ kind: 'container', raw: c }]).filter(b => b && b.label.startsWith('Copy'))) await b.run();
  assert.equal(copied.length, 2);
  for (const t of copied) assert.ok(t.includes(`'web; echo PWNED #'`), t);
  assert.ok(copied[0].includes(`'app$(id)'`), copied[0]);
});

test('the server hears when the window is covered, and again on a new socket', () => {
  const { context, document } = dashboard();
  const sockets = connectDashboard(context);
  const says = hidden => ({ type: 'hidden', hidden });
  sockets[0].onopen();
  assert.deepEqual(sockets[0].sent, [], 'in view is the default');
  document.hidden = true;
  document.dispatchEvent(new context.CustomEvent('visibilitychange'));
  document.hidden = false;
  document.dispatchEvent(new context.CustomEvent('visibilitychange'));
  assert.deepEqual(sockets[0].sent, [says(true), says(false)]);
  document.hidden = true;
  context.connectWebSocket();
  sockets[1].onopen();
  assert.deepEqual(sockets[1].sent, [says(true)]);
});

test('socket routes snapshots and updates, shows disconnect and reconnects after 2s', () => {
  const { context, document, timers } = dashboard();
  const sockets = connectDashboard(context), socket = sockets[0];
  assert.equal(socket.url, 'wss://demo.test:1234');
  const events = [];
  document.addEventListener('hunt:source', e => events.push(e.detail));
  context.setTab('sessions');
  context.HuntViews.sessions.render = fromData => events.push(fromData);
  socket.onmessage({ data: '{' });
  socket.receive({ type: 'source', id: 'apps', data: { count: 3 } });
  socket.receive({ type: 'source', id: 'sessions', data: { count: 4 } });
  assert.deepEqual(events, ['apps', true, 'sessions']);
  assert.equal(context.Hunt.sourceData.sessions.count, 4);
  socket.receive({ type: 'ports', ports: [{ port: 3000 }] });
  assert.equal(context.Hunt.portCount(), 1);
  socket.receive({ type: 'update', state: 'ready', latest: '2.0' });
  assert.equal(document.getElementById('updateBadge').textContent, 'Restart to update to 2.0');
  socket.onerror();
  assert.equal(document.getElementById('offlineBadge').style.display, '');
  const retries = [...timers.values()].filter(t => t.type === 'timeout' && t.delay === 2000);
  assert.equal(retries.length, 1);
  retries[0].fn();
  assert.equal(sockets.length, 2);
  sockets[1].onopen();
  assert.equal(document.getElementById('offlineBadge').style.display, 'none');
});

test('terminal replaces the previous session, ignores stale output and closes on detach', () => {
  const { context, document } = dashboard();
  const [socket] = connectDashboard(context), terms = [];
  const modal = document.getElementById('termModal');
  modal.style.display = 'none';
  document.getElementById('termBox').clientHeight = 216;
  context.Terminal = class {
    constructor(options) {
      this.options = options; this.output = [];
      this._core = { _renderService: { dimensions: { css: { cell: { width: 8, height: 10 } } } } };
      terms.push(this);
    }
    open(box) { this.box = box; }
    focus() {}
    resize(cols, rows) { Object.assign(this, { cols, rows }); }
    onData(fn) { this.input = fn; }
    onResize(fn) { this.resized = fn; }
    write(data) { this.output.push(data); }
    dispose() { this.disposed = true; }
  };
  context.getComputedStyle = () => ({ getPropertyValue: token => ' ' + token });
  context.openSession({ id: 'one' }, 'First');
  assert.deepEqual({ ...terms[0].options.theme }, {
    background: '--bg-deep', foreground: '--text', cursor: '--accent',
    selectionBackground: '--accent', selectionForeground: '--on-accent',
  });
  terms[0].input('x');
  terms[0].resized({ cols: 100, rows: 40 });
  context.openSession({ id: 'two' }, 'Second', 'machines');
  assert.deepEqual(socket.sent, [
    { type: 'term-open', gen: 1, source: 'sessions', params: { id: 'one' }, cols: 48, rows: 20 },
    { type: 'term-in', data: 'x' }, { type: 'term-resize', cols: 100, rows: 40 }, { type: 'term-close' },
    { type: 'term-open', gen: 2, source: 'machines', params: { id: 'two' }, cols: 48, rows: 20 },
  ]);
  assert.ok(terms[0].disposed);
  socket.receive({ type: 'term-out', gen: 1, data: 'old' });
  socket.receive({ type: 'term-out', gen: 2, data: 'new' });
  assert.deepEqual(terms[1].output, ['new']);
  socket.receive({ type: 'term-exit', gen: 2, reason: 'Ended', code: 255 });
  assert.equal(terms[1].options.disableStdin, true);
  assert.match(terms[1].output.join(''), /exit code 255.*SSH may/s);
  assert.equal(modal.style.display, 'flex');
  socket.receive({ type: 'term-exit', gen: 2, reason: 'Detached' });
  assert.equal(modal.style.display, 'none');
  assert.ok(terms[1].disposed);
  assert.deepEqual(socket.sent.at(-1), { type: 'term-close' });
});

test('settings show the in-app terminal selected for the previous server value', async () => {
  const { context, document, replies } = dashboard();
  replies.set('/api/settings', { tmuxOpen: 'devdock' });
  await context.openSettings();
  assert.equal(document.getElementById('tmuxOpen').value, 'hunt');
});

test('settings load populates the modal and a change saves typed preferences', async () => {
  const { context, document, replies } = dashboard();
  const el = id => document.getElementById(id);
  replies.set('/api/settings', { hiddenTabs: ['jobs'], groupingDepth: 3, notifications: false, tmuxOpen: 'terminal' });
  replies.set('/api/editors', ['Code']);
  await context.openSettings();
  assert.equal(el('settingsModal').style.display, 'block');
  assert.equal(el('groupingDepth').value, '3');
  assert.equal(el('tmuxOpen').value, 'terminal');
  assert.equal(el('autoUpdateToggle').checked, true);
  const requests = [], fetch = context.fetch;
  context.fetch = (url, opts) => { requests.push([url, opts]); return fetch(url, opts); };
  el('usageDays').value = '7';
  el('settingsModal').dispatchEvent({ type: 'change', target: el('usageDays') });
  await settle();
  const [url, opts] = requests[0], body = JSON.parse(opts.body);
  assert.equal(url, '/api/settings');
  assert.equal(opts.method, 'PUT');
  assert.deepEqual([body.usageDays, body.groupingDepth, body.notifications, body.hiddenTabs], [7, 3, false, ['jobs']]);
  assert.equal(document.documentElement.dataset.tabs, 'both');
  assert.ok(requests.some(([path]) => path === '/api/ports'));
  el('modalClose').dispatchEvent({ type: 'click' });
  assert.equal(el('settingsModal').style.display, 'none');
});

test('tab switches notify leave before rendering and enter afterwards', () => {
  const { context, document } = dashboard();
  const calls = [];
  for (const event of ['leave', 'enter']) {
    document.addEventListener('hunt:' + event, e => calls.push([event, e.detail]));
  }
  context.HuntViews.servers.leave = () => calls.push(['hook', 'servers']);
  context.HuntViews.sessions.render = () => calls.push(['render', 'sessions']);
  context.setTab('sessions');
  context.setTab('sessions');
  assert.deepEqual(calls, [
    ['leave', 'servers'], ['hook', 'servers'], ['render', 'sessions'], ['enter', 'sessions'], ['render', 'sessions'],
  ]);
});

test('Jobs new-job button keeps the exact icon markup', () => {
  const { context, document } = dashboard();
  context.Hunt.sourceData.jobs = { jobs: [] };
  context.setTab('jobs');
  const tools = document.getElementById('viewTools').firstChild._parentHTML;
  assert.match(tools, /^<button class="btn-cancel jobs-recipes" onclick="HuntRecipes\.open\(\)">.*?Recipes<\/button>/);
  assert.equal(tools.slice(tools.indexOf('</button>') + 9),
    '<button class="btn-primary madd-icon" title="New job" aria-label="New job" onclick="HuntViews.jobs.create()"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12h14"/></svg></button>');
});

test('palette changes apply live and save independently of theme', async () => {
  const { context, document, replies } = dashboard();
  replies.set('/api/settings', { theme: 'light', palette: 'hunt' });
  await context.openSettings();
  const radios = document.querySelectorAll('input[name="palette"]');
  assert.deepEqual(radios.map(input => input.value), ['hunt', 'clay']);
  assert.equal(radios.find(input => input.checked).value, 'hunt');
  context.applyAppearance('light', 'unknown');
  assert.equal(document.documentElement.getAttribute('data-palette'), 'hunt');
  const writes = [];
  context.fetch = async (path, opts) => {
    assert.equal(path, '/api/settings');
    assert.equal(opts.method, 'PUT');
    writes.push(JSON.parse(opts.body));
    return { ok: true };
  };
  const clay = radios.find(input => input.value === 'clay');
  let stopped = false;
  document.getElementById('appearancePane').dispatchEvent({
    type: 'change', target: clay, stopPropagation() { stopped = true; },
  });
  assert.ok(stopped);
  assert.equal(document.documentElement.getAttribute('data-palette'), 'clay');
  assert.equal(document.documentElement.getAttribute('data-theme'), 'light');
  await settle();
  assert.deepEqual(writes, [{ palette: 'clay' }]);
  context.applyAppearance('dark', document.documentElement.dataset.palette);
  assert.equal(document.documentElement.getAttribute('data-palette'), 'clay');
});

test('failed appearance writes restore confirmed values and preserve later previews', async () => {
  const { context, document, run } = dashboard();
  const root = document.documentElement;
  const theme = document.getElementById('appearanceTheme');
  const palette = () => document.querySelectorAll('input[name="palette"]').find(i => i.checked).value;
  context.applyAppearance('system', 'hunt');
  const responses = [false, true, false];
  context.fetch = async () => ({ ok: responses.shift() });
  const first = context.saveAppearance('theme', 'light');
  context.saveAppearance('palette', 'clay');
  const last = context.saveAppearance('theme', 'dark');
  await first;
  assert.deepEqual([theme.value, palette()], ['dark', 'clay']);
  await last;
  assert.deepEqual([theme.value, palette()], ['system', 'clay']);
  assert.deepEqual([root.dataset.theme, root.dataset.palette], ['dark', 'clay']);
  assert.equal(run('currentSettings.theme'), 'system');
  assert.equal(run('currentSettings.palette'), 'clay');
  context.fetch = async () => { throw new Error('offline'); };
  await context.saveAppearance('palette', 'hunt');
  assert.equal(root.dataset.palette, 'clay');
  assert.equal(palette(), 'clay');
  assert.equal(run('currentSettings.palette'), 'clay');
  assert.equal(document.querySelector('.toast-warn').textContent, 'Could not save appearance');
});

test('opening Settings keeps newer appearance across overlapping GET and PUT requests', async () => {
  for (const order of ['get-first', 'put-first', 'put-still-pending']) {
    const { context, document, run } = dashboard();
    const fetch = context.fetch;
    let finishGet, finishPut;
    context.fetch = async (url, opts) => {
      if (url !== '/api/settings') return fetch(url, opts);
      if (opts?.method === 'PUT') return new Promise(resolve => { finishPut = () => resolve({ ok: true }); });
      return { json: () => new Promise(resolve => {
        finishGet = () => resolve({ theme: 'dark', palette: 'hunt', groupingDepth: 3 });
      }) };
    };
    let open, save;
    if (order === 'get-first') open = context.openSettings();
    save = context.saveAppearance('palette', 'clay');
    open ??= context.openSettings();
    await settle();
    if (order !== 'put-still-pending') { finishPut(); await save; }
    finishGet();
    await open;
    assert.equal(document.querySelector('input[value="clay"]').checked, true, order);
    assert.equal(document.documentElement.dataset.palette, 'clay', order);
    assert.equal(run('currentSettings.palette'), 'clay', order);
    assert.equal(run('currentSettings.groupingDepth'), 3);
    if (order === 'put-still-pending') { finishPut(); await save; }
  }
});

test('header cycles all saved preferences and keeps the Settings select in sync', async () => {
  const { context, document, run } = dashboard();
  context.displayAppearance({ theme: 'system', palette: 'clay' });
  const toggle = document.getElementById('themeToggle');
  const writes = [];
  context.fetch = async (_, options) => { writes.push(JSON.parse(options.body)); return { ok: true }; };
  for (const [theme, next] of [['dark', 'light'], ['light', 'system'], ['system', 'dark']]) {
    toggle.dispatchEvent({ type: 'click' });
    assert.equal(document.getElementById('appearanceTheme').value, theme);
    assert.equal(run('currentSettings.theme'), theme);
    assert.equal(toggle.getAttribute('aria-label'), `Theme: ${theme}. Switch to ${next}`);
    await settle();
  }
  assert.deepEqual(writes, [{ theme: 'dark' }, { theme: 'light' }, { theme: 'system' }]);
  assert.equal(document.documentElement.dataset.palette, 'clay');
});

test('Uninstall brings back a minimized clean instead of doing nothing', async () => {
  const { context, document } = dashboard();
  const host = document.createElement('div');
  document.body.appendChild(host);
  context.sourceAction = async (_, action) => action === 'apps'
    ? { apps: [{ id: 'demo', name: 'Demo', bid: 'com.demo', size: 1, left: [] }], sandbox: true } : { fda: true };
  context.HuntUninstall.show(host);
  await settle();
  const sheet = document.createElement('div');
  sheet.className = 'st-review-ov min';
  const pill = document.createElement('button');
  pill.className = 'st-pill';
  let restored = 0;
  pill.click = () => restored++;
  document.body.appendChild(sheet);
  document.body.appendChild(pill);
  host.dispatchEvent({ type: 'click', target: host.querySelector('.un-go[data-un="review"]') });
  assert.equal(restored, 1);
});

test('a failed worktree listing is asked for once, not on every render', async () => {
  const { context, document } = dashboard();
  let asked = 0;
  context.sourceAction = async (_, action) => { if (action === 'worktrees') asked++; return null; };
  context.setTab('coding');
  context.HuntViews.coding.setFilter('worktrees');
  for (let i = 0; i < 5; i++) { await settle(); context.HuntViews.coding.render(); }
  assert.equal(asked, 1);
  assert.ok(document.querySelectorAll('.link-btn').some(b => /wtRefresh/.test(b.getAttribute('onclick') || '')), 'offers another try');
  context.HuntViews.coding.wtRefresh();
  await settle();
  assert.equal(asked, 2);
});

test('a worktree listing dropped by leaving mid-read is asked for again on return', async () => {
  const { context } = dashboard();
  let asked = 0;
  const list = { worktrees: Array.from({ length: 300 }, (_, i) => ({ path: `/r/w${i}`, repo: '/r', state: 'active', base: 'main', ahead: 1, keep: [] })) };
  context.sourceAction = async (_, action) => { if (action === 'worktrees') asked++; return list; };
  context.setTab('coding');
  context.HuntViews.coding.setFilter('worktrees');
  await settle();
  assert.equal(asked, 1);
  context.setTab('servers'); // too long a list to keep
  context.setTab('coding');
  await settle();
  assert.equal(asked, 2);
});
