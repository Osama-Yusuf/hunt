// Both the video and captions use this one continuous source clock.
export const fps = 60;
export const endFrames = 154;
export function timeline(beats, {seconds, moves}) {
  if (!Number.isFinite(seconds) || seconds <= 0 || !Array.isArray(moves)) throw Error('Invalid take duration or travel log');
  const names = ['home', 'search', 'kill', 'sessions', 'containers', 'apps', 'agents', 'machines', 'storage', 'jobs'];
  if (!Array.isArray(beats) || beats.length !== names.length) throw Error('Record a new nine-tab take');
  let last = -1;
  for (const [i, b] of beats.entries()) {
    if (b.name !== names[i] || !b.caption?.trim() || !Number.isFinite(b.t) || b.t <= last ||
        b.t >= seconds || (i === 0 && b.t !== 0)) throw Error('Invalid beat: ' + names[i]);
    last = b.t;
  }
  let travel = 0, previous = 0;
  for (const [start, end] of moves) {
    if (!Number.isFinite(start) || !Number.isFinite(end) || start < previous || end <= start || end > seconds)
      throw Error('Invalid cursor travel times');
    travel += end - start;
    previous = end;
  }
  // Aim for 42s including the end card. Reading, typing and clicks stay at 1×.
  const travelBudget = 42 - endFrames / fps - (seconds - travel);
  const rate = travelBudget <= 0 ? 1.5 : Math.max(1, Math.min(1.5, travel / travelBudget));
  const at = t => t - moves.reduce((n, [start, end]) =>
    n + Math.max(0, Math.min(t, end) - start) * (1 - 1 / rate), 0);
  return {
    beats: beats.map(b => ({...b, frame: Math.round(at(b.t) * fps)})),
    moves: moves.map(([start, end]) => [at(start), at(end)]),
    rate, frames: Math.ceil(at(seconds) * fps), sourceFrames: Math.ceil(seconds * fps),
  };
}

export function sourceFrame(frame, edit) {
  const t = frame / fps;
  const extra = edit.moves.reduce((n, [start, end]) => n + Math.max(0, Math.min(t, end) - start), 0);
  return Math.min(edit.sourceFrames - 1, frame + Math.round(extra * (edit.rate - 1) * fps));
}
