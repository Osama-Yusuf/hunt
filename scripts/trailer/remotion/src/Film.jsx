import React from 'react';
import {AbsoluteFill, Img, Sequence, spring, staticFile, useCurrentFrame} from 'remotion';
import {loadFont} from '@remotion/google-fonts/Inter';
import {camera, mixCamera, screen, union} from './camera.mjs';

const {fontFamily} = loadFont('normal', {weights:['500','600'], subsets:['latin']});
const beats = [
  [0, 'intro', 'What started the server on port '],
  [144, 'search', 'Search Ports'],
  [240, 'owner', 'Claude Code started it.'],
  [432, 'terminal', 'Open its terminal.'],
  [612, 'stop', 'Stop the runaway server.'],
  [828, 'memory', 'Catch a memory leak.'],
  [924, 'waiting', 'Jump to a waiting agent.'],
  [1020, 'storage', 'See what cleanup frees.'],
  [1116, 'machine', 'Check a remote machine.'],
];
function settle(frame, duration) {
  if (frame <= 0) return 0;
  if (frame >= duration) return 1;
  return spring({frame, fps:60, durationInFrames:duration,
    config:{mass:0.85, damping:23, stiffness:155, overshootClamping:true}});
}
const clamp = x => Math.min(1, Math.max(0,x));

function framing(name, b, frame) {
  switch (name) {
    case 'intro': return {box:b.field, from:1.45, zoom:1.7, start:84, duration:60, dim:.22};
    case 'search': return {box:b.field, from:1.7, zoom:2.35, duration:22, cursor:[0,39]};
    case 'owner': return {box:union(b.port, b.group, b.branch, b.chip, b.tooltip),
      from:1.55, zoom:2.8, duration:30, cursor:[0,29]};
    case 'terminal':
      if (frame < 39) return {box:union(b.session,b.port), zoom:2.4, cursor:[14,40]};
      return {box:b.terminal, from:2.05, zoom:2.35, start:39, duration:18};
    case 'stop':
      if (frame < 47) return {box:b.cpu, from:2.25, zoom:2.8, duration:24, cursor:[20,48]};
      if (frame < 108) return {box:b.confirm, from:2.6, zoom:3.0, start:47, duration:14, cursor:[84,109]};
      return {box:b.toast, zoom:3.0, dim:.34};
    default: return {box:b.focus, from:2.55, zoom:3.25, duration:18};
  }
}

function Pointer({point, opacity, pose}) {
  const x = pose.x + point.x*pose.scale;
  const y = pose.y + point.y*pose.scale;
  return <svg className="pointer" style={{left:x, top:y, opacity}} width="27" height="36" viewBox="0 0 27 36">
    <path d="M2 2 L23 22 L14 22 L19 32 L14 34 L9 23 L3 29 Z" fill="#f5f1ec" stroke="#201d1c" strokeWidth="2" strokeLinejoin="round"/>
  </svg>;
}

function Beat({capture, beat, frozen = false}) {
  const local = useCurrentFrame();
  const frame = frozen ? 0 : local;
  const [,name,caption] = beat;
  const intro = name === 'intro';
  const shot = capture.shots[intro ? 'search' : name];
  const sample = intro ? 0 : Math.min(frame, shot.frames-1);
  const image = sample === shot.frames-1 ? 'hold' : sample;
  const src = staticFile(`clips/${capture.take}/${shot.name}/${image}.png`);
  const v = capture.viewport;
  const {box, from, zoom, start=0, duration=20, dim=.29, cursor} = framing(name,shot.boxes,frame);
  const a = camera(box,v,from ?? zoom), b = camera(box,v,zoom);
  const at = offset => mixCamera(a,b,settle(frame-start-offset,duration));
  const pose = at(0);
  const previous = at(1);
  const speed = Math.hypot(pose.x-previous.x, pose.y-previous.y);
  // Three positions across a half-frame shutter give fast camera moves a
  // directional trail. Holds and slow moves use a single sharp exposure.
  const exposure = speed > 4 ? [at(.5),at(.25),pose] : [pose];
  const captionIn = intro ? 1 : settle(frame,17);
  const pointerAlpha = cursor ? clamp((frame-cursor[0])/5)*clamp((cursor[1]-frame)/5) : 0;
  return <AbsoluteFill className="stage" style={{fontFamily}}>
    <div className="copy" style={{transform:`translateY(${(1-captionIn)*13}px)`, opacity:.35+.65*captionIn}}>
      <h1>{caption}{intro && <><em>3000</em>?</>}</h1>
      {name === 'owner' && <div className="identity"><em>3000</em><i/>storefront<i/>feat/checkout</div>}
    </div>
    <div className="window">
      <div className="bar"><div className="lights"><i/><i/><i/></div>Hunt</div>
      <div className="screen" style={{width:screen.w, height:screen.h}}>
        {exposure.map((p,i) => <div key={i} className="camera" style={{width:v.width,height:v.height,
          opacity:1/(i+1), transform:`translate(${p.x}px,${p.y}px) scale(${p.scale})`}}>
          <Img className="footage" src={src}/>
        </div>)}
        <div className="spot" style={{left:pose.x + box.x*pose.scale-9, top:pose.y + box.y*pose.scale-9,
          width:box.w*pose.scale+18, height:box.h*pose.scale+18,
          boxShadow:`0 0 0 5000px rgba(9,8,10,${dim}), 0 0 0 1.5px #e6c3b538`}}/>
        {pointerAlpha > 0 && <Pointer point={shot.pointer[sample]} pose={pose} opacity={pointerAlpha}/>}
      </div>
    </div>
  </AbsoluteFill>;
}

function End({capture}) {
  const f = useCurrentFrame();
  const rise = settle(f,26);
  const dissolve = clamp((f-112)/19);
  return <>
    <Beat beat={beats[0]} capture={capture} frozen/>
    <AbsoluteFill className="stage end" style={{fontFamily, opacity:1-dissolve}}>
      <Img className="icon" src={staticFile(`clips/${capture.take}/icon.svg`)}
        style={{transform:`translateY(${(1-rise)*10}px) scale(${.95+.05*rise})`}}/>
      <h1>Hunt</h1><p>Find what started your dev server.</p>
    </AbsoluteFill>
  </>;
}

export function Film({capture}) {
  return <>
    {beats.map((beat,i) => <Sequence key={beat[1]} name={beat[1]} from={beat[0]} durationInFrames={(beats[i+1]?.[0] ?? 1212)-beat[0]}>
      <Beat beat={beat} capture={capture}/>
    </Sequence>)}
    <Sequence from={1212} durationInFrames={132} name="Hunt"><End capture={capture}/></Sequence>
  </>;
}
