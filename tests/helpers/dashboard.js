const { readFileSync } = require('node:fs');
const vm = require('node:vm');

const migration = readFileSync(require.resolve('../../public/js/migration.js'), 'utf8');
const base = readFileSync(require.resolve('../../public/js/base.js'), 'utf8');

// A var may redeclare a global function, but collides with any let, const or class.
// Probe a separate realm so the check never creates bindings in the fixture VM.
const bindingProbe = vm.createContext({ document: { getElementById: () => null } });
vm.runInContext(base, bindingProbe);

function loadDashboardBase(context = {}) {
  for (const name of Object.keys(context)) {
    if (!/^[$_\p{ID_Start}][$\w\p{ID_Continue}\u200c\u200d]*$/u.test(name)) continue;
    let probe;
    try { probe = new vm.Script(`var ${name};`); } catch { continue; } // reserved word
    try { probe.runInContext(bindingProbe); } catch {
      throw new Error(`Fixture "${name}" collides with a base.js lexical binding`);
    }
  }
  context.document ??= { getElementById: () => null };
  vm.runInNewContext(migration, context, { filename: 'migration.js' });
  vm.runInNewContext(base, context, { filename: 'base.js' });
  return context;
}

function runDashboardScript(source, context) {
  const fixtures = { ...context };
  loadDashboardBase(context);
  Object.assign(context, fixtures);
  return vm.runInNewContext(source, context);
}

// CommonJS view tests share Node's realm for strict object comparisons.
function loadDashboardView(path) {
  globalThis.HuntMigration = require('../../public/js/migration.js');
  const { viewIcon, js } = loadDashboardBase();
  Object.assign(globalThis, { viewIcon, js });
  return require(path);
}

module.exports = { loadDashboardBase, runDashboardScript, loadDashboardView };
