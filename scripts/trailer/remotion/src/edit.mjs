// Offsets are relative to the recorder's named cues. All lengths are 60 Hz frames.
export const fps = 60;
export const shots = [
  {name: 'search', frames: 198, offset: -1.02, caption: 'What started the server on port 3000?'},
  {name: 'owner', frames: 170, offset: 0.32, caption: 'Claude Code started it.'},
  {name: 'sessions', frames: 94, offset: 0.98, caption: 'Follow it into Sessions.'},
  {name: 'runaway', frames: 132, offset: 0.58, caption: 'Catch a runaway server.'},
  {name: 'memory', frames: 121, offset: 0.60, caption: 'Catch a memory leak.'},
  {name: 'waiting', frames: 122, offset: 0.64, caption: 'Jump to a waiting agent.'},
  {name: 'storage', frames: 165, offset: 1.20, caption: "See what's eating your disk."},
  {name: 'machines', frames: 164, offset: 0.08, caption: 'Check your other machines.'},
];
export const endFrames = 154;
export const duration = shots.reduce((total, shot) => total + shot.frames, endFrames);

// Keep the action at 1x. Accelerate smoothly through the final reading hold.
export function sourceFrame(frame, length) {
  const tail = Math.max(0, frame / length - 0.6);
  return frame + Math.round(length * tail * tail * 0.72);
}

export function readCues(beats) {
  const cues = {};
  let previous = -1;
  for (const name of [...shots.map(s => s.name), 'end']) {
    const cue = beats.find(b => b.name === name);
    if (!Number.isFinite(cue?.t) || cue.t <= previous ||
        !['x', 'y', 'w', 'h'].every(key => Number.isFinite(cue.box?.[key])) ||
        cue.box.w <= 0 || cue.box.h <= 0) throw Error('Invalid live cue: ' + name);
    cues[name] = cue;
    previous = cue.t;
  }
  return cues;
}
