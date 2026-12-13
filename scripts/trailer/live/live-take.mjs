// Record the native Hunt window. The mirror supplies selectors in window points.
import {execFileSync, spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdir, mkdtemp, rename, rm, writeFile} from 'node:fs/promises';
import {join, resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {setTimeout as sleep} from 'node:timers/promises';
import {fileURLToPath} from 'node:url';
import {runCapture} from '../session.mjs';

const device = process.argv[2] || 'Capture screen 0';
const destination = resolve(process.argv[3] || fileURLToPath(new URL('../remotion/public/live/', import.meta.url)));

async function record({cdp, js, auth, tmp, signal}) {
  const input = join(tmp, 'input');
  execFileSync('swiftc', [fileURLToPath(new URL('input.swift', import.meta.url)), '-o', input]);
  const [wx, wy] = JSON.parse(execFileSync(input, ['--locate'], {encoding: 'utf8'}));
  await cdp('Emulation.setDeviceMetricsOverride', {width: 1400, height: 850, deviceScaleFactor: 2, mobile: false});
  await cdp('Page.addScriptToEvaluateOnNewDocument', {source: 'window.__DEVDOCK_APP__ = true;'});
  await cdp('Page.navigate', {url: auth});
  await sleep(4000, undefined, {signal});

  await mkdir(destination, {recursive: true});
  const stage = await mkdtemp(join(destination, '.recording-'));
  const driver = spawn(input, [], {stdio: ['pipe', 'pipe', 'inherit'], signal});
  const replies = createInterface({input: driver.stdout})[Symbol.asyncIterator]();
  let encoder;
  try {
    async function inputCommand(command) {
      signal.throwIfAborted();
      driver.stdin.write(command + '\n');
      const reply = await replies.next();
      if (reply.value !== 'ok') throw Error('Native input stopped during ' + command);
    }
    const rect = sel => js(`(() => {
      const b = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect();
      return {x: b.x, y: b.y, w: b.width, h: b.height};
    })()`);
    async function move(sel, ms = 650) {
      const box = await rect(sel);
      const x = box.x + box.w / 2, y = box.y + box.h / 2;
      await inputCommand(`move ${wx + x} ${wy + y} ${ms}`);
      await cdp('Input.dispatchMouseEvent', {type: 'mouseMoved', x, y});
      return {x, y};
    }
    async function click(sel, ms) {
      const point = await move(sel, ms);
      await inputCommand('sleep 120');
      await inputCommand('click');
      for (const type of ['mousePressed', 'mouseReleased']) {
        await cdp('Input.dispatchMouseEvent', {type, ...point, button: 'left', clickCount: 1});
      }
    }
    const pause = ms => sleep(ms, undefined, {signal});
    const tab = name => click('#tabs [data-tab="' + name + '"]');
    async function search(value) {
      await js(`(() => {
        const field = document.querySelector('#searchInput');
        field.value = ${JSON.stringify(value)};
        field.dispatchEvent(new Event('input', {bubbles: true}));
      })()`);
    }

    await inputCommand('key 53');
    await cdp('Input.dispatchKeyEvent', {type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27});
    await js("document.querySelector('.ob-skip')?.click()");
    await tab('home');
    await pause(800);

    encoder = spawn('ffmpeg', ['-v', 'error', '-stats_period', '0.1', '-progress', 'pipe:1',
      '-f', 'avfoundation', '-capture_cursor', '1', '-framerate', '60', '-i', device + ':none',
      '-vf', `crop=2800:1700:${wx * 2}:${wy * 2}`, '-c:v', 'libx264', '-preset', 'ultrafast',
      '-tune', 'zerolatency', '-crf', '12', join(stage, 'take.mp4')], {stdio: ['pipe', 'pipe', 'inherit'], signal});
    let recordedTime = 0;
    const progress = createInterface({input: encoder.stdout});
    progress.on('line', line => {
      if (line.startsWith('out_time_us=')) recordedTime = Number(line.slice(12)) / 1e6;
    });
    const finished = once(encoder, 'close');
    // Notice an early encoder failure while the input driver is still running.
    const failed = finished.then(([code]) => { throw Error('Screen recording stopped (' + code + ')'); });
    const beats = [];
    async function beat(name, selector) {
      beats.push({name, t: recordedTime, box: await rect(selector)});
    }
    async function drive() {
      for (let i = 0; i < 100 && !(recordedTime > 0); i++) await pause(100);
      if (!(recordedTime > 0)) throw Error('No display frames received. Check FFmpeg device and Screen Recording permission.');
      await pause(900);
      await tab('servers');
      await pause(900);
      await click('#searchInput');
      await pause(300);
      await beat('search', '#searchInput');
      await inputCommand('type 3000');
      await search('3000');
      await pause(1600);

      const row = '#tableBody tr[data-key="41388:3000"]';
      await beat('owner', row);
      await move(row + ' .chip-agent, ' + row + ' .agent-ico', 700);
      await pause(3000);
      for (let i = 0; i < 4; i++) await inputCommand('key 51');
      await search('');
      await pause(600);
      await tab('sessions');
      await pause(1000);
      await beat('sessions', '#sessionsView');
      await move('#sessionsView tr[data-key="tmux:storefront"]', 700);
      await pause(2050);

      await tab('home');
      await pause(1200);
      const cpu = '#homeView .hcard:has([data-key="41388:"])';
      const memory = '#homeView .hcard:has([data-key="41530:"])';
      const waiting = '#homeView .hcard.sev-needs-you';
      for (const [name, card, control] of [
        ['runaway', cpu, '.danger'], ['memory', memory, '.hspark'], ['waiting', waiting, '.hbtn.primary'],
      ]) {
        await beat(name, card);
        await move(card + ' ' + control, 700);
        await pause(2500);
      }
      await tab('storage');
      await beat('storage', '#storageView');
      await pause(4350);
      await tab('machines');
      await pause(1400);
      await beat('machines', '#machinesView');
      await move('#machinesView .mcard.online', 700);
      await pause(2500);
      await tab('home');
      await pause(1200);
      await beat('end', 'body');
    }
    await Promise.race([drive(), failed]);
    encoder.stdin.end('q\n');
    const [code] = await finished;
    if (code !== 0) throw Error('FFmpeg failed with status ' + code);
    await writeFile(join(stage, 'beats.json'), JSON.stringify(beats, null, 2) + '\n');
    for (const name of ['take.mp4', 'beats.json']) await rename(join(stage, name), join(destination, name));
    console.log('Recorded ' + join(destination, 'take.mp4'));
  } finally {
    encoder?.kill();
    driver.kill();
    await rm(stage, {recursive: true, force: true});
  }
}
await runCapture(record);
