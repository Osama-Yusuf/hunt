const test = require('node:test'), assert = require('node:assert'), vm = require('node:vm');
const { readFileSync } = require('node:fs'), { join } = require('node:path');

// the tab with a page that only keeps what's written to it
async function tab(machine, answer) {
  const on = {}, slot = { isConnected: true, offsetParent: {}, clientWidth: 900, querySelector: () => null, querySelectorAll: () => [], addEventListener: (t, f) => { on[t] = f; }, set html(v) { this.text = v; } };
  const calls = [], w = {
    viewIcon: () => '', emptyHero: o => o.title, esc: s => String(s).replace(/</g, '&lt;').replace(/"/g, '&quot;'), timeAgo: () => 'just now', localStorage: { getItem: () => null, setItem() {} },
    document: { addEventListener() {} }, ResizeObserver: class { observe() {} disconnect() {} }, setTimeout: f => { w.tick = f; return 1; }, clearTimeout() {}, showToast() {},
    HuntDiskLayout: { sunLayout: l => (l.kids || []).map(k => ({ depth: 1, node: k, fill: '#000', path: k.rest == null && !k.v ? `${l.path === '/' ? '' : l.path}/${k.n}` : null })) },
    sourceAction: async (...a) => { calls.push(a); return answer; }, confirmDialog: async () => true, openSession: (...a) => calls.push(['open', ...a]),
  };
  w.window = w;
  vm.runInNewContext(readFileSync(join(__dirname, '../public/js/views/machine-disk.js'), 'utf8'), w);
  w.HuntMachineDisk.mount(slot, machine, n => `${n}B`);
  await new Promise(setImmediate);
  const press = async data => { on.click({ target: { closest: () => ({ dataset: data }) } }); await new Promise(setImmediate); };
  const redraw = async () => { w.HuntMachineDisk.mount(slot, machine, n => `${n}B`); await new Promise(setImmediate); };
  return { slot, calls, press, redraw, w };
}
const GB = 1e9;
const machine = (over = {}) => ({ id: 'a', name: 'box', host: 'box', status: 'online', scope: { containers: true, actions: true }, snap: { disks: [{ mount: '/', total: 100 * GB, used: 50 * GB }, { mount: 'C:', total: 1, used: 1 }], dockerDisk: { images: { reclaimable: 3 * GB } } }, ...over });
const tree = { n: '/', s: 40 * GB, d: 1, kids: [{ n: 'var', s: 30 * GB, d: 1, kids: [{ n: 'log', s: 2 * GB, d: 1, kids: [{ n: 'journal', s: 2 * GB, d: 1 }] }, { n: '<b>"x', s: GB }] }, { n: 'Smaller items', s: 10 * GB, rest: 1 }] };
const done = { running: false, mount: '/', started: 5, files: 9, tree, at: 1, denied: 0, root: true };

test('what no folder accounts for has a row of its own', async () => {
  const { slot } = await tab(machine(), done);
  assert.match(slot.text, /Not counted[\s\S]*?10000000000B/);
  assert.doesNotMatch(slot.text, /C:/, 'a disk du has no path for');
});

test('opening a folder escapes its names and leaves the disk alone', async () => {
  const { slot, press } = await tab(machine(), done);
  await press({ act: 'open', v: 'var' });
  assert.match(slot.text, /&lt;b>&quot;x/);
  assert.doesNotMatch(slot.text, /<b>"x|Not counted/);
});

test('cleanups show only for what is there, and only a name is sent', async () => {
  const { slot, calls, press } = await tab(machine(), done);
  assert.match(slot.text, /journalctl/);
  assert.doesNotMatch(slot.text, /apt-get|pacman/);
  assert.match(slot.text, /data-v="docker-prune-images"/);
  await press({ act: 'clean', v: 'journal' });
  assert.deepEqual({ ...calls.at(-1)[1] }, { id: 'a', kind: 'disk-clean', target: 'journal' });
  const watch = await tab(machine({ scope: { containers: true } }), done);
  assert.doesNotMatch(watch.slot.text, /docker-prune/, 'no button where the agent refuses actions');
});

test('a scan is followed again after its tab was out of sight', async () => {
  const { slot, calls, redraw, w } = await tab(machine(), { running: true, mount: '/', started: 5, files: 9 });
  slot.offsetParent = null; await w.tick();
  const before = calls.length;
  slot.offsetParent = {}; await redraw(); await redraw();
  assert.equal(calls.length, before + 1, 'asked once, not at every redraw');
});

test('an ssh problem is said in words', async () => {
  const { slot } = await tab(machine(), { running: false, mount: '/', started: 5, files: 0, error: 'SSH needs a key here' });
  assert.match(slot.text, /SSH needs a key here/);
  assert.match(slot.text, /See what fills it/);
});
