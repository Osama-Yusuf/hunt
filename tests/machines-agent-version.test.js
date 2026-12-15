const test = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { runDashboardScript } = require('./helpers/dashboard');

function renderSettings(agentVersion, latestAgentVersion) {
  const machine = { id: 'test', status: 'online', snap: { version: agentVersion, uptime: 60 } };
  return openMachineSettings(machine, latestAgentVersion).view.html;
}

function openMachineSettings(machine, latestAgentVersion, globals = {}) {
  const elements = {
    machinesView: { contains: () => false, querySelectorAll: () => [], querySelector: () => null, set innerHTML(v) { this.html = v; }, get innerHTML() { return this.html; } },
    appVersion: { textContent: '9.0.0' },
    searchInput: { value: '' },
    viewStats: {},
    viewTools: {},
  };
  const views = {};
  const source = { machines: [machine], latestAgentVersion };
  const read = f => readFileSync(require.resolve(f), 'utf8');
  runDashboardScript(read('../public/js/live.js') + '\nthis.Live = Live;\n' + read('../public/js/views/machines.js'), {
    Hunt: { tab: 'machines', sourceData: { machines: source } },
    HuntViews: views,
    document: { getElementById: id => elements[id], querySelector: () => null, addEventListener() {} },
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
  assert.match(renderSettings('1.9.0', '1.9.0'), /<dt>Agent<\/dt><dd>v1\.9\.0<\/dd>/);
});

test('a published agent patch shows an update', () => {
  assert.match(renderSettings('1.7.0', '1.7.1'), /v1\.7\.0 · Update available/);
});

test('all dotted components compare numerically with missing components treated as zero', () => {
  assert.match(renderSettings('1.7.1.9', 'v1.7.1.10'), /Update available/);
  assert.doesNotMatch(renderSettings('1.10.0', '1.9.9'), /Update available/);
  assert.doesNotMatch(renderSettings('1.7', '1.7.0'), /Update available/);
});

test('unknown release or installed version leaves the update badge hidden', () => {
  for (const latest of [undefined, null, 'dev', 2]) {
    assert.match(renderSettings('1.7.0', latest), /<dd>v1\.7\.0<\/dd>/);
  }
  assert.match(renderSettings('dev', '1.7.1'), /<dd>vdev<\/dd>/);
});

test('demo settings offer the agent update action', () => {
  const { machines, latestAgentVersion } = require('../src-tauri/src/demo.json').machines;
  const machine = machines.find(m => m.snap?.updater && m.scope?.actions && m.status === 'online');
  assert.ok(machine);
  assert.match(openMachineSettings(machine, latestAgentVersion).view.html, /data-a="agent-update"/);
});

test('reaching the requested version leaves a newer release available', async () => {
  const machine = { id: 'test', status: 'online', snap: { version: '1.0', uptime: 60 } };
  let now = 0;
  const { view, actions, source } = openMachineSettings(machine, '1.1', {
    Date: class extends Date { static now() { return now; } },
    closeAllMenus() {}, sourceAction: async () => true, setTimeout() {},
  });
  const pending = actions.act({ dataset: { id: machine.id, a: 'agent-update' }, classList: { add() {}, remove() {} } });
  source.latestAgentVersion = '1.2';
  await pending;
  assert.match(view.html, /v1\.0 · Updating…/);
  now += 180000;
  machine.snap.version = '1.1';
  actions.open(machine.id);
  assert.match(view.html, /v1\.1 · Update available/);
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

test('a pending handoff uses the surviving binary and older agents update first', () => {
  for (const binary of ['hunt-agent', 'devdock-agent', undefined]) {
    const snap = { version: '1.0', pendingRename: true, migrationBinary: binary, huntAgent: binary === 'hunt-agent', uptime: 60 };
    const { view } = openMachineSettings({ id: 'test', status: 'online', snap }, '1.0');
    const command = binary ? `sudo /usr/local/bin/${binary} migrate` : 'sudo /usr/local/bin/devdock-agent update';
    assert.ok(view.html.includes(`${binary ? 'Run' : 'Update the agent first with'} <code>${command}</code>`));
    if (!binary) assert.doesNotMatch(view.html, /-agent migrate/);
  }
});
