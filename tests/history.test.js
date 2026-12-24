const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

// history.js with a page of its own: the elements it asks for by id, and what it fetched
function load() {
  const els = {}, sent = [];
  const element = () => ({ style: {}, dataset: {}, value: '', children: [], classList: { add() {}, remove() {}, toggle() {}, contains: () => false },
    addEventListener() {}, querySelectorAll: () => [], appendChild(x) { this.children.push(x); } });
  const context = {
    document: { getElementById: id => els[id] ||= element(), createElement: element, querySelectorAll: () => [], addEventListener() {}, body: element() },
    window: {}, RUNTIME_ICONS: {}, setTimeout() {}, console, applyAppearance() {}, placeMenu() {}, menuKey() {},
    confirmDialog: async () => true,
    fetch: async (url, options) => { if (options) sent.push([options.method, url]); return { ok: true, json: async () => ({}) }; },
  };
  vm.runInNewContext(fs.readFileSync('public/js/history.js', 'utf8'), context);
  const entry = scriptPath => ({ port: 3000, stopped: true, pathExists: true, scriptPath, runtime: 'node', runtimeName: 'Node.js' });
  context.rows = [entry('/code/shop'), entry('/code/my blog')];
  return { sent, run: code => vm.runInNewContext(code, context) };
}

test('two folders on one port keep their own menus', async () => {
  const { sent, run } = load();
  await new Promise(setImmediate); // its first load
  const ids = run(`runtimeFilter = document.getElementById('runtimeFilter'); runtimeFilter.value = 'all'; statusFilter = 'all';
    allEntries = rows; renderTable(); document.getElementById('tableBody').children.map(r => [/toggleMenu\\('([^']+)'/.exec(r.innerHTML)[1], /id="hmenu-([^"]+)"/.exec(r.innerHTML)[1]])`);
  assert.equal(ids.length, 2);
  for (const [opens, menu] of ids) assert.equal(opens, menu);
  assert.notEqual(ids[0][0], ids[1][0]);
  await run(`removeFromHistory(3000, '/code/my blog')`);
  assert.deepEqual(sent, [['DELETE', '/api/history/3000?path=%2Fcode%2Fmy%20blog']]);
});
