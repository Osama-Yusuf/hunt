const test = require('node:test');
const assert = require('node:assert/strict');
const { loadDashboardBase, loadDashboardView } = require('./helpers/dashboard');
globalThis.esc = loadDashboardBase().esc;
const { suggest, evidence, answerHTML, headline, charts, factsHTML, phase } = loadDashboardView('../../public/js/orb.js');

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

const fact = (id, unit, value, more) => ({ id, name: id, text: `about ${id}`, bars: unit ? [{ unit, value, label: `${value}`, rest: '' }] : [], acts: [], ...more });

test('shares, amounts and the past are each drawn their own way, biggest first, the rest as rows', () => {
  const c = charts([fact('a', 'cpu', 21), fact('b', 'share', 52), fact('c', 'cpu', 214), fact('d'), fact('e', 'mem', 9), fact('p', '', 0, { trend: { unit: 'mem', points: [1, 2] } }), fact('q'), fact('r')]);
  assert.deepEqual(c.art.map(x => [x.as, x.rows.map(f => f.id)]), [['planets', ['c', 'a']], ['line', ['p']]], 'two drawings, and a lone moon gives way');
  assert.deepEqual(charts([fact('b', 'share', 52), fact('d', 'share', 5)]).art.map(x => x.as), ['moons']);
  assert.equal(c.art[0].max, 214);
  assert.deepEqual([c.rows.map(f => f.id), c.extra.map(f => f.id)], [['b'], ['d', 'e', 'q', 'r']], 'the rest waits under Details');
  assert.deepEqual(charts([fact('e', 'mem', 9)]).art, [], 'a lone amount has nothing to compare with');
  assert.equal(charts([fact('m', 'share', 12, { bars: [{ name: 'CPU', unit: 'share', value: 12 }] })]).art.length, 0, 'a machine has several');
  const told = charts([fact('x', '', 0, { name: 'web', trend: { points: [1, 2] } }), fact('y', 'mem', 5, { name: 'web' })]);
  assert.deepEqual(told.extra.map(f => f.id), ['y'], 'the line already says it');
  assert.deepEqual(charts([fact('1'), fact('2'), fact('3'), fact('4', '', 0, { sev: 'critical' })]).rows.map(f => f.id), ['1', '2', '4'], 'what Hunt flagged is never tucked away');
});

test('the lit part of a moon is exactly its share', () => {
  for (const share of [0, .14, .5, .81, 1]) {
    const [, rx, sweep] = phase(share, 10).match(/A([\d.]+) 10 0 0 ([01]) 0 -10Z$/);
    const lit = (Math.PI * 100 / 2 + (sweep === '1' ? 1 : -1) * Math.PI * 10 * rx / 2) / (Math.PI * 100);
    assert.ok(Math.abs(lit - share) < .001, `${share} drawn as ${lit}`);
  }
  assert.equal(phase(1.4), phase(1));
});

test('buttons are always told apart, and what needs doing is never tucked away', () => {
  Object.assign(globalThis, { tabShown: () => true, AGENT_ICONS: {}, RUNTIME_ICONS: {} });
  const f = (id, name, act) => fact(id, '', 0, { name, acts: act ? [{ do: act }] : [] });
  const two = factsHTML([f('a', 'web', 'stop'), f('b', 'payments', 'jump')]);
  assert.match(two.split('</ul>')[1], />Stop web<.*>Jump to payments</s);
  assert.ok(!two.split('</ul>')[0].includes('hbtn'));
  const four = factsHTML([f('a', 'web', 'stop'), f('b', 'x', 'jump'), f('c', 'y', 'jump'), f('d', 'z', 'jump')]);
  assert.equal(four.match(/hbtn/g).length, 4, 'a button each, even without a row');
  const same = factsHTML(['a', 'b', 'c', 'd'].map(id => f(id, 'web', 'jump')));
  assert.equal(same.split('</ul>')[0].split('>Jump to it<').length, 5, 'each in its own row');
  assert.match(factsHTML([fact('l', 'share', 12, { name: 'Codex' })]), /orb-dial.*12%.*Codex/s);
});

test('nearly full is red for a disk, not for memory, and names stay text', () => {
  const html = factsHTML([fact('d', 'share', 95, { name: "This Mac's disk", kind: 'disk' }), fact('m', 'share', 95, { name: "This Mac's memory", kind: 'mem' })]);
  assert.equal(html.match(/is-full/g).length, 1);
  assert.match(html, />Memory</);
  const evil = '<img src=x onerror=alert(1)>"';
  const all = factsHTML([fact('a', 'mem', 5, { name: evil }), fact('b', 'mem', 9, { name: evil, text: evil }), fact('t', '', 0, { name: evil, trend: { unit: 'mem', points: [1, 2], from: evil, to: evil, span: evil } }), fact('z', '', 0, { name: evil, text: evil })]);
  assert.ok(!all.includes('<img src=x'));
});
