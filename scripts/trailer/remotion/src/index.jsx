import React from 'react';
import {Composition, registerRoot, staticFile} from 'remotion';
import {Film} from './Film.jsx';
import {endFrames, fps, timeline} from './edit.mjs';
import './stage.css';

async function load(name) {
  const response = await fetch(staticFile('live/' + name));
  if (!response.ok) throw Error('Missing live/' + name + '. See scripts/trailer/README.md.');
  return response.json();
}

async function loadTake() {
  const edit = timeline(...await Promise.all([load('beats.json'), load('travel.json')]));
  return {props: {edit}, durationInFrames: edit.frames + endFrames};
}

function Root() {
  return <Composition id="Hunt" component={Film} durationInFrames={42 * fps}
    fps={fps} width={1920} height={1200} calculateMetadata={loadTake}/>;
}
registerRoot(Root);
