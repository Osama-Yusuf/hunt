const test = require('node:test');
const assert = require('node:assert/strict');
const CleanProgress = require('../public/js/views/storage.js');

test('last_completed_step_beats_late_stop', () => {
  const run = new CleanProgress(1);
  assert.equal(run.skip(true), false);
  run.stopRequested = true;
  assert.equal(run.label, 'Stopping…');
  run.finishStep(0, 'command', {freed: 256, size: 4096});
  run.done = true;
  assert.equal(run.label, 'Cleaned');
});

test('stop_label_requires_interrupted_or_skipped_work', () => {
  const interrupted = new CleanProgress(1);
  interrupted.finishStep(0, 'command', {stopped: true});
  interrupted.done = true;
  assert.equal(interrupted.label, 'Stopped');
  for (const picked of [true, false]) {
    const run = new CleanProgress(2);
    run.finishStep(0, 'command', {freed: 256, size: 4096});
    run.stopRequested = true;
    assert.equal(run.skip(picked), true);
    run.done = true;
    assert.equal(run.label, picked ? 'Stopped' : 'Cleaned');
  }
});

test('finished_pill_is_full_after_trailing_unpicks', () => {
  const run = new CleanProgress(3);
  run.finishStep(0, 'command', {freed: 256, size: 4096});
  assert.equal(run.freed, 256);
  assert.equal(run.fraction, 1 / 3);
  assert.equal(run.skip(false), true);
  assert.equal(run.skip(false), true);
  run.done = true;
  assert.equal(run.fraction, 1);
  assert.equal(run.label, 'Cleaned');
});

test('finished_projection_uses_reported_bytes', () => {
  for (const freed of [0, 250]) {
    const run = new CleanProgress(2);
    assert.deepEqual(run.projection(1000, 5000, 2000), { freeAfter: 3000, gainPercent: 40 });
    run.finishStep(0, 'command', { freed, size: 1500 });
    run.finishStep(1, 'command', { stopped: true });
    run.done = true;
    assert.deepEqual(run.projection(1000, 5000, 2000), { freeAfter: 1000 + freed, gainPercent: freed / 50 });
  }
});

test('free_after_leaves_out_what_only_moves_to_the_trash', () => {
  const picked = [{ how: 'delete', size: 300 }, { how: 'trash', size: 500 }, { how: 'command', size: 200 }];
  assert.equal(CleanProgress.estimate(picked), 500);
});

const fmt = b => `${b}B`, esc = s => String(s);

test('disk_picker_lists_a_single_disk_with_kind_and_space', () => {
  const html = CleanProgress.volOptions([{ name: 'Macintosh HD', path: '/', kind: 'internal', boot: true, total: 500, free: 100 }], esc);
  assert.equal((html.match(/<option/g) || []).length, 2, "the disk, then Scan a folder");
  assert.match(html, />Macintosh HD · Internal</);
  assert.equal(CleanProgress.volSpace({ total: 500, free: 100 }, fmt), '100B free of 500B');
  const sd = { name: 'SD', path: '/Volumes/SD', kind: 'removable', removable: true, total: 9, free: 1 };
  assert.match(CleanProgress.volOptions([sd], esc), /SD · Removable/);
  assert.equal(CleanProgress.volIcon(sd), 'ext');
  assert.match(CleanProgress.volOptions([{ name: 'NAS', path: '/Volumes/NAS', kind: 'network', total: 9, free: 1 }], esc), /NAS · Network/);
  assert.match(CleanProgress.volOptions([{ name: 'USB', path: '/Volumes/USB', kind: 'external', total: 9, free: 1 }], esc), /USB · External/);
});

test('snapshots_and_purgeable_get_their_own_lines', () => {
  const lines = CleanProgress.systemLines({ disk: { purgeable: 7 }, hidden: { snapshots: { count: 3, measured: 2, measuredBytes: 40 } } }, fmt);
  assert.deepEqual(lines.map(l => [l.key, l.size]), [['snapshots', 'about 40B'], ['purgeable', 'about 7B']]);
  assert.equal(CleanProgress.systemLines({ disk: {}, hidden: { snapshots: { count: 2, measured: 0 } } }, fmt)[0].size, 'Size unknown');
  assert.equal(CleanProgress.systemLines({ disk: {}, hidden: { snapshots: { count: 1, measured: 1, measuredBytes: 0 } } }, fmt)[0].size, '0B', 'no "about" on a zero');
});

test('folders_needing_full_disk_access_are_counted_not_zeroed', () => {
  const s = fda => ({ fda, scan: { at: 5 }, hidden: { folders: { home: { count: 8, measuredBytes: 0 } } } });
  assert.equal(CleanProgress.accessCount(s(false), 'no'), 0, 'Not now hides it');
  assert.equal(CleanProgress.accessCount(s(false), '1'), 8, 'an old asked marker is not a dismissal');
  assert.equal(CleanProgress.accessCount(s(false), 'grant:5'), 0, 'hidden after Grant');
  assert.equal(CleanProgress.accessCount(s(false), 'grant:4'), 8, 'back after the next scan');
  assert.equal(CleanProgress.accessCount(s(false)), 8);
  assert.equal(CleanProgress.accessCount(s(true)), 0);
  assert.equal(CleanProgress.accessCount({ fda: false }), 0);
});

test('the disk picker ends with Scan a folder, which asks the Finder', () => {
  const esc = s => String(s);
  const html = CleanProgress.volOptions([{ name: 'Macintosh HD', path: '/', kind: 'internal', boot: true, encrypted: true }, { name: 'src', path: '/Users/me/src', kind: 'folder', host: { name: 'Macintosh HD', free: 5 } }], esc);
  assert.match(html, /Macintosh HD · Encrypted startup disk/);
  assert.match(html, /src · Folder/);
  assert.ok(html.endsWith(`<option value="${CleanProgress.FOLDER}">Scan a folder…</option>`));
  assert.doesNotMatch(CleanProgress.volOptions([], esc, true), /Scan a folder/, 'not in demo mode');
});
