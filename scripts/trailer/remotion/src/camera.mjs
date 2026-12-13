// Source coordinates stay in window points. The video supplies two pixels per point.
export const full = {x: 0, y: 0, w: 1400, h: 850, scale: 1.08};
const clamp = (value, max) => Math.min(Math.max(value, 0), max);

function crop(cx, cy, w, h) {
  return {x: clamp(cx - w / 2, full.w - w), y: clamp(cy - h / 2, full.h - h),
    w, h, scale: Math.min(1792 / w, 850 / h)};
}

export function closeup(name, box) {
  const {x, y, w, h} = box;
  switch (name) {
    case 'search': return crop(x + w * 0.28, y + h, 745, 346);
    // Keep the port on the left and the native chip tooltip on the right.
    case 'owner': return crop(x + w * 0.295, y - h * 1.6, 864, 380);
    case 'sessions': return crop(x + w * 0.29, y + h * 0.42, 825, 386);
    case 'storage': return crop(x + w * 0.40, y + h * 0.82, 865, 403);
    case 'machines': return crop(x + w * 0.25, y + h / 2, 728, 345);
    default: return crop(x + w / 2, y + h / 2, w + 54, h + 47);
  }
}

export function mixCamera(from, to, t) {
  const mix = key => from[key] + (to[key] - from[key]) * t;
  const w = mix('w'), h = mix('h');
  const extent = key => from[key] * from.scale * (1 - t) + to[key] * to.scale * t;
  const scale = Math.min(extent('w') / w, extent('h') / h);
  return {x: mix('x'), y: mix('y'), w, h, scale};
}
