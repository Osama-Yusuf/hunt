const test = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
globalThis.esc = s => String(s ?? '').replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
const { loadDashboardView } = require('./helpers/dashboard');
globalThis.HuntViews = { jobs: loadDashboardView(require.resolve('../public/js/views/jobs.js')) };
globalThis.Hunt ??= { sourceData: {} };
const R = require('../public/js/views/recipes.js');
const byId = id => R.RECIPES.find(r => r.id === id);
const rust = readFileSync(require.resolve('../src-tauri/src/sources/jobs/recipes.rs'), 'utf8');

test('every recipe has a home, a builder on the server and a form', () => {
  assert.equal(new Set(R.RECIPES.map(r => r.id)).size, R.RECIPES.length);
  for (const r of R.RECIPES) {
    assert.ok(R.CATEGORIES.some(c => c.id === r.category), r.id);
    if (r.id === 'weekly') continue;
    assert.ok(rust.includes(`"${r.id}"`), `${r.id} is built in recipes.rs`);
    for (const f of r.fields || []) assert.ok(rust.includes(`"${f.name}"`), `${r.id}: ${f.name} is read in recipes.rs`);
    const html = R.formHTML(r, null, ['launchd', 'cron']);
    assert.ok(html.includes(`name="kind" value="${r.sched.kind}"`) && html.includes('value="cron"'), r.id);
    assert.ok(!html.includes('data-k="keepalive"'), 'a chore must not restart the moment it ends');
    // the starting schedule fits both schedulers
    for (const s of ['launchd', 'cron']) assert.ok(HuntViews.jobs.toSchedule({ ...HuntViews.jobs.defaults, ...r.sched }, s), `${r.id} on ${s}`);
  }
});

test('labels name what the job is about, and a second one gets a number', () => {
  const l = (id, v, taken) => R.labelFor(byId(id), v, taken);
  assert.equal(l('folder', { dir: '~/Downloads/' }), 'dev.hunt.clean-downloads');
  assert.equal(l('folder', { dir: '~/Downloads' }, ['dev.hunt.clean-downloads']), 'dev.hunt.clean-downloads-2');
  assert.equal(l('site', { url: 'https://shop.example.com/a?b' }), 'dev.hunt.site-shop-example-com');
  for (const dir of ['~/$(id)`x`', "~/it's 100%\n", '~/中文', '', '~/' + 'x'.repeat(200)]) assert.equal(HuntViews.jobs.labelError(l('folder', { dir })), '', dir);
});

test('a job’s own values fill its form, escaped, with its schedule', () => {
  const job = { id: '1', kind: 'launchd', scope: 'user', loaded: true, label: 'dev.hunt.x', name: '<b>X</b>', schedule: { calendar: { Hour: 7, Minute: 5 } }, recipe: { id: 'folder', params: { dir: '~/a"><img src=x>', days: 9 } } };
  const html = R.formHTML(byId('folder'), job, ['launchd', 'cron']);
  assert.ok(!html.includes('<img') && html.includes('value="9"') && html.includes('value="07:05"') && !html.includes('name="scheduler"'));
  const kept = R.formHTML(byId('folder'), { ...job, schedule: { keepAlive: true, runAtLoad: true } }, ['launchd']);
  assert.ok(kept.includes('name="kind" value="keep"') && kept.includes('data-k="keep"'), 'never shown as something it is not');
  const made = R.madeHTML([job], job);
  assert.ok(!made.includes('<b>X') && made.includes('Daily at 07:05') && made.includes('data-do="delete"') && !made.includes('data-do="edit"') && made.includes('data-do="new"'));
});

test('a dry run is told in words', () => {
  const many = Array.from({ length: 15 }, (_, i) => `/x/${i}`).join('\n');
  assert.equal(R.outcome('go', { code: 0, stdout: '/x/a\n' }).title, '1 item would go to the Trash');
  assert.ok(R.outcome('go', { code: 0, stdout: many }).text.endsWith('and 3 more'));
  assert.equal(R.outcome('go', { code: 0, stdout: '' }).title, 'Nothing would move');
  const part = R.outcome('go', { code: 0, stdout: '/x/a\n', stderr: 'find: /x/b: Permission denied' });
  assert.ok(part.title.startsWith('1 item ') && part.text.includes('Permission denied'));
  assert.deepEqual(R.outcome('raw', { code: 1, stdout: '', stderr: 'ls: x: Operation not permitted' }), { bad: true, title: 'That didn’t work', text: 'ls: x: Operation not permitted' });
});
