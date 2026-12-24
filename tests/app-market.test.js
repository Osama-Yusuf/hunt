// Browse apps: the catalog the page draws, and an install followed to its end (js/views/app-market.js)
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');
const root = path.join(__dirname, '..');
const { runDashboardScript } = require('./helpers/dashboard');
const src = fs.readFileSync(path.join(root, 'public/js/views/app-market.js'), 'utf8');
const apps = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri/src/sources/containers/apps/catalog.json'), 'utf8'));
const vendor = name => JSON.parse(zlib.gunzipSync(fs.readFileSync(path.join(root, 'public/vendor', name + '.gz'))));
const PLAN = { name: 'gitea', reuse: false, ports: [{ key: 'PORT', label: 'Web port', value: 3002, error: null }], asks: [], network: false, compose: 'services:', env: '', folder: '/x', images: ['a'], size: 73, problem: null };

// the page with a stand-in server and gallery
function load(answers) {
  const sent = [];
  const ctx = {
    fetch: async url => ({ json: async () => vendor(path.basename(url)) }),
    sourceAction: async (_, name, params, onError) => {
      sent.push([name, params]);
      const a = answers[name], r = typeof a === 'function' ? a(params) : a;
      if (r instanceof Error) { onError(r.message); return null; }
      return r ?? {};
    },
    closeAllMenus() {}, showToast() {}, tildify: p => p, setTimeout: f => setTimeout(f, 0), clearTimeout,
    document: { getElementById: () => null, querySelector: () => null },
    HuntGallery: { open: o => { ctx.shop = o; return { update() {} }; } },
  };
  ctx.window = ctx;
  runDashboardScript(src, ctx);
  return { ctx, sent };
}
const base = { apps: { apps, installed: [], docker: null }, appPlan: PLAN };

test('every app has a logo, a colour and a category on the shelf', async () => {
  const { ctx } = load(base);
  await ctx.AppMarket.open();
  const { items, categories, featured } = ctx.shop;
  assert.equal(items.length, apps.length);
  for (const i of items) {
    assert.ok(i.icon.startsWith('<svg'), `${i.id} has no logo`);
    assert.match(i.tint, /^#[0-9A-F]{6}$/i, i.id);
    assert.ok(categories.some(c => c.id === i.category), i.id);
  }
  for (const f of featured) assert.ok(items.some(i => i.id === f), f);
});

test('the logo file holds exactly the catalog’s brands, each drawn as in the full set', () => {
  const all = Object.fromEntries(vendor('icons.json').map(i => [i[0], i[3]])), own = Object.fromEntries(vendor('app-icons.json'));
  assert.deepEqual(own, Object.fromEntries(apps.filter(a => a.icon).map(a => [a.icon, all[a.icon]])));
  assert.ok(Object.values(own).every(Boolean));
});

const form = { elements: { network: { value: '' }, name: { value: 'gitea' } }, querySelectorAll: () => [] };
async function run(answers, signal = new AbortController().signal, steps = []) {
  const x = load({ ...base, appInstall: { name: 'gitea', id: 'a1' }, ...answers });
  await x.ctx.AppMarket.open();
  const page = await x.ctx.shop.onPick({ id: 'gitea' });
  return { ...x, steps, end: page.primary.run(form, (t, f) => steps.push([t, f]), signal) };
}

test('an install reports its steps and ends with a link and the login', async () => {
  const going = [{ state: 'running', text: 'Downloading', fraction: .2 }, { state: 'done', result: { ready: true, url: 'http://localhost:3002', user: 'me', secret: 'Password', notes: ['Hello.'] } }];
  const { end, steps, sent } = await run({ appProgress: () => going.shift() });
  const r = await end;
  assert.deepEqual(steps, [['Downloading', .2]]);
  assert.match(r.title, /is running/);
  assert.match(r.text, /localhost:3002.*Log in as me\. Hello\./);
  assert.deepEqual({ ...r.main }, { label: 'Open Gitea', href: 'http://localhost:3002' });
  assert.ok(!sent.some(([n]) => n === 'appSecrets'), 'the password stays on the server until asked for');
});

test('an app that has not answered yet gets no Open button', async () => {
  const { end } = await run({ appProgress: { state: 'done', result: { ready: false, url: 'http://localhost:3002', notes: [] } } });
  const r = await end;
  assert.match(r.title, /still starting/);
  assert.ok(!r.main);
});

test('Cancel stops the server side and waits for it to clean up', async () => {
  const ac = new AbortController();
  let cancelled = false, after = 0;
  const { end } = await run({ appCancel: () => { cancelled = true; }, appProgress: () => {
    if (!cancelled) { ac.abort(new Error('stop')); return { state: 'running', text: 'Downloading', fraction: 0 }; }
    return ++after < 3 ? { state: 'running', text: 'Cleaning up', fraction: 1 } : { state: 'cancelled', error: '' };
  } }, ac.signal);
  await assert.rejects(end, /stop/);
  assert.equal(after, 3);
});

test('a failed install throws what went wrong', async () => {
  const { end } = await run({ appProgress: { state: 'failed', error: 'no space left' } });
  await assert.rejects(end, /no space left/);
});

test('kept data that was deleted since is not promised', async () => {
  const x = load({ ...base, appPlan: { ...PLAN, reuse: true, lost: ['data'] } });
  await x.ctx.AppMarket.open();
  const { html } = await x.ctx.shop.onPick({ id: 'gitea' });
  assert.match(html, /old data is gone.*data\. /);
  assert.doesNotMatch(html, /still here/);
});

test('without Docker the page says how to get it, and offers no Install', async () => {
  const { ctx } = load({ ...base, apps: { apps, installed: [], docker: { kind: 'missing', reason: "Docker isn't installed" } } });
  await ctx.AppMarket.open();
  const page = await ctx.shop.onPick({ id: 'redis' });
  assert.match(page.html, /Docker isn/);
  assert.match(page.html, /brew install orbstack/);
  assert.equal(page.primary, undefined);
});
