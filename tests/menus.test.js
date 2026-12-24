const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

function load(innerHeight) {
  const button = name => ({ name, focus() { context.document.activeElement = this; }, getClientRects: () => [1], closest: () => null, tabIndex: 0 });
  const buttons = ['a', 'b', 'c'].map(button), trigger = { ...button('trigger'), keyboard: false };
  const context = {
    window: { innerHeight, innerWidth: 1000 },
    MutationObserver: class { observe() {} },
    document: { activeElement: null, querySelector: () => trigger, addEventListener() {} },
  };
  const menu = { style: {}, offsetHeight: 276, open: true, classList: { contains: () => menu.open }, querySelector: () => buttons[0], querySelectorAll: () => buttons };
  trigger.matches = () => trigger.keyboard;
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../public/js/menus.js'), 'utf8'), context);
  const at = top => { trigger.getBoundingClientRect = () => ({ top, bottom: top + 20, right: 990 }); context.placeMenu(menu, trigger); return menu.style; };
  return { context, menu, buttons, trigger, at };
}

test('a row menu always fits the window', () => {
  const { at } = load(500);
  assert.equal(at(50).top, '74px');
  const up = at(400);
  assert.deepEqual([up.top, up.bottom], ['auto', '104px']);
  // too tall either way: the roomier side, and it scrolls
  const { at: small } = load(300);
  assert.deepEqual([small(150).bottom, small(150).maxHeight], ['154px', '138px']);
});

test('a row menu works from the keyboard', () => {
  const { context, menu, buttons, trigger, at } = load(800);
  at(50);
  assert.equal(context.document.activeElement, null, 'a click leaves focus alone');
  trigger.keyboard = true;
  at(50);
  assert.equal(context.document.activeElement, buttons[0]);
  const press = (key, shiftKey) => context.menuKey({ key, shiftKey, preventDefault() {}, stopImmediatePropagation() {} }, menu, () => { menu.open = false; });
  press('Tab'); assert.equal(context.document.activeElement, buttons[1]);
  press('ArrowUp'); press('ArrowUp'); assert.equal(context.document.activeElement, buttons[2]);
  press('Tab'); assert.equal(context.document.activeElement, buttons[0]);
  press('Tab', true); assert.equal(context.document.activeElement, buttons[2]);
  context.document.querySelector = () => null; // a live refresh took the button's class
  press('Escape');
  assert.equal(menu.open, false);
  assert.equal(context.document.activeElement, trigger);
  assert.equal(press('Escape'), false, 'a closed menu leaves the key to the page');
});

test('Tab stays inside an open dialog', () => {
  const { context, menu, buttons } = load(800);
  let held = 0;
  const tab = shiftKey => context.keepTab({ key: 'Tab', shiftKey, preventDefault() { held++; } }, menu);
  context.document.activeElement = buttons[2]; tab(); assert.equal(context.document.activeElement, buttons[0]);
  tab(true); assert.equal(context.document.activeElement, buttons[2]);
  context.document.activeElement = buttons[1]; tab(); assert.equal(held, 2, 'the browser moves between the rest');
  context.document.activeElement = null; tab(); assert.equal(context.document.activeElement, buttons[0]);
  buttons.length = 1; held = 0; tab(); tab(true); assert.equal(held, 2, 'a lone button keeps the focus');
});

// A page with an opener, and dialogs that come and go in the body
function page() {
  const handlers = {}, shown = [], body = {};
  let changed;
  const el = (name, buttons = []) => ({ name, isConnected: true, tabIndex: 0, getClientRects: () => [1], closest: () => null, focus() {
    const from = document.activeElement;
    document.activeElement = this;
    if (from !== body) handlers.focusout({ target: from, relatedTarget: this });
    handlers.focusin({ target: this });
  }, matches: s => s !== '.term-modal' || name === 'terminal', hasAttribute: () => true, contains: x => buttons.includes(x), querySelector: () => null, querySelectorAll: () => buttons });
  const document = { body, activeElement: body, addEventListener: (type, fn) => { handlers[type] = fn; }, querySelectorAll: () => shown, querySelector: () => null };
  const context = { window: {}, document, setTimeout: fn => fn(), MutationObserver: class { constructor(fn) { changed = fn; } observe() {} } };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../public/js/menus.js'), 'utf8'), context);
  const dialog = name => { const inside = [el(`${name} 1`), el(`${name} 2`)]; for (const b of inside) b.closest = s => s.includes('modal') ? d : null; const d = el(name, inside); d.closest = s => s.includes('modal') ? d : null; d.inside = inside; return d; };
  return { document, body, el, dialog,
    open(d) { shown.push(d); changed([{ addedNodes: [d], removedNodes: [] }]); },
    close(d) { shown.splice(shown.indexOf(d), 1); document.activeElement = body; changed([{ addedNodes: [], removedNodes: [d] }]); },
    blur() { const target = document.activeElement; document.activeElement = body; handlers.focusout({ target, relatedTarget: null }); },
    tab() { let held = false; handlers.keydown({ key: 'Tab', preventDefault() { held = true; } }); return held; } };
}

test('a dialog takes focus, keeps Tab, and gives focus back to what opened it', () => {
  const p = page(), opener = p.el('opener'), d = p.dialog('sheet');
  assert.equal(p.tab(), false, 'no dialog: Tab is the page\'s');
  opener.focus();
  p.open(d);
  assert.equal(p.document.activeElement, d);
  p.tab();
  assert.equal(p.document.activeElement, d.inside[0]);
  d.inside[1].focus(); p.tab();
  assert.equal(p.document.activeElement, d.inside[0]);
  p.close(d);
  assert.equal(p.document.activeElement, opener);
});

test('a dialog opened with nothing focused leaves nothing focused', () => {
  const p = page(), d = p.dialog('sheet');
  p.el('search').focus();
  p.blur();
  p.open(d); p.close(d);
  assert.equal(p.document.activeElement, p.body);
});

test('a terminal keeps its own Tab', () => {
  const p = page();
  p.open(p.dialog('terminal'));
  assert.equal(p.tab(), false);
});

test('only modal dialogs hold Tab, not the Ask Hunt panel beside the page', () => {
  const src = fs.readFileSync(path.join(__dirname, '../public/js/menus.js'), 'utf8');
  const selector = src.match(/const DIALOGS = '([^']+)'/)[1];
  assert.doesNotMatch(selector, /role="dialog"/);
  const orb = fs.readFileSync(path.join(__dirname, '../public/js/orb.js'), 'utf8');
  assert.doesNotMatch(orb, /aria-modal|class="modal/);
});
