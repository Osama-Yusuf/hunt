import assert from 'node:assert/strict';
import test from 'node:test';
import { readFile } from 'node:fs/promises';
import { at, bezier, pointer, FPS, FRAMES, POSTER, shots } from './timeline.mjs';
import { fixedSeed, EPOCH } from './dashboard.mjs';
import { numbered } from './encode.mjs';

test('every numbered frame has exactly one shot and the intended duration', () => {
  const counts = new Map();
  for (let i = 0; i < FRAMES; i++) {
    const { shot } = at(i);
    counts.set(shot, (counts.get(shot) || 0) + 1);
  }
  assert.deepEqual([...counts.keys()], shots.map(([, key]) => key));
  assert.deepEqual([...counts.values()], [144,96,192,180,216,96,96,96,96,132]);
  assert.equal(FRAMES/FPS, 22.4);
  assert.equal(numbered(0), '000000.png');
  assert.equal(numbered(FRAMES-1), '001343.png');
  for (const invalid of [-1, FRAMES, 1.5, NaN]) assert.throws(() => at(invalid), RangeError);
});

test('beziers invert their x coordinate, hold endpoints and permit spring overshoot', () => {
  for (const args of [[.22,1,.36,1],[.45,0,.25,1]]) {
    const samples = Array.from({length:101}, (_, i) => bezier(...args, i/100));
    assert.equal(samples[0], 0);
    assert.equal(samples.at(-1), 1);
    assert.deepEqual(samples, samples.toSorted((a,b) => a-b));
  }
  assert.ok(Math.abs(bezier(.1,.1,.7,.7,.37)-.37) < .00001);
  assert.ok(bezier(.2,1.45,.4,1,.65) > 1);
});

test('typing, action payoffs and the quiet owner hold land on their cues', () => {
  assert.deepEqual([173,174,185,186,191,196,200].map(f => at(f).plate),
    ['ports','input0','input0','input1','input2','input3','input4']);
  for (let i = 269; i < 432; i++) assert.deepEqual(at(i), at(POSTER));
  assert.equal(POSTER/FPS, 6);
  assert.equal(at(499).overlay, 'terminal');
  assert.equal(at(683).overlay, 'confirm');
  assert.equal(at(760).overlay, 'toast');
  assert.deepEqual(at(1343), { ...at(0), shot:'end' });
  assert.equal(at(1324).endAlpha, 1);
});

test('cursor arrives seven frames before click and settles to rest', () => {
  for (let f = 23; f <= 30; f++) {
    const p = pointer(f, 30);
    assert.equal(p.dx, 0);
    assert.ok(Math.abs(p.dy) < 1e-8);
    assert.equal(p.alpha, 1);
  }
  assert.equal(pointer(30,30).ring, 0);
  assert.equal(pointer(35,30).scale, .92);
  assert.equal(pointer(50,30).alpha, 0);
});

test('frozen data retains the port owner, branch, build estimate and separate waiting agent', async () => {
  const seed = JSON.parse(await readFile(new URL('../../src-tauri/src/demo.json', import.meta.url), 'utf8'), fixedSeed);
  const dev = seed.ports.find(p => p.port === 3000);
  assert.equal(dev.launcher.name, 'Claude Code');
  assert.equal(dev.launcher.cwd, '/Users/demo/code/storefront');
  assert.equal(dev.branch, 'feat/checkout');
  assert.equal(dev.lastActive, EPOCH);
  assert.equal(seed.home.items.find(i => i.type === 'cpu').value, 246);
  assert.equal(seed.home.items.find(i => i.type === 'needs-you').subject.name, 'payments');
  assert.equal(seed.storageClean.find(i => i.title === 'mobile-api/target').size, 17_800_000_000);
});
