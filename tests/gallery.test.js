const test = require('node:test');
const assert = require('node:assert/strict');
globalThis.esc = s => String(s ?? '').replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
const { loadDashboardView } = require('./helpers/dashboard');
const G = loadDashboardView(require.resolve('../public/js/gallery.js'));
require('./fixtures/gallery-demo.js');
const { items, categories, featured } = globalThis.GalleryDemo;
const page = o => G.browseHTML({ items, categories, featured, verb: 'Set up', view: 'discover', q: '', ...o });
const ids = html => [...html.matchAll(/data-item="([^"]+)"/g)].map(m => m[1]);

test('search ranks names over tags over blurbs, and every word must match', () => {
  assert.deepEqual(G.search(items, 'clean', categories).map(i => i.id).slice(0, 1), ['folder']);
  assert.deepEqual(G.search(items, 'UPTIME').map(i => i.id), ['site']);
  assert.deepEqual(G.search(items, 'folder night').map(i => i.id), ['docs']);
  assert.deepEqual(G.search(items, 'keep watch tls', categories).map(i => i.id), ['cert']);
  assert.deepEqual(G.search(items, 'zzz'), []);
  assert.equal(G.search(items, '  '), items);
});

test('progress with new numbers moves the last step, new words add one', () => {
  let s = [];
  for (const t of ['Pulling 3%', 'Pulling 41.5%', 'Pulling 900 KB/s', 'Layer 1 of 8', 'Layer 2 of 8', '', 'Starting', 'Starting']) s = G.addStep(s, t);
  assert.deepEqual(s, ['Pulling 900 KB/s', 'Layer 2 of 8', 'Starting']);
});

test('arrow keys pick the nearest control that way', () => {
  const at = (left, top) => ({ left, top, right: left + 100, bottom: top + 40 });
  const grid = [at(0, 0), at(120, 0), at(0, 60), at(120, 60), at(0, 200)];
  assert.equal(G.towards(grid[0], grid, 'down'), 2);
  assert.equal(G.towards(grid[3], grid, 'left'), 2);
  assert.equal(G.towards(grid[3], grid, 'up'), 1);
  assert.equal(G.towards(grid[2], grid, 'left'), -1);
  assert.equal(G.towards(grid[4], grid, 'right'), -1, 'left and right stay on the row');
});

test('the front page leads with the featured items, then a few per category', () => {
  const html = page();
  assert.deepEqual(ids(html).slice(0, 3), featured);
  assert.match(html, /See all 5</);
  assert.equal(ids(html).includes('long'), false, 'the fifth waits behind See all');
  assert.deepEqual(ids(page({ view: 'clean' })), ['folder', 'slow', 'bad', 'on', 'long']);
  assert.deepEqual(ids(page({ view: 'installed' })), ['on']);
  assert.match(G.navHTML({ items, categories, view: 'installed', q: '' }), /data-view-to="installed" aria-current/);
  assert.doesNotMatch(G.navHTML({ items: items.filter(i => !i.installed), categories, view: 'discover', q: '' }), /Installed/);
});

test('names and searches are text, never markup', () => {
  const bad = '<img src=x onerror=alert(1)>';
  assert.ok(!page({ q: bad }).includes('<img src=x'));
  assert.ok(!page({ items: [{ id: bad, name: bad, blurb: bad, badge: bad, category: 'clean', tint: '"><u>' }], featured: [bad] }).match(/<img src=x|"><u>/));
});

test('colours too dark or too light for a theme fall back to grey', () => {
  assert.equal(G.tintOf({ tint: '#000000' }), 'var(--text-muted)');
  assert.equal(G.tintOf({ tint: '#ffffff' }), 'var(--text-muted)');
  assert.equal(G.tintOf({ tint: '#2496ed' }), '#2496ed');
  assert.equal(G.tintOf({}), 'var(--accent)');
});

test('an unlisted category still shows and a tint is only ever a colour', () => {
  const items = [{ id: 'a', name: 'A', category: 'x' }, { id: 'b', name: 'B', category: 'gone' }];
  assert.deepEqual(G.sections(items, [{ id: 'x', name: 'X' }]).map(c => [c.name, c.items.length]), [['X', 1], ['More', 1]]);
  assert.deepEqual(G.sections(items, []).map(c => [c.name, c.items.length]), [['All', 2]]);
  assert.equal(G.tintOf({ tint: 'red;display:none' }), 'var(--accent)');
  assert.equal(G.tintOf({ tint: 'var(--green)' }), 'var(--green)');
});

test('a done page’s own main button takes the lead from Done, and only a web address becomes a link', () => {
  const lead = html => html.match(/class="btn-primary"[^>]*>([^<]*)</)[1];
  assert.equal(lead(G.doneHTML()), 'Done');
  const open = G.doneHTML({ label: '<b>Open', href: 'http://localhost:8080/?a="b' });
  assert.ok(lead(open) === '&#60;b&#62;Open' && open.includes('<a ') && open.includes('a=&#34;b"') && open.includes('btn-cancel" data-done>Done'));
  assert.ok(G.doneHTML({ label: 'Show', run() {} }).includes('<button type="button" class="btn-primary" data-primary>Show'));
  assert.equal(G.doneHTML({ label: 'x', href: 'javascript:alert(1)' }), G.doneHTML());
});

test('a small featured card says Installed under its text', () => {
  const html = page({ items: items.map(i => ({ ...i, installed: true })) });
  assert.match(html.slice(html.indexOf('data-item="site"')), /^[^]*?gal-hero-t">[^]*?gal-on[^]*?<\/span><\/span><\/button>/);
});
