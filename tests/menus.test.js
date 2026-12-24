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
