// All times are integer frames at 60 Hz. The last sample equals the first.
export const FPS = 60;
export const FRAMES = 1344;
export const POSTER = 360;
export const shots = [
  [0, 'intro', 'What started the server on port 3000?'],
  [144, 'search', 'Search Ports'],
  [240, 'owner', 'Claude Code started it.'],
  [432, 'session', 'Open its terminal.'],
  [612, 'cpu', 'Stop the runaway server.'],
  [828, 'memory', 'Catch a memory leak.'],
  [924, 'waiting', 'Jump to a waiting agent.'],
  [1020, 'storage', 'See what cleanup frees.'],
  [1116, 'machine', 'Check a remote machine.'],
  [1212, 'end', 'Hunt'],
];

const clamp = x => Math.max(0, Math.min(1, x));
const progress = (frame, start, length) => clamp((frame - start) / length);
const cubic = (a, b, t) => 3 * (1-t)**2 * t * a + 3 * (1-t) * t*t * b + t**3;

// Invert x(t) before sampling y(t), as CSS cubic-bezier does.
export function bezier(x1, y1, x2, y2, x) {
  if (x <= 0 || x >= 1) return clamp(x);
  let lo = 0, hi = 1;
  for (let i = 0; i < 18; i++) {
    const t = (lo + hi) / 2;
    if (cubic(x1, x2, t) < x) lo = t;
    else hi = t;
  }
  return cubic(y1, y2, (lo + hi) / 2);
}
const out = x => bezier(.22, 1, .36, 1, x);
const move = x => bezier(.45, 0, .25, 1, x);

// A shallow arc, a seven-frame rest at the target, then the press and ring.
export function pointer(frame, click) {
  const travel = bezier(.45, 0, .25, 1, progress(frame, click - 30, 23));
  const age = frame - click;
  return {
    dx: 146 * (travel - 1), dy: 57 * (1 - travel) - 24 * Math.sin(Math.PI * travel),
    scale: 1 - .08 * (age < 0 ? 0 : age < 5 ? age / 5 : 1 - progress(age, 5, 7)),
    alpha: progress(frame, click - 30, 5) * (1 - progress(age, 8, 8)),
    ring: age >= 0 && age < 20 ? age / 20 : null,
  };
}

export function at(frame) {
  if (!Number.isInteger(frame) || frame < 0 || frame >= FRAMES) throw RangeError('Frame outside trailer');
  const [start, shot, caption] = shots.findLast(([start]) => start <= frame);
  const f = frame - start;
  const s = { shot, caption, plate: shot, target: 'focus', zoom: 1, push: 1, lift: 0,
    tilt: 0, dim: .29, outline: 1, captionIn: out(progress(f, 0, 10)), cursor: null,
    overlay: null, overlayIn: 1, endAlpha: 0, iconScale: 1 };
  const click = (key, when) => { s.cursor = { key, ...pointer(f, when) }; };
  switch (shot) {
    case 'end':
      // Render the exact opening composition underneath the last 19 frames.
      return { ...at(0), shot, endAlpha: 1 - progress(f, 112, 19),
        iconScale: .97 + .03 * bezier(.2, 1.45, .4, 1, progress(f, 0, 14)) };
    case 'intro':
      s.plate = 'ports'; s.target = 'field'; s.dim = .32; s.outline = 0;
      s.captionIn = 1; s.push = .97 + .03 * out(progress(f, 90, 42));
      s.tilt = -1.8 * (1 - out(progress(f, 90, 42)));
      s.zoom = 1 + .05 * out(progress(f, 90, 42));
      break;
    case 'search': {
      const digits = [42, 47, 52, 56].filter(n => f >= n).length;
      s.plate = f < 30 ? 'ports' : 'input' + digits;
      s.target = 'field'; s.zoom = 1.05; s.dim = .30 * (1 - out(progress(f, 56, 12)));
      s.outline = 0; s.transfer = move(progress(f, 0, 27)); click('field', 30);
      break;
    }
    case 'owner':
      s.plate = 'input4'; s.zoom = 1.05 + .65 * out(progress(f, 0, 29));
      s.reveal = out(progress(f, 0, 29)); s.dim *= s.reveal; s.outline = s.reveal;
      break;
    case 'session':
      s.zoom = 1.48;
      if (f >= 26) {
        s.overlay = 'menu'; s.overlayIn = out(progress(f, 26, 8));
        click('open', 63);
      }
      if (f >= 67) {
        s.overlay = 'terminal'; s.overlayIn = out(progress(f, 67, 19));
        s.cursor = null;
      }
      break;
    case 'cpu':
      s.zoom = 1.78 + .14 * out(progress(f, 0, 24));
      if (f < 71) click('stop', 66);
      else if (f < 148) { s.overlay = 'confirm'; click('yes', 143); }
      else { s.plate = 'stopped'; s.overlay = 'toast'; s.dim = .15; s.outline = 0; }
      break;
    case 'memory': s.zoom = 2; s.lift = 8 * (1 - out(progress(f, 0, 11))); break;
    case 'waiting': s.zoom = 2; break;
    case 'storage': s.zoom = 1.65; s.pan = -10 * (1 - out(progress(f, 0, 13))); break;
    case 'machine': s.zoom = 1.88; break;
  }
  return s;
}
