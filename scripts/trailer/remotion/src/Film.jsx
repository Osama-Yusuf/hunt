import React from 'react';
import {AbsoluteFill, Img, OffthreadVideo, Series, staticFile, useCurrentFrame} from 'remotion';
import {loadFont} from '@remotion/google-fonts/Inter';
import icon from '../../../../assets/icon.svg';
import {full} from './camera.mjs';
import {framing, rise} from './motion.mjs';
import {endFrames, fps, shots, sourceFrame} from './edit.mjs';

const {fontFamily} = loadFont('normal', {weights: ['500', '600'], subsets: ['latin']});
function Shot({shot, cue}) {
  const frame = useCurrentFrame();
  const camera = framing(shot.name, cue.box, frame);
  const sourceIn = Math.max(0, Math.round((cue.t + shot.offset) * fps));
  // Apply the integrated speed ramp as a source trim; every render worker
  // can seek directly to the same input frame, regardless of render order.
  const trim = sourceIn + sourceFrame(frame, shot.frames) - frame;
  const captionIn = rise(frame + (shot.name === 'search' ? 8 : 1), 23);
  return <>
    <h1 className="caption" style={{opacity: captionIn, transform: `translateY(${18 * (1 - captionIn)}px)`}}>
      {shot.caption.split(/(3000)/).map((part, i) => part === '3000' ? <em key={i}>{part}</em> : part)}
    </h1>
    <div className="aperture" style={{width: camera.w * camera.scale, height: camera.h * camera.scale}}>
      <div className="window" style={{width: full.w, height: full.h,
        transform: `scale(${camera.scale}) translate(${-camera.x}px, ${-camera.y}px)`}}>
        <OffthreadVideo className="footage" muted src={staticFile('live/take.mp4')}
          trimBefore={trim} trimAfter={sourceIn + sourceFrame(shot.frames, shot.frames)}/>
      </div>
    </div>
  </>;
}

function End() {
  const frame = useCurrentFrame();
  const appear = rise(frame, 30);
  return <AbsoluteFill className="end" style={{opacity: appear, transform: `translateY(${18 * (1 - appear)}px)`}}>
    <Img className="icon" src={icon}/><h1>Hunt</h1><p>Find what started your dev server.</p>
  </AbsoluteFill>;
}

export function Film({cues}) {
  return <AbsoluteFill className="stage" style={{fontFamily}}>
    <Series>
      {shots.map(shot => <Series.Sequence key={shot.name} name={shot.name} durationInFrames={shot.frames}>
        <Shot shot={shot} cue={cues[shot.name]}/>
      </Series.Sequence>)}
      <Series.Sequence name="Hunt" durationInFrames={endFrames}><End/></Series.Sequence>
    </Series>
  </AbsoluteFill>;
}
