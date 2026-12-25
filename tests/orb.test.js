const test = require('node:test');
const assert = require('node:assert/strict');
const { loadDashboardBase, loadDashboardView } = require('./helpers/dashboard');
globalThis.esc = loadDashboardBase().esc;
const { suggest, evidence, answerHTML, headline, charts, factsHTML } = loadDashboardView('../../public/js/orb.js');

test('first questions come from what is wrong right now, then the everyday ones', () => {
  const home = { items: [{ type: 'cpu', value: 246, subject: { name: 'next-server', ports: [3000] } }, { type: 'needs-you', subject: { name: 'payments' } }] };
  const machines = { machines: [{ name: 'Steve', status: 'offline' }, { name: 'NAS', status: 'online' }] };
  assert.deepEqual(suggest({ home, machines }).map(s => s.q),
    ['Why is next-server :3000 so busy?', 'What was Steve doing before it went offline?', 'Which agents are waiting for me?', 'Why is my Mac slow?']);
  const calm = suggest();
  assert.equal(calm.length, 4);
  assert.ok(calm.every(s => !s.sev));
});

test('an answer is only ever text, bold, code, and bullets, with no evidence marks', () => {
  const html = answerHTML('**web** <img src=x onerror=alert(1)> [f3, f9] `a<b`\n- one [f1]\n- [x](javascript:alert(1)) [f2');
  assert.ok(!html.includes('<img') && !html.includes('<a') && !html.includes('href'));
  assert.match(html, /<b>web<\/b>/);
  assert.match(html, /<code>a&lt;b<\/code>/);
  assert.match(html, /<ul><li>one<\/li>/);
  assert.ok(!/\[f/.test(html), 'not even one still arriving');
});

test('evidence offers an action only where the fact has it and the answer asked for it', () => {
  const stop = { do: 'stop', pid: '7' };
  const facts = [{ id: 'f1', acts: [stop] }, { id: 'f2', acts: [stop] }, { id: 'f3', acts: [] }];
  const got = evidence({ text: 'Two [f2, f1].', facts, acts: [{ do: 'stop', fact: 'f1' }, { do: 'stop', fact: 'f3' }, { do: 'stop', fact: 'f8' }] });
  assert.deepEqual(got.map(f => [f.id, f.acts.length]), [['f2', 0], ['f1', 1], ['f3', 0]]);
});

test('the first sentence is the headline, with its evidence and nothing cut in half', () => {
  assert.deepEqual(headline('Chrome holds 2.4 GB. [f1] It has 60 tabs.\n- **Close** some'), ['Chrome holds 2.4 GB. [f1] It has 60 tabs.', '- **Close** some']);
  assert.deepEqual(headline('Two agents are'), ['Two agents are', ''], 'still arriving');
  assert.deepEqual(headline('- one\n- two'), ['', '- one\n- two']);
  assert.equal(headline('**Chrome** is using 2.4 GB, e.g. 60 tabs. [f1]')[1], '', 'an abbreviation does not end it');
  assert.equal(headline(`It is the web server on port 3000. [f1] ${'x '.repeat(90)}`)[0], 'It is the web server on port 3000. [f1]');
  assert.equal(answerHTML('**Chro'), '<p>Chro</p>', 'half a bold, still arriving');
  assert.equal(headline('x'.repeat(200) + '.')[0], '');
  assert.deepEqual(headline(undefined), ['', '']);
});

test('numbers of one kind share a scale, biggest first; shares of a whole and the rest stay apart', () => {
  const f = (id, unit, value) => ({ id, bars: unit ? [{ unit, value }] : [] });
  const c = charts([f('a', 'cpu', 21), f('b', 'share', 52), f('c', 'cpu', 214), f('d'), f('e', 'mem', 9), { id: 'g', bars: [{ unit: 'share', value: 1 }, { unit: 'share', value: 2 }] }]);
  assert.deepEqual(c.gauges.map(x => x.id), ['b']);
  assert.deepEqual(c.groups.map(g => [g.unit, g.max, g.rows.map(x => x.id)]), [['cpu', 214, ['c', 'a']], ['mem', 0, ['e']]]);
  assert.equal(charts([f('a', 'cpu', 12)]).groups[0].max, 100, 'a quiet process is not a full bar');
  assert.equal(charts([f('a', 'mem', 12)]).groups[0].max, 0, 'nothing to compare with');
  assert.equal(charts([{ id: 'm', bars: [{ name: 'CPU', unit: 'share', value: 12 }] }]).gauges.length, 0);
  assert.deepEqual(c.lines.map(x => x.id), ['d', 'g']);
});

test('buttons are always told apart, and what needs doing is never tucked away', () => {
  Object.assign(globalThis, { tabShown: () => true, AGENT_ICONS: {}, RUNTIME_ICONS: {} });
  const f = (id, name, act) => ({ id, name, text: `in code/${id}`, bars: [], acts: act ? [{ do: act }] : [] });
  const under = html => html.split('</ul>')[1], rows = html => html.split('</ul>')[0];
  const two = factsHTML([f('a', 'web', 'stop'), f('b', 'payments', 'jump')]);
  assert.match(under(two), />Stop web<.*>Jump to payments</s);
  assert.ok(!rows(two).includes('hbtn'));
  const same = factsHTML([f('x', 'quiet'), ...['a', 'b', 'c', 'd'].map(id => f(id, 'web', 'jump'))]);
  assert.ok(!under(same).includes('hbtn'));
  assert.equal(rows(same).split('>Jump to it<').length, 5, 'each in its own row');
  assert.deepEqual([...same.matchAll(/is-line\s+(is-extra)?" data-fact="(\w)"/g)].filter(m => m[1]).map(m => m[2]), ['x']);
  const limit = factsHTML([{ ...f('l', 'Codex'), bars: [{ unit: 'share', value: 12, label: '12%', rest: 'of its weekly limit used' }] }]);
  assert.match(limit, /is-share.*of its weekly limit used/s);
});
