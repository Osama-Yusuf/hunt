import test from 'node:test';
import assert from 'node:assert/strict';
import {fps, sourceFrame, timeline} from './remotion/src/edit.mjs';

const beats = ['home', 'search', 'kill', 'sessions', 'containers', 'apps', 'agents', 'machines', 'storage', 'jobs']
  .map((name, i) => ({name, t: i * 5, caption: name}));

test('one continuous take, with speedup confined to measured cursor travel', () => {
  const moves = beats.map(b => [b.t + 1, b.t + 4]);
  const edit = timeline(beats, {seconds: 49, moves});
  assert.ok(edit.rate > 1 && edit.rate <= 1.5);
  assert.equal(sourceFrame(0, edit), 0);
  assert.equal(sourceFrame(edit.frames - 1, edit), 49 * fps - 1);
  for (let f = 1; f < edit.frames; f++) {
    const step = sourceFrame(f, edit) - sourceFrame(f - 1, edit);
    assert.ok(step >= 1 && step <= 2);
    if (!edit.moves.some(([a, b]) => f >= a * fps && f - 1 <= b * fps)) assert.equal(step, 1);
  }
  for (const b of edit.beats) assert.ok(Math.abs(sourceFrame(b.frame, edit) - b.t * fps) <= 1);
});

test('rejects incomplete cues and overlapping travel', () => {
  assert.throws(() => timeline(beats.slice(1), {seconds: 49, moves: []}));
  assert.throws(() => timeline(beats, {seconds: 49, moves: [[2, 4], [3, 5]]}));
});
