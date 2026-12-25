const test = require('node:test');
const assert = require('node:assert/strict');
const { readdirSync, readFileSync } = require('node:fs');
const { join } = require('node:path');
const vm = require('node:vm');
const { loadDashboardBase } = require('./helpers/dashboard');

test('a value in an inline handler stays a value, whatever is in it', () => {
  const evil = `');fetch('/x');(' " \\ </b> &#39; \n`;
  const html = `f(${loadDashboardBase().js(evil)})`;
  assert.ok(!/["'<>]/.test(html));
  const seen = html.replace(/&(?:#39|quot|lt|gt|amp);/g, e => ({ '&#39;': "'", '&quot;': '"', '&lt;': '<', '&gt;': '>', '&amp;': '&' }[e])); // what the browser runs
  let got; vm.runInNewContext(seen, { f: v => { got = v; } });
  assert.equal(got, evil);
});

// '${esc(x)}' looks safe in an onclick and isn't: the browser undoes &#39; before running it. Use js(x) or data-*
test('no script puts esc inside quotes in a handler', () => {
  const root = join(__dirname, '../public/js');
  for (const f of readdirSync(root, { recursive: true }).filter(f => f.endsWith('.js'))) {
    readFileSync(join(root, f), 'utf8').split('\n').forEach((l, i) => assert.ok(!/\('?[^"`]*'\$\{esc(ape)?\(/.test(l), `${f}:${i + 1}`));
  }
});
