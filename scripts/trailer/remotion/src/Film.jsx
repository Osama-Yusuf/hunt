import React from 'react';
import {AbsoluteFill, Img, OffthreadVideo, Series, interpolate, spring, staticFile, useCurrentFrame} from 'remotion';
import {loadFont} from '@remotion/google-fonts/Inter';
import icon from '../../../../assets/icon.svg';
import {endFrames, fps, sourceFrame} from './edit.mjs';

const {fontFamily} = loadFont('normal', {weights: ['500', '600'], subsets: ['latin']});
const fade = (frame, start) => interpolate(frame, [start, start + 14], [0, 1],
  {extrapolateLeft: 'clamp', extrapolateRight: 'clamp'});

function Take({edit}) {
  const frame = useCurrentFrame();
  return <>
    {edit.beats.map((beat, i) => {
      const next = edit.beats[i + 1];
      const opacity = (i ? fade(frame, beat.frame) : 1) * (1 - fade(frame, next?.frame ?? edit.frames - 14));
      return opacity > 0 && <h1 key={beat.name} className="caption" style={{opacity}}>{beat.caption}</h1>;
    })}
    <div className="aperture" style={{opacity: 1 - fade(frame, edit.frames - 14)}}>
      <OffthreadVideo className="footage" muted src={staticFile('live/take.mp4')}
        trimBefore={sourceFrame(frame, edit) - frame}/>
    </div>
  </>;
}

function End() {
  const frame = useCurrentFrame();
  const appear = spring({frame, fps, durationInFrames: 30,
    config: {mass: 0.9, damping: 23, stiffness: 145, overshootClamping: true}});
  return <AbsoluteFill className="end" style={{opacity: appear, transform: `translateY(${18 * (1 - appear)}px)`}}>
    <Img className="icon" src={icon}/><h1>Hunt</h1><p>Find what started your dev server.</p>
  </AbsoluteFill>;
}

export function Film({edit}) {
  return <AbsoluteFill className="stage" style={{fontFamily}}>
    <Series>
      <Series.Sequence name="Hunt desktop" durationInFrames={edit.frames}><Take edit={edit}/></Series.Sequence>
      <Series.Sequence name="Hunt" durationInFrames={endFrames}><End/></Series.Sequence>
    </Series>
  </AbsoluteFill>;
}
