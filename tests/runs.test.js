const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { runDashboardScript } = require('./helpers/dashboard');

const read = f => fs.readFileSync(f, 'utf8');
function load(extra = {}) {
  const calls = [], toasts = [], logs = [];
  const context = {
    URLSearchParams, Hunt: { runs: [] }, document: { getElementById: () => null },
    timeAgo: () => '2m ago', tildify: p => p.replace('/Users/me', '~'), copyText() {},
    showToast: t => toasts.push(t), openLogs: (...a) => logs.push(a),
    sourceAction: async (source, action, params) => { calls.push([source, action, params]); return {}; }, ...extra,
  };
  context.window = context;
  runDashboardScript(read('public/js/rowmenu.js') + read('public/js/views/runs.js'), context);
  return { context, runs: context.HuntRuns, calls, toasts, logs };
}
const row = more => ({ id: 'a1b2c3d4e5f60718', name: 'shop', dir: '/Users/me/shop', command: 'npm run dev', restart: false, status: 'running', since: 1, ports: [3000], ...more });

test('nothing shows until a server was started from Hunt', () => {
  assert.equal(load().runs.html([]), '');
});

test('names, folders, commands and errors from a project are text, never markup', () => {
  const { runs } = load(), evil = '"><img src=x onerror=alert(1)>\'';
  const html = runs.html([row({ name: evil, dir: evil, command: evil, status: 'crashed', error: evil })])
    + runs.commandsHTML([{ name: evil, command: evil, body: evil, from: evil, likely: true }], '')
    + runs.conflictHTML({ port: 3000, pid: 5, name: evil, dir: evil, canStop: true });
  assert.ok(!html.includes('<img'));
  assert.match(html, /&lt;img/);
});

test('each state says what happened in words', () => {
  const { runs } = load(), say = r => runs.stateOf(row(r))[1];
  assert.equal(say({}), 'Running, started 2m ago');
  assert.equal(say({ status: 'crashed', code: 127 }), "The command wasn't found");
  assert.equal(say({ status: 'crashed', code: 1, taken: 3000 }), 'Port 3000 was taken');
  assert.equal(say({ status: 'crashed', signal: 11 }), 'Crashed with signal 11');
  assert.match(say({ status: 'waiting', code: 1 }), /^Crashed with exit code 1\. Trying again/);
  assert.match(say({ status: 'gaveup', code: 1 }), /Hunt stopped restarting it$/);
  assert.equal(say({ status: 'stopped' }), 'Stopped');
});

test('a running server can be stopped and restarted, a stopped one started again or removed', () => {
  const { runs } = load(), on = runs.html([row()]), off = runs.html([row({ status: 'stopped' })]);
  assert.match(on, /HuntRuns\.stop\(/);
  assert.match(on, /'restart'/);
  assert.match(on, /href="http:\/\/localhost:3000"/);
  assert.doesNotMatch(on, /HuntRuns\.remove|'start'/);
  assert.match(off, /Start again/);
  assert.match(off, /HuntRuns\.remove\(/);
  assert.doesNotMatch(off, /HuntRuns\.stop|localhost/);
});

test('stopped servers fold away, crashed ones stay in view, and a search finds them all', () => {
  const { runs } = load();
  const list = [...Array(6)].map((_, i) => row({ id: `s${i}`, name: `old${i}`, status: 'stopped' })).concat(row({ id: 'c', name: 'broken', status: 'gaveup', code: 1 }));
  const html = runs.html(list);
  assert.match(html, /broken/);
  assert.equal(html.match(/class="run-row"/g).length, 3);
  assert.match(html, /Show 4 stopped/);
  assert.match(runs.html(list, 'old5'), /old5/);
  assert.equal(runs.html(list, 'nothing'), '');
});

test('a taken port names what has it, and only offers to stop what can be stopped', () => {
  const { runs } = load();
  const mine = runs.conflictHTML({ port: 3000, pid: 41, name: 'node', dir: '/Users/me/blog', canStop: true });
  assert.match(mine, /Port 3000 is taken by node in ~\/blog \(PID 41\)/);
  assert.match(mine, /Stop it and start/);
  for (const c of [{ port: 5000, pid: 7, name: 'ControlCenter', canStop: false }, { port: 80, canStop: false }]) {
    assert.doesNotMatch(runs.conflictHTML(c), /Stop it and start/);
    assert.match(runs.conflictHTML(c), /Start anyway/);
  }
});

test('a row acts through the server Hunt keeps, by its id', async () => {
  const { context, runs, calls, toasts, logs } = load();
  context.Hunt.runs = [row()];
  await runs.stop('a1b2c3d4e5f60718');
  await runs.again('a1b2c3d4e5f60718', 'restart');
  await runs.keep('a1b2c3d4e5f60718', true);
  runs.log('a1b2c3d4e5f60718');
  await runs.again('gone', 'start');
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [['servers', 'stop', { id: 'a1b2c3d4e5f60718' }], ['servers', 'restart', { id: 'a1b2c3d4e5f60718' }], ['servers', 'keep', { id: 'a1b2c3d4e5f60718', on: true }]]);
  assert.deepEqual(toasts, ['shop stopped', 'shop restarted']);
  assert.equal(logs[0][2].name, 'shop');
});

test('the history hands the folder to the sheet and starts nothing itself', () => {
  const source = read('public/js/history.js');
  assert.match(source, /href = `\/\?tab=servers&start=\$\{encodeURIComponent\(dir\)\}`/);
  assert.doesNotMatch(source, /start-server/);
});

test('a stopped dot is hollow, on the ports and in the history', () => {
  const css = read('public/css/dashboard.css');
  assert.match(css, /\.status-dot\.stopped \{[^}]*background: transparent/);
});

test('the sheet has room for the whole script a command runs', () => {
  const source = read('public/js/views/runs.js');
  assert.match(source, /data-sum="body"/);
  assert.match(source, /script\.maybe/);
});
