import React from 'react';
import {Composition, registerRoot, staticFile} from 'remotion';
import {Film} from './Film.jsx';
import {duration, fps, readCues} from './edit.mjs';
import './stage.css';

async function loadTake() {
  const response = await fetch(staticFile('live/beats.json'));
  if (!response.ok) throw Error('Missing live/beats.json. See scripts/trailer/README.md.');
  return {props: {cues: readCues(await response.json())}};
}

function Root() {
  return <Composition id="Hunt" component={Film} durationInFrames={duration}
    fps={fps} width={1920} height={1200} calculateMetadata={loadTake}/>;
}
registerRoot(Root);
