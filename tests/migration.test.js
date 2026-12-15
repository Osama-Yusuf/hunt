const test = require('node:test');
const assert = require('node:assert/strict');
const migrate = require('../public/js/migration.js');

test('preference migration resumes a failed write and preserves conflicts', () => {
  const entries = new Map([['devdock:view', 'grid'], ['devdock:tab', 'jobs'], ['hunt:tab', 'home']]);
  const storage = {
    get length() { return entries.size; },
    key: i => Array.from(entries.keys())[i], getItem: k => entries.get(k) ?? null,
    removeItem: k => entries.delete(k), setItem() { throw Error('quota'); },
  };
  assert.throws(() => migrate(storage), /quota/);
  assert.equal(entries.get('devdock:view'), 'grid');
  storage.setItem = (k, v) => entries.set(k, v);
  migrate(storage);
  migrate(storage);
  assert.deepEqual([...entries], [['hunt:tab', 'home'], ['hunt:view', 'grid'], ['hunt-migration:conflict:tab', 'jobs']]);
  storage.removeItem('hunt:tab');
  migrate(storage);
  assert.equal(storage.getItem('hunt:tab'), null);
  assert.equal(storage.getItem('hunt-migration:conflict:tab'), 'jobs');
});
