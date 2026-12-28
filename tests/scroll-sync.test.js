const test = require('node:test');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const source = require('node:fs').readFileSync(require('node:path').join(__dirname, '../public/js/scroll-sync.js'), 'utf8');

function page(platform = 'MacIntel', height = 900) {
  const on = {}, timers = new Map(), frames = [], went = [];
  let id = 0;
  const w = {
    navigator: { platform }, document: { documentElement: { scrollHeight: height } }, innerHeight: 560, scrollX: 0, scrollY: 0,
    addEventListener: (type, fn) => { on[type] = fn; },
    setTimeout: (fn, ms) => { timers.set(++id, { fn, ms }); return id; }, clearTimeout: n => timers.delete(n),
    requestAnimationFrame: fn => frames.push(fn),
    scrollTo: (x, y) => { went.push(y); w.scrollY = y; on.scroll(); },
  };
  w.window = w;
  vm.runInNewContext(source, w);
  return { w, on, timers, went, frame: () => frames.splice(0).forEach(f => f()) };
}

test('after a scroll the page goes to where it is, without counting that as another scroll', () => {
  const p = page();
  p.w.scrollY = 200;
  p.on.wheel(); p.on.scroll();
  assert.deepEqual([...p.timers.values()].map(t => t.ms), [150, 500, 1100], 'only the last scroll counts');
  const before = [...p.timers.keys()];
  p.timers.get(before[0]).fn();
  assert.deepEqual(p.went, [199, 200]);
  assert.deepEqual([...p.timers.keys()], before, 'its own scrolling starts nothing');
  assert.equal(p.w.scrollSettling, true);
  p.frame(); p.frame();
  assert.equal(p.w.scrollSettling, false);
});

test('a place past the end of a shorter tab comes back into it', () => {
  const p = page();
  p.w.scrollY = 482;
  p.on.scroll();
  [...p.timers.values()][0].fn();
  assert.equal(p.w.scrollY, 340);
});

test('a smooth scroll, or a key that may start one, gets its time', () => {
  for (const start of [p => p.w.scrollStarts(), p => p.on.keydown()]) {
    const p = page();
    p.on.scroll();
    const old = [...p.timers.keys()];
    start(p);
    assert.ok(old.every(id => !p.timers.has(id)));
    assert.equal(p.timers.size, 3);
  }
});

test('nothing to do on a page that fits, or away from the Mac', () => {
  const short = page('MacIntel', 560);
  short.on.wheel();
  [...short.timers.values()][0].fn();
  assert.deepEqual(short.went, []);
  assert.deepEqual(page('Win32').on, {});
});
