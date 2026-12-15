const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { runDashboardScript } = require('./helpers/dashboard');

test('Home sends the displayed agent start time as a number', async () => {
  const calls = [];
  const context = {
    document: { getElementById() {}, addEventListener() {} }, HuntViews: {},
    closeAllMenus() {}, confirmDialog: async () => true, showToast() {},
    sourceAction: async (_, __, payload) => { calls.push(payload); return true; },
  };
  runDashboardScript(fs.readFileSync('public/js/views/home.js', 'utf8'), context);
  await context.HuntViews.home.stop('a37:12000,a38');
  assert.equal(calls[0].startedAt, 12000);
  assert.equal(calls[1].startedAt, undefined);
});
