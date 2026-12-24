const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { runDashboardScript } = require('./helpers/dashboard');

const src = fs.readFileSync(path.join(__dirname, '../public/js/rowmenu.js'), 'utf8') + '\n' + fs.readFileSync(path.join(__dirname, '../public/js/views/containers.js'), 'utf8');
function load(over = {}) {
  const sent = [], listeners = {}, timers = new Map(), view = { html: '', addEventListener: (t, fn) => { (listeners['view:' + t] ||= []).push(fn); } };
  const searchInput = { value: '' };
  let nextId = 0;
  const ctx = {
    Hunt: { tab: 'containers', sourceData: { k8s: { kubectl: true, contexts: [{ name: 'a' }, { name: 'b' }] } } },
    HuntViews: {}, window: {},
    document: { visibilityState: 'visible', activeElement: null, getElementById: id => id === 'containersView' ? view : id === 'searchInput' ? searchInput : {}, addEventListener: (t, fn) => { (listeners[t] ||= []).push(fn); }, querySelectorAll: () => [], createElement: () => ({ set innerHTML(v) { this.html = v; }, querySelector: () => ({ focus() {} }) }) },
    localStorage: { getItem: () => null, setItem() {} },
    sourceAction: (src, action, body) => { sent.push([action, body]); return Promise.resolve(ctx.respond ? ctx.respond(action, body) : {}); },
    skeleton: () => '<div class="loading-skeleton"><div class="skeleton-bar"></div></div>', esc: s => String(s), timeAgo: () => '', setViewResult() {},
    setInterval: fn => { timers.set(++nextId, fn); return nextId; },
    setTimeout: fn => { timers.set(++nextId, fn); return nextId; },
    clearInterval: id => timers.delete(id), clearTimeout: id => timers.delete(id),
    ...over,
  };
  runDashboardScript(src, ctx);
  const fetches = () => sent.filter(s => s[0] === 'fetch').map(s => s[1]);
  const fire = (t, e) => (listeners[t] || []).forEach(fn => fn(e));
  return { ctx, v: ctx.HuntViews.containers, sent, fetches, fire, timers, view };
}

const tick = () => new Promise(r => setImmediate(r));
const ROWS = {
  pods: [{ name: 'web-1', phase: 'Running', ready: '1/1', restarts: 0, node: 'n1', owner: 'ReplicaSet/web-5d', age: '2026-01-01T00:00:00Z' }],
  services: [{ name: 'web', type: 'LoadBalancer', clusterIP: '10.0.0.1', externalIP: '1.2.3.4', ports: '443/TCP', selector: 'app=web', age: null }],
  jobs: [{ name: 'a', completions: '0/1', failed: true, start: '2026-01-01T00:00:00Z', end: '2026-01-01T00:01:00Z' }, { name: 'b', completions: '1/1', failed: false, start: null, end: '2026-01-01T00:00:00Z' }],
};
// a fetch answers with rows for the kind, context and namespace it asked for
const answer = (over = {}) => (action, b) => action === 'fetch' ? { kind: b.kind, context: b.context || 'a', namespace: b.namespace || 'default', namespaces: ['default', 'web'], rows: ROWS[b.kind] || [], at: Date.now(), ...over } : {};
async function open(over) { const t = load(); t.ctx.respond = answer(over); t.v.setMode('k8s'); await tick(); return t; }

test('kubectl runs once on opening Kubernetes mode, and nothing polls after', async () => {
  const { v, fetches, timers, sent, fire, ctx } = await open();
  assert.equal(JSON.stringify(fetches()), JSON.stringify([{ kind: 'pods', context: '', namespace: '' }]), 'the first fetch takes the kubeconfig default');
  assert.equal(sent.filter(s => s[0] === 'probe').length, 1);
  v.render(); v.render(); fire('visibilitychange');
  assert.equal(fetches().length, 1, 'renders and focus changes run nothing');
  assert.equal(timers.size, 0, 'no timer or poll after the first load');
  v.refreshK8s(); await tick();
  assert.equal(JSON.stringify(fetches().at(-1)), JSON.stringify({ kind: 'pods', context: 'a', namespace: 'default', refresh: true }), 'the page sends its own pick');
  ctx.Hunt.tab = 'jobs'; v.leave(); ctx.Hunt.tab = 'containers'; v.render();
  assert.equal(fetches().length, 2, 'fresh rows: coming back does not refetch');
});

test('a tab switch fetches only that type, once; a group remembers its type', async () => {
  const { v, fetches, view } = await open();
  v.setKind('services'); v.setKind('services'); await tick();
  v.setGroup('Cluster');
  assert.match(view.html, /skeleton-bar/, 'a type never fetched shows the skeleton');
  await tick();
  assert.deepEqual(fetches().map(f => f.kind), ['pods', 'services', 'nodes'], 'inactive types are never fetched');
  v.setGroup('Network');
  assert.equal(fetches().length, 3, 'cached services show without a fetch');
  assert.match(view.html, /10\.0\.0\.1/);
});

test('one column spec renders every type, with counts only for types fetched', async () => {
  const { v, view, ctx } = await open();
  assert.match(view.html, /Pods<span class="seg-n">1<\/span>/);
  assert.doesNotMatch(view.html, /Deployments<span class="seg-n">/, 'no count before a type is fetched');
  assert.ok(view.html.includes('data-key="k8s:pods:a/default/web-1"'), 'rows register for drag-select');
  assert.match(view.html, /ReplicaSet\/web-5d/, 'the owner line under the name');
  assert.equal(v.pick('k8s:pods:a/default/web-1').facts.node, 'n1');
  assert.equal(v.pick('k8s:pods:b/default/web-1'), null, 'a pick from another context drops out');
  v.setKind('services'); await tick();
  for (const h of ['Type', 'Cluster IP', 'External IP', 'Ports', 'Age']) assert.ok(view.html.includes(`>${h}</th>`), h);
  assert.match(view.html, /app=web/);
  ctx.respond = answer({ rows: [], fail: { kind: 'network', title: "Can't reach a", detail: 'dial tcp', hint: 'Check your VPN.', raw: 'dial tcp' } });
  v.refreshK8s(); await tick();
  assert.equal(view.html.match(/couldn't refresh: Can't reach a/g).length, 1, 'one stale banner over the cached rows');
});

const FAIL = {
  network: { kind: 'network', title: "Can't reach a", detail: 'Unable to connect to the server: dial tcp 10.0.0.1:443: i/o timeout', hint: 'Check your VPN. Private endpoints (like EKS) need it.', raw: 'E1207 noise\nUnable to connect' },
  auth: { kind: 'auth', title: "Couldn't sign in to a", detail: 'Token has expired', hint: 'Sign in again, then Retry.', raw: 'exec: executable aws failed' },
  forbidden: { kind: 'forbidden', title: 'No access', detail: 'pods is forbidden: User "x" cannot list', hint: 'Ask for RBAC access.', raw: 'forbidden' },
};
async function failing(f, contexts) {
  const t = load();
  if (contexts) t.ctx.Hunt.sourceData.k8s.contexts = contexts;
  t.ctx.respond = answer({ rows: [], fail: f });
  t.v.setMode('k8s'); await tick();
  return t;
}

test('a failed list with nothing cached draws the error card for its kind', async () => {
  let { view } = await failing(FAIL.network);
  assert.match(view.html, /k8s-fail k8s-fail-network/);
  assert.match(view.html, /Can't reach a/);
  assert.match(view.html, /Check your VPN/);
  assert.match(view.html, /<details class="k8s-fail-raw"[^>]*><summary>Show details<\/summary><pre>E1207 noise/);
  assert.match(view.html, /class="btn-primary k8s-retry"/);
  assert.match(view.html, /Switch context/);
  assert.doesNotMatch(view.html, /Copy login command/, 'login only for auth');
  ({ view } = await failing(FAIL.auth, [{ name: 'a', login: 'aws sso login --profile p' }, { name: 'b' }]));
  assert.match(view.html, /k8s-fail-auth/);
  assert.match(view.html, /data-v="aws sso login --profile p">.*Copy login command/);
  ({ view } = await failing(FAIL.auth));
  assert.doesNotMatch(view.html, /Copy login command/, 'no login when none can be inferred');
  ({ view } = await failing(FAIL.forbidden));
  assert.match(view.html, /You don't have access to Pods in default/);
  assert.match(view.html, /aria-label="Resource group/, 'the tabs stay usable');
  assert.doesNotMatch(view.html, /Switch context/);
});

test('a failed refresh keeps the cached rows dimmed under a stale banner', async () => {
  const { v, view, ctx } = await open();
  ctx.respond = answer({ rows: [], fail: FAIL.network });
  v.refreshK8s(); await tick();
  assert.match(view.html, /class="k8s-stale"/);
  assert.match(view.html, /Showing data from .* couldn't refresh: Can't reach a/);
  assert.match(view.html, /<div class="k8s-dim"><div class="scroll">.*web-1/s, 'old rows still there, dimmed');
  assert.doesNotMatch(view.html, /k8s-fail /, 'no full card over cached rows');
  ctx.respond = answer();
  v.refreshK8s(); await tick();
  assert.doesNotMatch(view.html, /k8s-stale/, 'a good refresh clears it');
});

test('Retry disables and spins while in flight, and never retries on its own', async () => {
  const { v, view, ctx, fetches, timers } = await failing(FAIL.network);
  let done; ctx.respond = () => new Promise(r => { done = r; });
  v.refreshK8s();
  assert.match(view.html, /k8s-retry spinning"[^>]*disabled/);
  done(answer({ rows: [], fail: FAIL.network })('fetch', { kind: 'pods' })); await tick();
  assert.doesNotMatch(view.html, /disabled/);
  assert.equal(fetches().length, 2);
  assert.equal(timers.size, 0, 'no automatic retry');
});

test('the context picker marks a context whose last fetch failed', async () => {
  const { v, view } = await failing(FAIL.network);
  const ul = { innerHTML: '', children: [] }, root = { dataset: { ssel: 'context' }, appendChild() {}, classList: { add() {}, remove() {} }, querySelector: q => q === 'ul' ? ul : { setAttribute() {}, focus() {}, remove() {} } };
  view.querySelector = sel => sel === '[data-ssel="context"]' ? root : null;
  v.pickContext(); // the card's Switch context
  assert.match(ul.innerHTML, /title="Can't reach a"><svg.*<span class="trunc">a<\/span><span class="k8s-dot"/);
  assert.doesNotMatch(ul.innerHTML, /trunc">b<\/span><span class="k8s-dot"/);
});

test('a refresh with rows on screen keeps them up; another window\'s pick never reaches this page', async () => {
  const { v, view, ctx } = await open();
  let release;
  ctx.respond = (a, b) => new Promise(r => { release = () => r(answer()(a, b)); });
  v.refreshK8s(); v.render();
  assert.doesNotMatch(view.html, /skeleton-bar/, 'a refresh keeps the rows up');
  assert.match(view.html, /web-1/);
  assert.match(view.html, /k8s-refresh spinning/, 'the spinner runs while a fetch is pending');
  ctx.Hunt.sourceData.k8s = { ...ctx.Hunt.sourceData.k8s, kind: 'nodes', context: 'b', rows: [] }; // the published source never carries rows
  v.render();
  assert.match(view.html, /web-1/);
  release(); await tick();
  assert.doesNotMatch(view.html, /k8s-refresh spinning/);
});

test('c and n open their picker, but not while typing, held, or under a dialog', async () => {
  const { ctx, fire, view } = await open();
  const opened = [];
  const btn = { setAttribute() {}, focus() {} };
  view.querySelector = sel => { const m = sel.match(/data-ssel="(\w+)"/); if (!m) return null; opened.push(m[1]);
    return { dataset: { ssel: m[1] }, classList: { add() {}, remove() {} }, appendChild() {}, contains: () => false, querySelector: q => q === '.ssel-btn' ? btn : q === 'ul' ? { children: [] } : null }; };
  const key = (k, target = { closest: () => null }, mods = {}) => fire('keydown', { key: k, target, preventDefault() {}, ...mods });
  key('c');
  assert.deepEqual(opened, ['context']);
  fire('mousedown', { target: {} });
  key('n');
  assert.deepEqual(opened, ['context', 'namespace']);
  fire('mousedown', { target: {} });
  key('c', { closest: s => s.includes('input') });
  key('n', undefined, { metaKey: true });
  key('c', undefined, { repeat: true });
  ctx.window.HuntSelection = { blocked: () => true };
  key('c');
  assert.equal(opened.length, 2, 'ignored in an input, with a modifier, on repeat or under an overlay');
});

test('pickers filter by what is typed, prefix matches first', () => {
  const { v } = load();
  const list = ['default', 'kube-system', 'web', 'web-staging', 'my-web'];
  assert.deepEqual([...v.comboFilter(list, '')], list);
  assert.deepEqual([...v.comboFilter(list, 'WEB')], ['web', 'web-staging', 'my-web']);
  assert.deepEqual([...v.comboFilter(list, 'zzz')], []);
  assert.deepEqual([...v.comboFilter(['web-a', 'my-web', 'web'], 'web')], ['web', 'web-a', 'my-web'], 'an exact match ranks first');
});

test('Jobs rows register for drag-select', () => {
  const sel = fs.readFileSync(path.join(__dirname, '../public/js/selection.js'), 'utf8');
  assert.match(sel, /jobs: '#jobsView'/);
  const jsrc = fs.readFileSync(path.join(__dirname, '../public/js/rowmenu.js'), 'utf8') + '\n' + fs.readFileSync(path.join(__dirname, '../public/js/views/jobs.js'), 'utf8');
  const c = { Hunt: { sourceData: { jobs: { jobs: [{ id: 'u:a', kind: 'launchd', scope: 'user', label: 'com.me.a', program: '/bin/a', loaded: true }, { id: 'd:b', kind: 'launchd', scope: 'daemon', label: 'com.x.b' }] } } }, HuntViews: {}, localStorage: { getItem: () => null } };
  runDashboardScript(jsrc, c);
  const j = c.HuntViews.jobs;
  assert.equal(j.pick('u:a').name, 'com.me.a');
  const acts = j.bulk([j.pick('u:a'), j.pick('d:b')]);
  assert.deepEqual([...acts.map(a => a.label)], ['Disable', 'Hide', 'Delete']);
  assert.equal(acts.note, 'Disable, Delete: 1 of your jobs');
  assert.deepEqual([...j.bulk([j.pick('d:b')]).map(a => a.label)], ['Hide'], 'system jobs get only Hide');
});


test('⌥← ⌥→ switch the group; ⌥1–9 numbers only the type tabs', async () => {
  const { fire, fetches, view } = await open();
  const alt = code => fire('keydown', { code, key: '', altKey: true, target: { closest: () => null }, preventDefault() {} });
  alt('ArrowRight'); await tick();
  assert.equal(fetches().at(-1).kind, 'services');
  alt('BracketLeft');
  alt('ArrowLeft'); await tick();
  assert.equal(fetches().at(-1).kind, 'nodes', 'wraps to Cluster');
  const n = fetches().length;
  fire('keydown', { code: 'ArrowRight', key: '', altKey: true, target: { closest: s => s.includes('input') }, preventDefault() {} });
  assert.equal(fetches().length, n, 'not while typing');
  const keys = fs.readFileSync(path.join(__dirname, '../public/js/keys.js'), 'utf8');
  assert.match(keys, /\.subtabs:not\(\.k8s-groups\) \[role="tab"\]/);
  assert.match(view.html, /class="subtabs k8s-groups"/);
});

test('search matches the cells as shown; a failed job reads Failed', async () => {
  const { ctx, v, view } = await open();
  v.setKind('jobs'); await tick();
  assert.match(view.html, /kpill-bad">Failed/);
  assert.match(view.html, />1m</, 'a fixed duration');
  ctx.document.getElementById('searchInput').value = 'failed';
  v.render();
  assert.ok(view.html.includes('data-key="k8s:jobs:a/default/a"') && !view.html.includes('data-key="k8s:jobs:a/default/b"'));
  ctx.document.getElementById('searchInput').value = 'false';
  v.render();
  assert.match(view.html, /No matches/, 'raw fields are not searched');
});

test('the n picker always has a focused search box that filters as you type', async () => {
  const { ctx, fire, view } = await open({ namespaces: ['default', 'web', 'kube-system'] });
  let focused = null;
  const input = { focus() { focused = input; } }, ul = { children: [], innerHTML: '' };
  ctx.document.createElement = () => ({ set innerHTML(v) { this.html = v; }, get innerHTML() { return this.html; }, querySelector: q => q === 'input' ? input : null });
  let pop;
  const root = { dataset: { ssel: 'namespace' }, classList: { add() {}, remove() {} }, appendChild(el) { pop = el; }, contains: () => true,
    querySelector: q => q === 'ul' ? ul : q === '.ssel-btn' ? { setAttribute() {}, focus() {} } : null };
  view.querySelector = sel => sel.includes('"namespace"') ? root : null;
  fire('keydown', { key: 'n', target: { closest: () => null }, preventDefault() {} });
  assert.match(pop.html, /class="ssel-search"/, 'search box with only 3 options');
  assert.equal(focused, input, 'focused on open');
  assert.equal((ul.innerHTML.match(/role="option"/g) || []).length, 3);
  input.value = 'kube';
  fire('view:input', { target: { value: 'kube', closest: s => s === '.ssel-search' ? {} : null } });
  assert.equal((ul.innerHTML.match(/role="option"/g) || []).length, 1);
  assert.match(ul.innerHTML, /kube-system/);
});

test('k8s row menus: read-only, logs for pods, no -n for nodes', () => {
  const { v } = load({ copyText() {} });
  const at = { context: 'prod', namespace: 'web' };
  const pod = v.kMenu('pods', { name: 'web-1' }, at, 0), node = v.kMenu('nodes', { name: 'n1' }, at, 1);
  assert.match(pod, /Copy name/);
  assert.match(pod, /kubectl --context prod -n web describe pod\/web-1/);
  assert.match(pod, /Logs in terminal/);
  assert.match(node, /kubectl --context prod describe node\/n1/);
  assert.doesNotMatch(node, /Logs in terminal| -n /);
  assert.doesNotMatch(pod + node, /delete|scale|Restart/i, 'no mutating actions');
});

test('a plain click on a row opens its detail; a drag does not', async () => {
  const { v, sent, fire, timers } = await open();
  const run = () => { const fns = [...timers.values()]; timers.clear(); fns.forEach(f => f()); };
  const row = { dataset: { kname: 'web-1' } };
  const target = { closest: sel => sel === 'tr.k8s-row' ? row : null };
  fire('view:mousedown', { clientX: 10, clientY: 10, target });
  fire('view:click', { clientX: 40, clientY: 12, target, detail: 1 }); run();
  assert.equal(v.detailOpen(), null, 'a drag selects, it does not open');
  fire('view:mousedown', { clientX: 10, clientY: 10, target });
  fire('view:click', { clientX: 11, clientY: 10, target, detail: 1 });
  fire('view:dblclick', {}); fire('view:click', { clientX: 11, clientY: 10, target, detail: 2 }); run();
  assert.equal(v.detailOpen(), null, 'a double-click selects text');
  fire('view:click', { clientX: 11, clientY: 10, target, detail: 1 });
  assert.equal(v.detailOpen(), null, 'not yet: a second click may follow');
  run();
  assert.equal(v.detailOpen().name, 'web-1');
  await tick();
  const asked = sent.filter(s => s[0] === 'object').map(s => s[1]);
  assert.deepEqual(JSON.parse(JSON.stringify(asked[0])), { context: 'a', namespace: 'default', kind: 'pods', name: 'web-1', view: 'overview' });
  v.closeDetail();
  assert.equal(v.detailOpen(), null);
});

test('a kubeconfig that fails to resolve shows the config card; notfound drops stale rows', async () => {
  const t = load();
  const cfg = { kind: 'config', title: 'Kubeconfig problem', detail: 'error loading config file', hint: 'Check ~/.kube/config', raw: 'error loading config file' };
  t.ctx.respond = (a, b) => a === 'fetch' ? { kind: b.kind, context: '', rows: [], at: Date.now(), fail: cfg } : {};
  t.v.setMode('k8s'); await tick();
  assert.match(t.view.html, /k8s-fail-config/);
  t.ctx.respond = answer(); t.v.refreshK8s(); await tick();
  assert.equal(t.fetches().at(-1).retry, true, 'Retry after a failure rereads the kubeconfig');
  t.v.refreshK8s(); await tick();
  assert.equal(t.fetches().at(-1).retry, undefined, 'a plain Refresh does not');
  assert.match(t.view.html, /web-1/, 'recovers');
  t.ctx.respond = answer({ rows: [], fail: { kind: 'notfound', title: 'Not found', detail: 'x', hint: '', raw: 'x' } });
  t.v.refreshK8s(); await tick();
  assert.match(t.view.html, /k8s-fail-notfound/);
  assert.doesNotMatch(t.view.html, /k8s-stale|web-1/);
});

test('the scan-level config card shows, and its Retry spins and disables', async () => {
  const t = load();
  Object.assign(t.ctx.Hunt.sourceData.k8s, { contexts: [], fail: { kind: 'config', title: 'Kubeconfig problem', detail: 'yaml: line 3', hint: 'Check', raw: 'error loading config\nyaml: line 3' } });
  let done; t.ctx.respond = () => new Promise(r => { done = r; });
  t.v.setMode('k8s');
  assert.match(t.view.html, /k8s-fail-config/);
  assert.match(t.view.html, /k8s-retry spinning"[^>]*disabled/);
  done({}); await tick();
});

test('answers without a structured fail still get a card; scan fails over rows get the banner', async () => {
  let t = load();
  t.ctx.respond = () => ({ error: 'kubectl not found' });
  t.v.setMode('k8s'); await tick();
  assert.match(t.view.html, /k8s-fail-kubectl_missing/);
  t = load();
  t.ctx.respond = () => undefined;
  t.v.setMode('k8s'); await tick();
  assert.match(t.view.html, /k8s-fail-other/);
  const o = await open();
  o.ctx.Hunt.sourceData.k8s.fail = { kind: 'config', title: 'Kubeconfig problem', detail: 'x', hint: '', raw: 'x' };
  o.v.render();
  assert.match(o.view.html, /couldn't refresh: Kubeconfig problem/);
  assert.match(o.view.html, /k8s-dim/);
});

test('a forbidden answer clears the context dot: the cluster is reachable', async () => {
  const { v, view, ctx } = await failing(FAIL.network);
  ctx.respond = answer({ rows: [], fail: FAIL.forbidden });
  v.refreshK8s(); await tick();
  const ul = { innerHTML: '', children: [] }, root = { dataset: { ssel: 'context' }, appendChild() {}, classList: { add() {}, remove() {} }, querySelector: q => q === 'ul' ? ul : { setAttribute() {}, focus() {}, remove() {} } };
  view.querySelector = sel => sel === '[data-ssel="context"]' ? root : null;
  v.pickContext();
  assert.doesNotMatch(ul.innerHTML, /k8s-dot/);
});

test('the Images total has a shared layer once, like docker system df', () => {
  const regions = () => ({ render: (el, html) => { el.html = html; }, list: () => '' });
  const image = (id, size, unique, containers) => ({ id, tags: [id], size, unique, containers });
  const none = { count: 0, size: 0 };
  const containers = { available: true, containers: [], stacks: [], volumes: [], imagesSize: 5.4e9, buildCache: { count: 0, size: 0 },
    images: [image('a', 1.8e9, 100, 0), image('b', 1.8e9, 100, 0), image('c', 3.6e9, 3.6e9, 1)], reclaimable: { containers: none, images: none, dangling: none, volumes: none, build: none } };
  const draw = hide => {
    const t = load({ Hunt: { tab: 'containers', sourceData: { k8s: { kubectl: false }, containers } }, Live: { regions }, emptyHero: () => '',
      HuntPatterns: { find: () => [], filter: (_, l) => l, on: () => null, html: () => '' } });
    t.ctx.HuntRow.hidden.drop = (_, l) => l.filter(x => x.id !== hide);
    t.v.render();
    return t.view.html.match(/title="Images · ([^"]*?)  /)[1];
  };
  assert.equal(draw(), '3 · 5.4 GB');
  assert.equal(draw('c'), '2 · 1.8 GB', 'hidden rows leave the total');
});

test('pod statuses keep their colours', async () => {
  const { view } = await open({ rows: ['Running', 'Init:CrashLoopBackOff', 'Init:Error', 'Error', 'ExitCode:3', 'Init:Signal:9', 'NotReady', 'SchedulingGated', 'Init:1/2', 'Completed', 'ExitCode:0'].map((phase, i) => ({ ...ROWS.pods[0], name: `p${i}`, phase })) });
  const tones = Object.fromEntries([...view.html.matchAll(/kpill-(\w+)">([^<]*)</g)].map(m => [m[2], m[1]]));
  assert.deepEqual(tones, { 'Running': 'ok', 'Init:CrashLoopBackOff': 'bad', 'Init:Error': 'bad', 'Error': 'bad', 'ExitCode:3': 'bad', 'Init:Signal:9': 'bad', 'NotReady': 'bad',
    'SchedulingGated': 'warn', 'Init:1/2': 'warn', 'Completed': 'muted', 'ExitCode:0': 'warn', '1/1': 'ok' });
});
