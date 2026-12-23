const test = require('node:test');
const assert = require('node:assert/strict');
const { loadDashboardBase, loadDashboardView } = require('./helpers/dashboard');
globalThis.esc = loadDashboardBase().esc;
const { suggest, evidence, answerHTML } = loadDashboardView('../../public/js/orb.js');

test('first questions come from what is wrong right now, then the everyday ones', () => {
  const home = { items: [{ type: 'cpu', value: 246, subject: { name: 'next-server', ports: [3000] } }, { type: 'needs-you', subject: { name: 'payments' } }] };
  const machines = { machines: [{ name: 'Steve', status: 'offline' }, { name: 'NAS', status: 'online' }] };
  assert.deepEqual(suggest({ home, machines }).map(s => s.q),
    ['Why is next-server :3000 so busy?', 'What was Steve doing before it went offline?', 'Which agents are waiting for me?', 'Why is my Mac slow?']);
  const calm = suggest();
  assert.equal(calm.length, 4);
  assert.ok(calm.every(s => !s.sev));
});

test('an answer is only ever text, bold, code, bullets and numbered evidence', () => {
  const html = answerHTML('**web** <img src=x onerror=alert(1)> [f3, f9] `a<b`\n- one [f1]\n- [x](javascript:alert(1))', ['f3', 'f1']);
  assert.ok(!html.includes('<img') && !html.includes('<a') && !html.includes('href'));
  assert.match(html, /<b>web<\/b>/);
  assert.match(html, /<code>a&lt;b<\/code>/);
  assert.match(html, /data-fact="f3"[^>]*>1<\/button>/);
  assert.match(html, /<ul><li><span class="orb-nb">one<button[^>]*>2<\/button><\/span><\/li>/);
  assert.ok(!html.includes('f9'), 'a fact that was never sent has no number');
});

test('evidence offers an action only where the fact has it and the answer asked for it', () => {
  const stop = { do: 'stop', pid: '7' };
  const facts = [{ id: 'f1', acts: [stop] }, { id: 'f2', acts: [stop] }, { id: 'f3', acts: [] }];
  const got = evidence({ text: 'Two [f2, f1].', facts, acts: [{ do: 'stop', fact: 'f1' }, { do: 'stop', fact: 'f3' }, { do: 'stop', fact: 'f8' }] });
  assert.deepEqual(got.map(f => [f.id, f.acts.length]), [['f2', 0], ['f1', 1], ['f3', 0]]);
});
