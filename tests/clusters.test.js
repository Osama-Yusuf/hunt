const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { runDashboardScript } = require('./helpers/dashboard');

const read = f => fs.readFileSync(path.join(__dirname, '../public/js', f), 'utf8');
function load(answers = {}) {
  const sent = [], toasts = [], clicks = [], view = { html: '', addEventListener() {}, querySelector: () => null };
  const ctx = {
    Hunt: { tab: 'containers', sourceData: { k8s: { kubectl: true, contexts: [{ name: 'prod' }] }, containers: { available: true, containers: [] } } },
    HuntViews: {}, window: { addEventListener() {} },
    document: { getElementById: id => id === 'containersView' ? view : id === 'searchInput' ? { value: '' } : {}, addEventListener: (type, fn) => type === 'click' && clicks.push(fn), querySelectorAll: () => [], querySelector: () => null, createElement: () => ({}) },
    localStorage: { getItem: () => null, setItem() {} }, sessionStorage: { getItem: () => null, setItem() {} },
    sourceAction: async (src, action, body, onError) => { sent.push([action, body]); const a = answers[action]; const r = typeof a === 'function' ? a(body) : a; if (r?.throws) { onError?.(r.throws); return null; } return r || {}; },
    esc: s => String(s ?? ''), viewIcon: () => '<svg></svg>', skeleton: () => 'SKELETON', timeAgo: () => 'now', setViewResult() {}, closeAllMenus() {}, showToast: m => toasts.push(m),
    emptyHero: o => `HERO ${o.title} ${o.act || ''}`, confirmDialog: async () => ctx.typed, setTimeout: fn => setImmediate(fn), clearTimeout() {}, setInterval() {}, clearInterval() {},
  };
  ctx.window.HuntViews = ctx.HuntViews;
  const src = `${read('rowmenu.js')}\n${read('views/containers.js')}\n${read('views/clusters.js')}\nif (typeof window !== 'undefined') { globalThis.HuntClusters = window.HuntClusters; }`;
  runDashboardScript(src, ctx);
  const click = (kc, c) => { for (const fn of clicks) fn({ target: { closest: s => s === '[data-kc]' ? { dataset: { kc, c } } : null } }); };
  return { ctx, click, sent, toasts, view, k: ctx.window.HuntClusters, v: ctx.HuntViews.containers };
}
const settle = async () => { for (let i = 0; i < 30; i++) await new Promise(r => setImmediate(r)); };
const dev = { tool: 'kind', name: 'dev', context: 'kind-dev', nodes: 1, state: 'running', linked: true };
const overview = (over = {}) => ({ clusters: [dev], tools: { kind: true, k3d: false, minikube: false, orbstack: true }, engine: { name: 'OrbStack', cpus: 8, memory: 2 ** 34 }, versions: {}, job: null, current: 'prod', ...over });

test('what is installed is recommended before anything that needs an install', () => {
  const { k } = load();
  const best = tools => k.recommend({ tools })[0];
  assert.equal(best({ kind: true, k3d: true, orbstack: true }), 'kind');
  assert.equal(best({ k3d: true, orbstack: true }), 'k3d');
  assert.equal(best({ orbstack: true }), 'orbstack');
  assert.equal(best({ minikube: true }), 'minikube');
  assert.equal(best({}), 'kind');
  assert.equal(k.freeName({ clusters: [{ name: 'dev' }, { name: 'dev-2' }] }), 'dev-3');
});

test('no kubectl or no context leads to a first cluster, not to an error', async () => {
  for (const k8s of [{ kubectl: false }, { kubectl: true, contexts: [], none: true, fail: { kind: 'config', title: 'Kubeconfig problem', detail: 'No contexts' } }]) {
    const t = load({ clusters: overview() });
    t.ctx.Hunt.sourceData.k8s = k8s;
    t.v.setMode('k8s'); await settle();
    assert.match(t.view.html, /HERO Run Kubernetes on this Mac New cluster/);
    assert.match(t.view.html, />Docker</, 'the way back to Docker stays');
    assert.doesNotMatch(t.view.html, /Kubeconfig problem/);
  }
});

test('only this Mac\'s clusters can be managed, and delete needs the typed name', async () => {
  const t = load({ clusters: overview({ clusters: [dev, { tool: 'orbstack', name: 'orbstack', context: 'orbstack', nodes: 1, state: 'running', linked: true }] }), clusterDelete: { job: { id: 1, op: 'delete', tool: 'kind', name: 'dev', state: 'done', steps: ['x'], at: 1 } } });
  t.ctx.Hunt.tab = 'containers';
  t.v.setMode('k8s');
  t.k.open(); await settle();
  assert.match(t.view.html, /data-kc="delete" data-c="kind\/dev"/);
  assert.doesNotMatch(t.view.html, /data-c="orbstack\/orbstack">[^<]*<svg><\/svg>Delete/, 'OrbStack looks after its own');
  for (const typed of [null, 'Dev', 'dev']) { t.ctx.typed = typed; t.click('delete', 'kind/dev'); await settle(); }
  assert.deepEqual(t.sent.filter(([a]) => a === 'clusterDelete').map(([, b]) => ({ ...b })), [{ tool: 'kind', name: 'dev', confirm: 'dev' }], 'cancelled and mistyped send nothing');
  assert.doesNotMatch(t.view.html, /prod<\/b>/, 'a context is not a cluster row');
});

test('a running job shows its step, its live line and Cancel', async () => {
  const t = load({ clusters: overview({ job: { id: 7, op: 'create', tool: 'kind', name: 'dev', state: 'running', steps: ['Download Kubernetes', 'Prepare the nodes'], at: 0, detail: '12 MiB of 400 MiB', log: ['pulling'] } }), clusterJob: () => new Promise(() => {}) });
  t.v.setMode('k8s');
  t.k.open(); await settle();
  assert.match(t.view.html, /Creating dev<\/b><span>Download Kubernetes · 12 MiB of 400 MiB/);
  assert.match(t.view.html, /data-kc="cancel"/);
  await t.k.create();
  assert.match(t.toasts.at(-1), /Still creating dev/, 'one at a time');
});
