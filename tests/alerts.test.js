const test = require('node:test');
const assert = require('node:assert');
const { readFileSync } = require('node:fs');
const { runDashboardScript } = require('./helpers/dashboard.js');

const source = readFileSync(require.resolve('../public/js/alerts.js'), 'utf8').replace(/if \(typeof module[\s\S]*$/, '');

// The pane with a stand-in for its element: enough to run its handlers without a browser
function pane({ reply = () => ({ ok: true, body: {} }), confirm = true } = {}) {
  const calls = [], toasts = [], on = {}, els = { alertsBody: { innerHTML: '', querySelector: () => null, addEventListener: (t, f) => { on[t] = f; } }, alertFormError: { textContent: '' } };
  const context = {
    document: { activeElement: null, body: {}, getElementById: id => els[id] || null },
    showToast: (...a) => toasts.push(a), confirmDialog: async () => confirm,
    fetch: async (url, opts) => { calls.push([url, opts && JSON.parse(opts.body)]); const r = reply(url, opts); if (!r) throw new Error('refused'); return { ok: r.ok, json: async () => r.body }; },
  };
  const alerts = runDashboardScript(`${source};const settingsAre = s => { currentSettings = s; }; Object.assign({ settingsAre }, HuntAlerts)`, context);
  alerts.bind(els.alertsBody);
  return { alerts, calls, toasts, on, els };
}
const channel = extra => ({ id: 'c1', service: 'ntfy', name: 'Phone', address: 'ntfy.sh/\u2022\u2022\u2022', events: ['offline'], token: false, error: null, sent: null, ...extra });
const list = (...channels) => ({ mac: { id: 'mac', events: [] }, channels, demo: false });
const card = (id, kinds) => ({ querySelectorAll: () => kinds.map(kind => ({ dataset: { kind } })), querySelector: () => ({}) });

test('the pane lists the Mac first, then channels, and escapes what they hold', () => {
  const html = pane().alerts.html(list(channel({ name: '<img src=x>', error: 'It said <b>no</b>' })), {});
  assert.ok(html.indexOf('This Mac') < html.indexOf('&lt;img'));
  assert.ok(!html.includes('<img') && !html.includes('<b>no'));
  assert.match(html, /role="alert">It said &lt;b&gt;no/);
  assert.strictEqual((html.match(/type="checkbox"/g) || []).length, 12);
  assert.strictEqual((html.match(/ checked>/g) || []).length, 1, 'nothing is on that was not turned on');
});

test('the demo says it sends nothing', () => {
  assert.match(pane().alerts.html({ ...list(), demo: true }, {}), /made up, and nothing is sent/);
});

test('it says where a notification already comes from', () => {
  const { macNote } = pane().alerts;
  assert.strictEqual(macNote(['ports', 'disk'], { notifications: false }), '');
  assert.match(macNote(['ports'], { notifications: true }), /Desktop notifications in General/);
  assert.match(macNote(['disk'], { diskLowAlert: true, notifications: true }), /from Storage/);
});

test('the note follows a switch changed on another pane', async () => {
  const p = pane({ reply: () => ({ ok: true, body: { ...list(), mac: { id: 'mac', events: ['ports'] } } }) });
  p.alerts.note(); // nothing loaded yet
  await p.alerts.load();
  const note = { textContent: '' };
  p.els.alertsBody.querySelector = sel => sel.endsWith('.al-note') ? note : null;
  p.alerts.settingsAre({ notifications: true });
  p.alerts.note();
  assert.match(note.textContent, /Desktop notifications in General/);
  p.alerts.settingsAre({ notifications: false });
  p.alerts.note();
  assert.strictEqual(note.textContent, '');
});

test('a change saves that channel alone and never reaches the settings save', async () => {
  const p = pane({ reply: () => ({ ok: true, body: list(channel()) }) });
  await p.alerts.load();
  let stopped = 0;
  p.on.change({ stopPropagation: () => stopped++, target: { dataset: { of: 'c1' }, closest: () => card('c1', ['offline', 'disk']) } });
  p.on.change({ stopPropagation: () => stopped++, target: { dataset: { of: 'new' } } });
  await new Promise(setImmediate);
  assert.strictEqual(stopped, 2);
  assert.deepStrictEqual(JSON.parse(JSON.stringify(p.calls.slice(1))), [['/api/alerts/set', { id: 'c1', events: ['offline', 'disk'] }]]);
});

test('a failed save says why and puts the choice back', async () => {
  const p = pane({ reply: url => url.endsWith('/set') ? { ok: false, body: { error: 'Could not save your alerts' } } : { ok: true, body: list(channel()) } });
  await p.alerts.load();
  const boxes = ['offline', 'disk'].map(kind => ({ dataset: { kind }, checked: true }));
  p.els.alertsBody.querySelector = () => ({ querySelectorAll: () => boxes });
  p.on.change({ stopPropagation() {}, target: { dataset: { of: 'c1' }, closest: () => card('c1', ['offline', 'disk']) } });
  await new Promise(setImmediate);
  assert.deepStrictEqual(boxes.map(b => b.checked), [true, false]);
  assert.match(p.toasts[0][0], /Could not save your alerts/);
});

test('a failed test shows its reason in the card', async () => {
  const p = pane({ reply: url => url.endsWith('/test') ? { ok: false, body: { error: "Discord doesn't know this webhook" } } : { ok: true, body: list(channel()) } });
  await p.alerts.load();
  const status = {}, button = { dataset: { test: 'c1' }, closest: () => ({ querySelector: () => status }) };
  p.els.alertsBody.querySelector = () => button;
  p.on.click({ target: { closest: () => button } });
  await new Promise(setImmediate);
  assert.match(status.innerHTML, /role="alert">Discord doesn&#39;t know this webhook\./);
  assert.ok(!button.disabled && button.textContent === 'Send test');
});

test('two quick changes that both fail go back to what was saved', async () => {
  const p = pane({ reply: url => url.endsWith('/set') ? { ok: false, body: { error: 'No' } } : { ok: true, body: list(channel()) } });
  await p.alerts.load();
  const boxes = ['offline', 'disk', 'cpu'].map(kind => ({ dataset: { kind }, checked: true }));
  p.els.alertsBody.querySelector = () => ({ querySelectorAll: () => boxes });
  for (const on of [['offline', 'disk'], ['offline', 'disk', 'cpu']]) p.on.change({ stopPropagation() {}, target: { dataset: { of: 'c1' }, closest: () => card('c1', on) } });
  await new Promise(setImmediate);
  assert.deepStrictEqual(boxes.map(b => b.checked), [true, false, false]);
});

test('a failed test is still shown when the pane was drawn again meanwhile', async () => {
  const p = pane({ reply: url => url.endsWith('/test') ? { ok: false, body: { error: 'Too slow' } } : { ok: true, body: list(channel()) } });
  await p.alerts.load();
  const drawn = () => { const status = {}; return { status, dataset: { test: 'c1' }, closest: () => ({ querySelector: () => status }) }; };
  const [old, fresh, add] = [drawn(), drawn(), { dataset: { add: 'ntfy' } }];
  p.els.alertsBody.querySelector = () => old;
  p.on.click({ target: { closest: () => old } });
  p.els.alertsBody.querySelector = sel => sel.startsWith('[data-test') ? fresh : null;
  await new Promise(setImmediate);
  assert.match(fresh.status.innerHTML, /Too slow/);
  p.on.click({ target: { closest: () => add } });
  assert.match(p.els.alertsBody.innerHTML, /Too slow/, 'and drawn again later');
});

test('it says that names leave the Mac, and when the file could not be read', () => {
  const { html } = pane().alerts;
  assert.match(html(list(), {}), /machines, processes, containers, disks and project folders/);
  assert.match(html({ ...list(), unread: 'Kept <aside>' }, {}), /role="alert">Kept &lt;aside&gt;\./);
});

test('removing asks first', async () => {
  const p = pane({ confirm: false, reply: () => ({ ok: true, body: list(channel()) }) });
  await p.alerts.load();
  const button = { dataset: { remove: 'c1' } };
  p.on.click({ target: { closest: () => button } });
  await new Promise(setImmediate);
  assert.strictEqual(p.calls.length, 1);
});
