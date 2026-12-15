const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const test = require('node:test');
const { runDashboardScript } = require('../tests/helpers/dashboard');

function loadView(name, data) {
  const nodes = { searchInput: { value: '' } };
  const views = {};
  const rows = new Map();
  const file = join(__dirname, '../public/js/views', name + '.js');
  runDashboardScript(readFileSync(file, 'utf8'), {
    HuntViews: views, Hunt: { tab: name, sourceData: { [name]: data } },
    Live: { regions: () => ({
      list(entries) { rows.clear(); for (const [key, html] of entries) rows.set(key, html); return ''; },
      render(node, shell) { node.html = shell; },
    }) },
    document: { getElementById: id => (nodes[id] ||= {}) },
    esc: String, setViewResult() {},
    branchChip: () => '', agentStateHTML: () => '',
    HuntPatterns: { find: () => [], filter: (_, rows) => rows },
  });
  return { view: views[name], rows };
}

test('Jump needs an app or a supported session with an ID', () => {
  const agent = { pid: '42' };
  const { view } = loadView('coding', { agents: [agent] });
  for (const [where, expected] of [
    [{ app: 'Rex Server' }, true], [{ mux: 'rex', id: 's1' }, true],
    [{ mux: 'tmux', id: 'work' }, true], [{ mux: 'tmux' }, false],
    [{ mux: 'unknown', id: 'work' }, false], [{ detached: true }, false],
  ]) {
    agent.where = where;
    assert.equal(view.canJump(agent.pid), expected, JSON.stringify(where));
  }
});

test('Show in terminal is offered only for an attached viewer', () => {
  const session = { key: 'herdr:t1', name: 'work', mux: 'herdr', state: 'running',
    canOpen: true, canShow: true, agents: [], ports: [] };
  const { view, rows } = loadView('sessions', { sessions: [session], muxes: [] });
  for (const attached of [true, false, null]) {
    session.attached = attached;
    view.render();
    assert.equal(rows.get(session.key).includes('Show in terminal'), attached === true);
    assert.match(rows.get(session.key), /Open here/);
  }
});
