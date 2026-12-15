const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const tauri = path.join(__dirname, '../src-tauri');
const resources = require('../src-tauri/tauri.conf.json').bundle.resources;
const compat = require('../src-tauri/tauri.macos.conf.json').bundle.macOS.files;

let app = process.env.HUNT_TEST_APP;
if (process.env.HUNT_TEST_ARCHIVE) {
  const dir = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'hunt updater '));
  test.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  execFileSync('/usr/bin/tar', ['-xzf', path.resolve(process.env.HUNT_TEST_ARCHIVE), '-C', dir]);
  app = path.join(dir, 'Hunt.app');
}
const packaged = file => path.resolve(app, 'Contents', file);

test('a swapped bundle serves the same signed helper to both processes', () => {
  const source = Object.keys(resources).find(file => resources[file] === 'native/hunt-key');
  const previous = compat['Resources/native/devdock-key'];
  assert.equal(previous, source);
  const helper = path.resolve(tauri, previous);
  fs.accessSync(helper, fs.constants.X_OK);
  if (process.platform === 'darwin') execFileSync('codesign', ['--verify', '--strict', helper]);
});

test('a v1.9.27 process hashes the installer published for its cached URL', () => {
  const script = fs.readFileSync(path.resolve(tauri, compat['Resources/agent/install-agent.sh']));
  const digest = require('node:crypto').createHash('sha256').update(script).digest('hex');
  assert.equal(digest, '21139449b48df3109550ad81f5c486e2ee4e55fdb6a815e00a6074cfeb32527d');
  assert.ok(!Object.values(resources).includes('agent/install-agent.sh'));
});

test('the previous native menu reaches the command handler after dashboard reload', () => {
  const window = {};
  const script = fs.readFileSync(require.resolve('../public/js/migration.js'), 'utf8');
  require('node:vm').runInNewContext(script, { window });
  const calls = [];
  window.huntCommand = command => calls.push(command);
  window.devdockCommand('settings');
  window.devdockCommand('tab-jobs');
  assert.deepEqual(calls, ['settings', 'tab-jobs']);
});

test('a dashboard reload recognizes either native window before laying out the title bar', () => {
  const html = fs.readFileSync(path.resolve(tauri, '../public/index.html'), 'utf8');
  const script = fs.readFileSync(require.resolve('../public/js/migration.js'), 'utf8');
  const layout = html.match(/<script>([^<]*classList\.add\('app'\)[^<]*)<\/script>/);
  assert.ok(html.indexOf('/js/migration.js') < layout.index);
  for (const window of [{ __DEVDOCK_APP__: true }, { __HUNT_APP__: true }, {}]) {
    const native = Object.keys(window).length > 0;
    const classes = new Set();
    const context = { window, document: { documentElement: { classList: classes } } };
    require('node:vm').runInNewContext(script, context);
    require('node:vm').runInNewContext(layout[1], context);
    assert.equal(classes.has('app'), native);
    assert.equal(Boolean(window.__HUNT_APP__), native);
  }
});

test('the previous executable resolves to the main binary inside the same bundle', () => {
  const name = require('../src-tauri/tauri.conf.json').mainBinaryName;
  const dir = path.resolve(tauri, compat.MacOS);
  assert.equal(fs.readlinkSync(path.join(dir, 'DevDock')), name);
});

test('the packaged previous entry point runs a v1.9.27 agent spec', {
  skip: !app,
}, t => {
  const dir = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'hunt runner '));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.writeFileSync(path.join(dir, 'spec.json'), JSON.stringify({
    agent: 'codex', bin: '/usr/bin/true', cwd: dir, request: 'fixture', prompt: 'fixture',
  }));
  const exe = packaged('MacOS/DevDock');
  execFileSync(exe, ['run-agent', dir], { timeout: 5000, env: { HOME: dir, TMPDIR: dir, PATH: '/usr/bin:/bin' } });
  assert.ok(fs.existsSync(path.join(dir, 'raw.jsonl')));
  assert.match(fs.readFileSync(path.join(dir, 'events.jsonl'), 'utf8'), /"t":"done"/);
});

test('navigation spanning a swap reloads into a single generation of scripts', () => {
  const read = (target, suffix = '') => fs.readFileSync(app ? packaged(target + suffix)
    : path.join(tauri, compat[target], suffix), 'utf8');
  for (const file of ['public/index.html', 'views/history.html']) {
    const html = fs.readFileSync(path.resolve(tauri, '..', file), 'utf8');
    const page = read('Resources/' + file);
    for (const [, script] of html.matchAll(/src="\/js\/([^"]+)"/g)) {
      assert.ok(page.includes(`src="/ui/${script}"`), script);
      assert.equal(read('Resources/public/ui', '/' + script),
        fs.readFileSync(path.resolve(tauri, '../public/js', script), 'utf8'));
      let reloads = 0;
      require('node:vm').runInNewContext(read('Resources/public/js', '/' + script), {
        location: { reload() { reloads++; } },
      });
      assert.equal(reloads, 1, script);
    }
  }
});

test('the updater archive contains the tagged runtime resource inventory', { skip: !app }, () => {
  const files = fs.readFileSync(path.join(tauri, 'migration/v1.9.27/resources.txt'), 'utf8').trim().split('\n');
  for (const name of files) {
    const bytes = fs.readFileSync(packaged('Resources/' + name));
    assert.ok(bytes.length, name);
    if (name.endsWith('.json.gz')) assert.ok(JSON.parse(require('node:zlib').gunzipSync(bytes)).length, name);
  }
  const previous = packaged('Resources/native/devdock-key');
  assert.deepEqual(fs.readFileSync(previous), fs.readFileSync(packaged('Resources/native/hunt-key')));
  execFileSync('/usr/bin/codesign', ['--verify', '--strict', previous]);
  assert.deepEqual(fs.readFileSync(packaged('Resources/agent/install-agent.sh')),
    fs.readFileSync(path.join(tauri, 'migration/v1.9.27/install-agent.sh')));
  assert.equal(fs.readlinkSync(packaged('MacOS/DevDock')), 'Hunt');
});
