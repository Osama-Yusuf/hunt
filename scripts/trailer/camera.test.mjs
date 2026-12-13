import test from 'node:test';
import assert from 'node:assert/strict';
import {camera, mixCamera, screen, union} from './remotion/src/camera.mjs';

const viewport = {width:1280, height:800};
test('complete subjects stay inside the chrome at both ends and throughout a push', () => {
  const cases = [
    {x:0, y:0, w:1280, h:85},          // full-width subject at a window edge
    {x:1036, y:736, w:220, h:40},      // native toast
    {x:25, y:450, w:600, h:175},       // Home card
    {x:20, y:90, w:1240, h:660},       // large detail
    union({x:36,y:348,w:330,h:22},{x:721,y:380,w:108,h:24}),
  ];
  for (const box of cases) {
    const a = camera(box, viewport, 1.55);
    const b = camera(box, viewport, 3.25);
    for (let frame=0; frame<=60; frame++) {
      const {x,y,scale} = mixCamera(a,b,frame/60);
      assert.ok(x + box.x*scale >= 9);
      assert.ok(y + box.y*scale >= 9);
      assert.ok(x + (box.x+box.w)*scale <= screen.w-9);
      assert.ok(y + (box.y+box.h)*scale <= screen.h-9);
    }
  }
});
