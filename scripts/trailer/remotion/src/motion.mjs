import {spring} from 'remotion';
import {closeup, full, mixCamera} from './camera.mjs';
import {fps} from './edit.mjs';

export function rise(frame, duration) {
  return spring({frame, fps, durationInFrames: duration,
    config: {mass: 0.9, damping: 23, stiffness: 145, overshootClamping: true}});
}

export function framing(name, box, frame) {
  const detail = closeup(name, box);
  const reveal = ['search', 'storage', 'machines'].includes(name);
  const start = reveal ? full : mixCamera(full, detail, 0.72);
  return mixCamera(start, detail, rise(frame - (reveal ? 28 : 0), reveal ? 80 : 47));
}
