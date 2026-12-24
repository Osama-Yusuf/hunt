const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

test('hiding a runtime in Settings announces no stop, and showing it no start', () => {
  const src = fs.readFileSync('public/js/dashboard.js', 'utf8');
  const said = [];
  const context = { allPorts: [], notifiedPorts: new Set(), notifyReady: true, lastInfo: {}, currentSettings: { notifications: true }, notify: title => said.push(title) };
  vm.runInNewContext(src.slice(src.indexOf('function checkNotifications'), src.indexOf('function notify(')), context);
  const scan = (ports, hidden) => { context.allPorts = ports; context.checkNotifications(hidden); };
  const node = { port: 3000, runtime: 'node' }, python = { port: 8000, runtime: 'python' };
  scan([node, python], []);
  scan([python], [{ port: 3000, runtime: 'node' }]);
  scan([node, python], [{ port: 3000, runtime: 'node' }]);
  assert.deepEqual(said, ['Port 3000 is up', 'Port 8000 is up']);
  scan([node], [{ port: 3000, runtime: 'node' }]);
  assert.equal(said.at(-1), 'Port 8000 is down');
});
