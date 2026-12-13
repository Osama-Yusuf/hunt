// Camera geometry in dashboard CSS pixels. Leave an inset around the entire
// subject, including cards against a viewport edge and the bottom-right toast.
export const screen = { w:1680, h:690 };
export function union(...boxes) {
  const x = Math.min(...boxes.map(r => r.x));
  const y = Math.min(...boxes.map(r => r.y));
  return { x, y, w:Math.max(...boxes.map(r => r.x+r.w))-x, h:Math.max(...boxes.map(r => r.y+r.h))-y };
}

const clamp = (value, min, max) => Math.min(max, Math.max(min, value));
export function camera(box, viewport, maximum = 3.2) {
  const scale = Math.min(maximum, (screen.w-120)/box.w, (screen.h-108)/box.h);
  const left = (screen.w - scale*box.w)/2 - scale*box.x;
  const top = (screen.h - scale*box.h)/2 - scale*box.y;
  // Prefer native context over blank space, preserving a rim for edge targets.
  return {
    scale,
    x:clamp(left, Math.min(0, screen.w - viewport.width*scale) - 28, 28),
    y:clamp(top, Math.min(0, screen.h - viewport.height*scale) - 28, 28),
  };
}
export function mixCamera(from, to, t) {
  const mix = key => from[key] + (to[key] - from[key])*t;
  return { x:mix('x'), y:mix('y'), scale:mix('scale') };
}
