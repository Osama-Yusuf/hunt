import React from 'react';
import {Composition, registerRoot, staticFile} from 'remotion';
import {Film} from './Film.jsx';
import './stage.css';

async function loadCapture() {
  const response = await fetch(staticFile('clips/manifest.json'));
  if (!response.ok) throw Error('Run node scripts/trailer/capture.mjs before rendering.');
  const capture = await response.json();
  return {props:{capture}};
}

function Root() {
  return <Composition id="Hunt" component={Film} durationInFrames={1344}
    fps={60} width={1920} height={1200} calculateMetadata={loadCapture}/>;
}
registerRoot(Root);
