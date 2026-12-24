const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

// keys.js against a fake page: buttons by selector, a click log, badges appended to them
function load(dom) {
  const listeners = {}, clicked = [];
  const btn = name => ({ name, offsetParent: {}, tagName: 'BUTTON', badges: [], click() { clicked.push(name); }, appendChild(b) { this.badges.push(b.textContent); } });
  const els = Object.fromEntries(Object.entries(dom).map(([sel, names]) => [sel, names.map(btn)]));
  const document = {
    documentElement: { classList: { add() {}, remove() {} } },
    getElementById: () => null,
    querySelectorAll: sel => els[sel] || [],
    createElement: () => ({}),
    addEventListener: (t, fn) => (listeners[t] ||= []).push(fn),
  };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../public/js/keys.js'), 'utf8'),
    { document, window: { addEventListener() {} }, requestAnimationFrame: fn => fn(), cancelAnimationFrame() {} });
  const key = e => (listeners.keydown || []).forEach(fn => fn({ code: '', key: '', preventDefault() {}, ...e }));
  return { key, clicked, els };
}
const GROUPS = '.k8s-groups [role="tab"]', TYPES = '.subtabs:not(.k8s-groups) [role="tab"]';

test('Kubernetes: ⌃n picks the resource group, ⌥n the type inside it', () => {
  const { key, clicked, els } = load({ [GROUPS]: ['Workloads', 'Network', 'Config', 'Cluster'], [TYPES]: ['Pods', 'Deployments'], '.pattern': ['p1'] });
  key({ code: 'Digit3', ctrlKey: true });
  key({ code: 'Digit2', altKey: true });
  key({ code: 'Digit9', ctrlKey: true }); // no 9th group: nothing
  assert.deepEqual(clicked, ['Config', 'Deployments']);
  key({ key: 'Control', ctrlKey: true });
  assert.deepEqual(els[GROUPS].map(b => b.badges[0]), ['1', '2', '3', '4'], 'badges on the groups');
  assert.equal(els['.pattern'][0].badges.length, 0);
});

test('Docker: no groups shown, ⌃n stays on the pattern chips', () => {
  const { key, clicked } = load({ [TYPES]: ['Containers', 'Images'], '.pattern': ['Dangling', 'Old'] });
  key({ code: 'Digit2', ctrlKey: true });
  key({ code: 'Digit2', altKey: true });
  assert.deepEqual(clicked, ['Old', 'Images']);
});

test('⌥ with a digit in a text field types its character', () => {
  const { key, clicked, els } = load({ [TYPES]: ['Containers', 'Images'], '.pattern': ['Dangling'] });
  const target = { closest: () => ({}) };
  let kept = true;
  const press = e => key({ target, preventDefault() { kept = false; }, ...e });
  press({ key: 'Alt', altKey: true });
  press({ code: 'Digit2', key: '€', altKey: true });
  assert.deepEqual([clicked, els[TYPES][0].badges, kept], [[], [], true]);
  press({ code: 'Digit1', ctrlKey: true }); // ⌃ types nothing
  assert.deepEqual(clicked, ['Dangling']);
});
