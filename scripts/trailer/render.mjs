import { mkdir, readFile, writeFile, copyFile, rename, rm, mkdtemp, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { runCapture } from './session.mjs';
import { dashboard, SOURCE } from './dashboard.mjs';
import { installStage } from './stage.mjs';
import { FRAMES, at, shots } from './timeline.mjs';
import { numbered, encodeMedia } from './encode.mjs';

async function render(run) {
  const { cdp, js, png, root, tmp, signal } = run;
  console.log('Capturing the demo dashboard and README screenshots…');
  const { plates, stills, owner } = await dashboard(run);
  const readme = await readFile(join(root, 'README.md'), 'utf8');
  const screenshots = [...readme.matchAll(/docs\/([\w-]+\.png)/g)].map(m => m[1]);
  for (const name of screenshots) {
    if (name !== 'hero-poster.png' && !stills.includes(name)) throw Error('Missing README screenshot: ' + name);
  }

  await cdp('Page.navigate', { url:'about:blank' });
  const { frameTree } = await cdp('Page.getFrameTree');
  await cdp('Emulation.setDeviceMetricsOverride', { width:1280, height:800, deviceScaleFactor:1.25, mobile:false });
  const html = await readFile(new URL('stage.html', import.meta.url), 'utf8');
  await cdp('Page.setDocumentContent', { frameId:frameTree.frame.id, html });
  const icon = (await readFile(join(root, 'assets/icon.svg'))).toString('base64');
  await js('(' + installStage + ')(' + [SOURCE, icon, owner].map(x => JSON.stringify(x)).join(',') + ')');
  for (const [name, { boxes, data }] of Object.entries(plates)) {
    await js('addPlate(' + [name, boxes, data].map(x => JSON.stringify(x)).join(',') + ')');
  }
  await cdp('Emulation.setVirtualTimePolicy', { policy:'pause' });
  const frames = join(tmp, 'frames');
  await mkdir(frames);
  let first;
  for (let frame = 0; frame < FRAMES; frame++) {
    const shot = shots.find(([start]) => start === frame);
    if (shot) console.log('Frame ' + frame + '/' + FRAMES + ' · ' + shot[2]);
    await js('paint(' + JSON.stringify(at(frame)) + ')');
    const image = await png();
    if (!frame) {
      if (image.readUInt32BE(16) !== 1600 || image.readUInt32BE(20) !== 1000) throw Error('Unexpected master dimensions');
      first = image;
    }
    if (frame === FRAMES-1 && !image.equals(first)) throw Error('Loop seam differs from opening frame');
    await writeFile(join(frames, numbered(frame)), image);
  }
  console.log('Encoding the HD master and looping GIF…');
  await encodeMedia(run);

  // Stage on the destination filesystem so a failed encode/copy cannot truncate a checked-in asset.
  const docs = join(root, 'docs'), staging = await mkdtemp(join(docs, '.trailer-'));
  try {
    const outputs = [...stills, 'hero.mp4', 'hero.gif', 'hero-poster.png'];
    for (const name of outputs) await copyFile(join(tmp, name), join(staging, name));
    signal.throwIfAborted();
    for (const name of outputs) await rename(join(staging, name), join(docs, name));
    if (!readme.includes('docs/demo.gif')) await rm(join(docs, 'demo.gif'), { force:true });
    for (const name of ['hero.mp4', 'hero.gif']) console.log(name + ' · ' + (await stat(join(docs, name))).size + ' bytes');
  } finally {
    await rm(staging, { recursive:true, force:true });
  }
}

await runCapture(render).catch(err => { process.exitCode ||= 1; console.error(err.message); });
