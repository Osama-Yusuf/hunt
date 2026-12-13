import test from 'node:test';
import assert from 'node:assert/strict';
import {closeup, full, mixCamera} from './remotion/src/camera.mjs';
import {duration, shots, sourceFrame} from './remotion/src/edit.mjs';

test('a push keeps the aperture on stage and the complete target card in view', () => {
  for (const box of [
    {x: 34, y: 428, w: 436, h: 190},
    {x: 482, y: 428, w: 436, h: 190},
    {x: 34, y: 668, w: 436, h: 156},
  ]) {
    const detail = closeup('runaway', box);
    for (let i = 0; i <= 60; i++) {
      const {x, y, w, h, scale} = mixCamera(full, detail, i / 60);
      assert.ok(w * scale <= 1793 && h * scale <= 920);
      assert.ok(x <= box.x && y <= box.y);
      assert.ok(x + w >= box.x + box.w && y + h >= box.y + box.h);
      assert.ok(x >= 0 && y >= 0 && x + w <= 1400.001 && y + h <= 850.001);
    }
  }
});

test('22 seconds at 60 Hz, with a monotonic ramp through each hold', () => {
  assert.equal(duration, 1320);
  for (const {frames} of shots) {
    assert.equal(sourceFrame(15, frames), 15);
    assert.ok(sourceFrame(frames - 1, frames) > frames);
    for (let f = 1; f < frames; f++) assert.ok(sourceFrame(f, frames) > sourceFrame(f - 1, frames));
  }
});
