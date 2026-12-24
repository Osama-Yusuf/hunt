const test = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { runDashboardScript } = require('./helpers/dashboard');

const view_ = { contains: () => false, querySelectorAll: () => [], querySelector: () => null, set innerHTML(v) { this.html = v; }, get innerHTML() { return this.html; } };

function renderSettings(agentVersion, latestAgentVersion) {
  const machine = { id: 'test', status: 'online', snap: { version: agentVersion, uptime: 60 } };
  return openMachineSettings(machine, latestAgentVersion).view.html;
}

function openMachineSettings(machine, latestAgentVersion, globals = {}) {
  const elements = {
    machinesView: view_,
    appVersion: { textContent: '9.0.0' },
    searchInput: { value: '' },
    viewStats: {},
    viewTools: {},
  };
  const views = {};
  const source = { machines: [machine], latestAgentVersion };
  const read = f => readFileSync(require.resolve(f), 'utf8');
  runDashboardScript(read('../public/js/live.js') + '\nthis.Live = Live;\n' + (globals.onRows ? 'const regions = Live.regions; Live.regions = () => { const r = regions(); return { ...r, list: e => (onRows(e), r.list(e)) }; };\n' : '') + read('../public/js/views/machines.js'), {
    Hunt: { tab: 'machines', sourceData: { machines: source } },
    HuntViews: views,
    document: { getElementById: id => elements[id], querySelector: () => null, addEventListener() {}, hasFocus: () => false },
    window: { addEventListener() {}, scrollTo() {} },
    localStorage: { getItem: key => key === 'hunt:machine-tab' ? 'settings' : null },
    esc: String,
    timeAgo: String,
    setViewResult() {},
    sourceAction: async () => null,
    setTimeout, clearTimeout,
    ...globals,
  });
  views.machines.open(machine.id);
  return { view: elements.machinesView, actions: views.machines, source };
}

test('a newer desktop release alone does not flag the agent', () => {
  const html = renderSettings('1.9.0', '1.9.0');
  assert.match(html, /<b>v1\.9\.0<\/b>.*Up to date/);
  assert.doesNotMatch(html, /Update agent/);
});

test('a published agent patch shows an update', () => {
  assert.match(renderSettings('1.7.0', '1.7.1'), /<b>v1\.7\.0<\/b>.*v1\.7\.1 is available.*Update agent/);
});

test('all dotted components compare numerically with missing components treated as zero', () => {
  assert.match(renderSettings('1.7.1.9', 'v1.7.1.10'), /is available/);
  assert.doesNotMatch(renderSettings('1.10.0', '1.9.9'), /is available/);
  assert.doesNotMatch(renderSettings('1.7', '1.7.0'), /is available/);
});

test('unknown release or installed version leaves the update badge hidden', () => {
  for (const latest of [undefined, null, 'dev', 2]) {
    assert.doesNotMatch(renderSettings('1.7.0', latest), /is available|Up to date/);
  }
  assert.doesNotMatch(renderSettings('dev', '1.7.1'), /is available|Up to date/);
});

const text = view => view.html.match(/role="status">(.*?)<\/span><\/span>|role="status">(.*?)<\/span>/)?.[0].replace(/<[^>]*>/g, '') || '';

// A machine page with a fake clock, server and terminal
function rig(machine, { latest = '1.1', replies = {} } = {}) {
  const calls = [], toasts = [], sheets = [], clock = { now: 0 };
  let term;
  const { view, actions, source } = openMachineSettings({ id: 'test', name: 'Box', host: 'box.local', status: 'online', ...machine }, latest, {
    Date: class extends Date { static now() { return clock.now; } },
    setTimeout() {}, copyText: v => calls.push(['copy', v]),
    showToast: t => toasts.push(t),
    document: {
      getElementById: id => ({ machinesView: view_, searchInput: { value: '' }, viewStats: {}, viewTools: {} })[id] ?? null,
      querySelector: () => null, querySelectorAll: () => [], addEventListener() {},
      createElement: () => { const el = { dataset: {}, style: {}, addEventListener() {}, contains: () => false, querySelector: () => ({ focus() {} }), querySelectorAll: () => [] }; sheets.push(el); return el; },
      body: { appendChild() {} },
    },
    sourceAction: async (s, name, p, onError) => {
      if (name !== 'sshCheck') calls.push([name, p]);
      if (typeof replies[name] === 'string') { onError(replies[name]); return null; }
      return replies[name] ?? {};
    },
    openSession: (params, title, src, onEnd) => { calls.push(['term', params]); term = onEnd; },
  });
  return { view, actions, source, machine: source.machines[0], calls, toasts, sheets, clock, end: code => term(code), state: () => text(view) };
}
const signable = () => ({ scope: { actions: true }, snap: { version: '1.0', updater: true, huntAgent: true, uptime: 60 } });

test('demo machines cover the signed, reinstall and SSH paths', () => {
  const { machines } = require('../src-tauri/src/demo.json').machines;
  assert.ok(machines.some(m => m.snap?.updater && m.scope?.actions && m.status === 'online'));
  assert.ok(machines.some(m => m.snap?.legacyInstall && m.reinstallCommand && !m.ssh));
  assert.ok(machines.some(m => m.snap?.huntAgent && !m.snap.updater && m.ssh));
});

test('a signed update waits for the version and ignores repeated clicks', async () => {
  const t = rig(signable());
  const pending = t.actions.updateAgent('test');
  assert.match(t.state(), /Waiting for Touch ID/);
  await t.actions.updateAgent('test');
  t.source.latestAgentVersion = '1.2'; // a newer release meanwhile must not hold this one up
  await pending;
  assert.match(t.state(), /Updating…/);
  assert.equal(t.calls.filter(c => c[0] === 'act').length, 1);
  t.machine.snap.version = '1.1';
  t.actions.render();
  assert.deepEqual(t.toasts, ['Box: agent updated to v1.1']);
  assert.match(t.state(), /v1\.2 is available/);
  t.source.latestAgentVersion = '1.1';
  t.actions.render();
  assert.match(t.state(), /Up to date/);
});

test('a cancelled Touch ID puts the button back, any other refusal moves on to SSH', async () => {
  const t = rig(signable(), { replies: { act: 'Cancelled' } });
  await t.actions.updateAgent('test');
  assert.match(t.state(), /v1\.1 is available/);
  const refused = rig(signable(), { replies: { act: 'wait 5 minutes between update requests' } });
  await refused.actions.updateAgent('test');
  assert.match(refused.state(), /didn't finish/);
  await refused.actions.updateAgent('test');
  assert.match(refused.sheets[0].innerHTML, /Run it over SSH/);
});

test('a signed update that times out moves on to SSH', async () => {
  const t = rig(signable());
  await t.actions.updateAgent('test');
  t.clock.now = 179999;
  t.actions.render();
  assert.match(t.state(), /Updating…/);
  t.clock.now = 180000;
  t.actions.render();
  assert.match(t.state(), /didn't finish/);
  await t.actions.updateAgent('test');
  assert.equal(t.calls.filter(c => c[0] === 'act').length, 1);
  assert.match(t.sheets[0].innerHTML, /Run it over SSH/);
});

test('an offline machine says so and offers no button', async () => {
  const t = rig({ ...signable(), status: 'offline' });
  assert.match(t.state(), /v1\.1 is available.*Bring the machine online/);
  assert.doesNotMatch(t.view.html, />Update agent</);
  await t.actions.updateAgent('test');
  assert.equal(t.calls.length, 0);
});

test('without the updater it opens the SSH terminal and follows how it ends', async () => {
  const t = rig({ ssh: 'me@box', snap: { version: '1.0', huntAgent: true, uptime: 60 } });
  await t.actions.updateAgent('test');
  assert.deepEqual(JSON.parse(JSON.stringify(t.calls)), [['term', { id: 'test', kind: 'agent-update' }]]);
  assert.match(t.state(), /in the terminal/);
  t.end(null); // closed by hand
  assert.match(t.state(), /v1\.1 is available/);
  await t.actions.updateAgent('test');
  t.end(1);
  assert.match(t.state(), /didn't finish/);
  t.machine.snap.version = '1.1'; // it restarted, then failed: no claim of success
  t.actions.render();
  assert.deepEqual(t.toasts, []);
  t.machine.snap.version = '1.0';
  await t.actions.updateAgent('test');
  await t.actions.updateAs('test', { elements: { ssh: { value: ' me@box ' } }, querySelector: () => ({}) });
  t.end(0);
  assert.match(t.state(), /Updating…/);
  t.machine.snap.version = '1.1';
  t.actions.render();
  assert.match(t.state(), /Up to date/);
});

test('a machine with no SSH asks first, unless ~/.ssh/config names it', async () => {
  const snap = { version: '1.0', huntAgent: true, uptime: 60 };
  const t = rig({ snap }, { replies: { sshTarget: { target: 'box.local' } } });
  await t.actions.updateAgent('test');
  assert.match(t.sheets[0].innerHTML, /SSH isn't set up for Box.*Copy command instead/s);
  t.actions.copyUpdate('test');
  assert.deepEqual(t.calls.at(-1), ['copy', 'sudo /usr/local/bin/hunt-agent update']);
  await t.actions.updateAs('test', { elements: { ssh: { value: 'me@box' } }, querySelector: () => ({}) });
  assert.deepEqual(t.calls.slice(-2).map(c => c[0]), ['customize', 'term']);
  assert.equal(t.machine.ssh, 'me@box');

  const known = rig({ snap }, { replies: { sshTarget: { target: 'box' } } });
  await known.actions.updateAgent('test');
  assert.equal(known.calls.at(-1)[0], 'term');
});

test('an agent under the old name is done only once it is reinstalled', async () => {
  const t = rig({ ssh: 'me@box', reinstallCommand: 'install-agent.sh --reinstall abc', scope: { actions: true }, snap: { version: '1.1', updater: true, legacyInstall: true, uptime: 60 } });
  assert.match(t.state(), /old name, needs a one-time update/);
  t.actions.copyUpdate('test');
  assert.deepEqual(t.calls, [['copy', 'install-agent.sh --reinstall abc']]);
  const { reinstallCommand } = t.machine;
  delete t.machine.reinstallCommand; // it went offline: never copy a different command
  t.actions.copyUpdate('test');
  assert.equal(t.calls.length, 1);
  Object.assign(t.machine, { reinstallCommand });
  await t.actions.updateAgent('test');
  t.end(0);
  assert.match(t.state(), /Updating…/);
  t.machine.snap.legacyInstall = false;
  t.actions.render();
  assert.match(t.state(), /Up to date/);
});

test('pairing instructions use the trusted snapshot or give both installed commands', () => {
  for (const [snap, expected] of [
    [null, 'sudo /usr/local/bin/hunt-agent pair or sudo /usr/local/bin/devdock-agent pair'],
    [{ huntAgent: false }, 'sudo /usr/local/bin/devdock-agent pair'],
    [{ huntAgent: true }, 'sudo /usr/local/bin/hunt-agent pair'],
  ]) {
    const machine = { id: 'test', status: snap ? 'online' : 'untrusted', snap };
    const { view } = openMachineSettings(machine, '1.0');
    assert.ok(view.html.includes(`placeholder="code from ${expected}"`));
    if (!snap) assert.ok(view.html.includes('run <code>sudo /usr/local/bin/hunt-agent pair</code> or <code>sudo /usr/local/bin/devdock-agent pair</code>'));
  }
});

test('traffic is added up once and start times follow the machine\'s own clock', () => {
  const now = Date.UTC(2026, 0, 1, 12), out = {};
  const page = (tab, extra) => {
    const machine = { id: 'test', name: 'Box', host: 'box', status: 'online', scope: { processes: true }, lastSeen: now, ...extra,
      snap: { uptime: 60, host: { cores: 4 }, net: [{ name: 'eth0', rx: 400000, tx: 1000 }, { name: 'wg0', rx: 390000, tx: 900, virtual: true }],
        processes: [{ pid: 7, name: 'db', user: 'u', cpu: 1, mem: 1, start: now / 1000 - 3 * 3600 }] } }, views = {};
    runDashboardScript(readFileSync(require.resolve('../public/js/views/machines.js'), 'utf8'), {
      Hunt: { tab: 'machines', sourceData: { machines: { machines: [machine] } } }, HuntViews: views, HuntRow: { rowMenu: () => '' }, HuntPatterns: { find: () => [], filter: (_, l) => l, on: () => null, html: () => '' },
      // each list's rows where the page puts them
      Live: { regions: () => ({ render: (el, html) => { out.html = html; }, list: rows => `>${rows.map(r => r[1]).join('')}<i ` }) },
      document: { getElementById: id => ({ machinesView: { ...view_, addEventListener() {} }, searchInput: { value: '' } })[id] ?? {}, querySelector: () => null, addEventListener() {}, hasFocus: () => false },
      window: { addEventListener() {}, scrollTo() {} }, localStorage: { getItem: k => k === 'hunt:machine-tab' ? tab : null, setItem() {} },
      Date: class extends Date { static now() { return now; } }, esc: String, timeAgo: String, sparkline: () => '', STATE_ICON: {}, setViewResult() {}, sourceAction: async () => null, setTimeout, clearTimeout,
    });
    views.machines.open('test');
    return out.html;
  };
  assert.match(page('overview'), /↓ 400 KB\/s/);
  assert.match(page('processes'), />3 h</);
  assert.match(page('processes', { clockAhead: -7200 }), />1 h</, 'its clock is two hours behind');
});

test('a process action names the process you saw, not only its pid', () => {
  const p = { pid: 7, ppid: 1, start: 1000, name: 'node', user: 'app', cpu: 1, mem: 1 }, sparkline = () => '';
  const targets = (tab, snap, rest = {}) => {
    const rows = [], HuntPatterns = { find: () => [], html: () => '', on: () => null, filter: (s, list) => list };
    const machine = { id: 'test', host: '10.0.0.5', status: 'online', scope: { actions: true, processes: true, ports: true }, snap: { version: '1.9.0', uptime: 60, processes: [], ports: [], ...snap }, ...rest };
    const { view } = openMachineSettings(machine, '1.9.0', {
      localStorage: { getItem: key => key === 'hunt:machine-tab' ? tab : null }, HuntPatterns, sparkline, onRows: r => rows.push(...r),
      agentHTML: () => '', agentStateHTML: () => '', agentName: String, runtimeIconHTML: () => '', runtimeDefs: {}, cpuClass: () => '', usageBarWidth: () => '', formatMem: String, probeTitle: () => '',
    });
    return [...(rows.map(r => r[1]).join('') + view.html).matchAll(/data-a="process-[a-z]+"\s+data-t="([^"]*)"/g)].map(x => x[1]);
  };
  for (const [tab, snap, rest] of [['processes', { processes: [p] }], ['ports', { ports: [{ port: 80, proto: 'tcp', addr: '::', ...p }] }], ['agents', {}, { agents: [{ ...p, state: { status: 'idle' } }] }]]) {
    const all = targets(tab, snap, rest);
    assert.ok(all.length >= 2, tab);
    assert.deepEqual([...new Set(all)], ['7:1000'], tab);
  }
  assert.deepEqual([...new Set(targets('processes', { processes: [{ ...p, start: 0 }] }))], ['7'], 'an agent that sends no start');
});
