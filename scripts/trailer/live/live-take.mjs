// Chrome mirrors an independent demo instance. Only the Retina desktop is filmed.
import {execFileSync, spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdir, mkdtemp, rename, rm, writeFile} from 'node:fs/promises';
import {join, resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {setTimeout as sleep} from 'node:timers/promises';
import {fileURLToPath} from 'node:url';
import {runCapture} from '../session.mjs';
import {timeline} from '../remotion/src/edit.mjs';

const device = process.argv[2] || 'Capture screen 0';
const destination = resolve(process.argv[3] || fileURLToPath(new URL('../remotion/public/live/', import.meta.url)));
const q = JSON.stringify;

async function record({cdp, js, auth, tmp, signal}) {
  const input = join(tmp, 'input');
  execFileSync('swiftc', [fileURLToPath(new URL('input.swift', import.meta.url)), '-o', input]);
  await cdp('Emulation.setDeviceMetricsOverride', {width: 1400, height: 850, deviceScaleFactor: 2, mobile: false});
  await cdp('Page.enable');
  await cdp('Page.addScriptToEvaluateOnNewDocument', {source: 'window.__DEVDOCK_APP__ = true;'});
  // WebKit's wider system font wraps the Containers prune button onto a second row; match it here
  await cdp('Page.addScriptToEvaluateOnNewDocument', {source: "addEventListener('DOMContentLoaded', () => document.head.append(Object.assign(document.createElement('style'), {textContent: '#containersView .subbar{padding-right:300px}'})))"});
  await cdp('Page.navigate', {url: auth});
  const pause = ms => sleep(ms, undefined, {signal});
  async function wait(expression, description) {
    const until = performance.now() + 5000;
    do {
      const value = await js(expression);
      if (value) return value;
      await pause(50);
    } while (performance.now() < until);
    throw Error('Timed out waiting for ' + description);
  }
  await wait('window.DevDock?.sourceData?.storage?.demo', 'the unlocked demo dashboard');
  const [wx, wy, pid] = JSON.parse(execFileSync(input, ['--locate'], {encoding: 'utf8'}));
  await mkdir(destination, {recursive: true});
  const stage = await mkdtemp(join(destination, '.recording-'));
  const driver = spawn(input, [String(pid)], {stdio: ['pipe', 'pipe', 'inherit'], signal});
  const replies = createInterface({input: driver.stdout})[Symbol.asyncIterator]();
  const beats = [], moves = [];
  let encoder, started;
  const time = () => (performance.now() - started) / 1000;
  const beat = (name, caption) => beats.push({name, t: beats.length ? time() : 0, caption});

  async function native(command) {
    signal.throwIfAborted();
    driver.stdin.write(command + '\n');
    if ((await replies.next()).value !== 'ok') throw Error('Native input stopped during ' + command);
  }
  async function expect({x, y}, label) {
    await native(`expect ${wx + x} ${wy + y} ${label}`);
  }
  async function glide(x, y, ms = 700) {
    const from = time();
    await Promise.all([
      native(`move ${wx + x} ${wy + y} ${ms}`),
      cdp('Input.dispatchMouseEvent', {type: 'mouseMoved', x, y}),
    ]);
    if (encoder) moves.push([from, time()]);
  }
  // Re-read the box after every scroll. Never click through a sticky header,
  // a covering dialog, the title bar or the Hunt logo.
  async function point(selector, label) {
    for (let i = 0; i < 5; i++) {
      const box = await wait(`(() => {
        const candidates = document.querySelectorAll(${q(selector)});
        const el = [...candidates].find(e => !e.disabled && e.getClientRects().length &&
          (!${q(label || '')} || e.textContent.trim() === ${q(label || '')}));
        if (!el) return null;
        const b = el.getBoundingClientRect(), x = b.x + b.width / 2, y = b.y + b.height / 2;
        const hit = document.elementFromPoint(x, y);
        const logo = document.querySelector('#dashboardHeader img').getBoundingClientRect();
        return {x, y, visible: y > 38 && el.contains(hit) &&
          !(x >= logo.left - 4 && x <= logo.right + 4 && y >= logo.top - 4 && y <= logo.bottom + 4)};
      })()`, label || selector);
      if (box.visible) return box;
      // Window scrolling uses the same pixel wheel event on both surfaces.
      if (box.y > 130 && box.y < 760) break;
      const deltaY = Math.round(box.y - 470);
      await glide(1070, 650, 520);
      await Promise.all([native('scroll ' + deltaY), cdp('Input.dispatchMouseEvent',
        {type: 'mouseWheel', x: 1070, y: 650, deltaX: 0, deltaY})]);
      await pause(220);
    }
    throw Error('Obscured control: ' + selector);
  }
  async function click(selector, {text, nativeLabel} = {}) {
    const {x, y} = await point(selector, text);
    await glide(x, y);
    await pause(155);
    if (nativeLabel) await expect({x, y}, nativeLabel);
    const current = await point(selector, text);
    if (Math.hypot(current.x - x, current.y - y) > 3) throw Error('Control moved: ' + selector);
    await Promise.all([native('click'), (async () => {
      for (const type of ['mousePressed', 'mouseReleased']) {
        await cdp('Input.dispatchMouseEvent', {type, x, y, button: 'left', clickCount: 1});
      }
    })()]);
  }
  const tab = (id, label) => click(`#tabs [data-tab="${id}"]`, {nativeLabel: label});
  const confirm = label => click('#confirmYes', {nativeLabel: label});
  const exists = selector => `document.querySelector(${q(selector)})`;
  const gone = selector => wait('!' + exists(selector), 'removal of ' + selector);
  async function menu(row, label) {
    await click(row + ' .actions-trigger');
    await pause(220);
    await click('#floatingMenu.open button', {text: label, nativeLabel: label});
  }
  async function result(message, check) {
    // Verify the native app's success message as well as the mirror's changed row.
    const box = await wait(`(() => {
      const toast = [...document.querySelectorAll('.toast-success')].find(e => e.textContent === ${q(message)});
      if (!toast) return null;
      const b = toast.getBoundingClientRect();
      return {x: b.x + b.width / 2, y: b.y + b.height / 2};
    })()`, message);
    await expect(box, message);
    await check();
    await pause(940);
  }
  async function drive() {
    await waitForFrames();
    beat('home', 'Stop a memory leak.');
    const leak = '#homeView .hcard:has([data-key="41530:"])';
    await click(leak + ' .danger', {nativeLabel: 'Stop'});
    await confirm('Stop');
    await result('Stopped server 41530', () => gone(leak));

    beat('search', 'Search any port.');
    await tab('servers', 'Ports');
    await click('#searchInput');
    for (const text of '3000') await Promise.all([native('type ' + text), cdp('Input.insertText', {text})]);
    const port = '#tableBody tr[data-key="41388:3000"]';
    await wait(`document.querySelector('#searchInput').value === '3000' && ${exists(port)} !== null`, 'filtered port 3000');
    await expect(await point('#searchInput'), '3000');
    await pause(850);
    beat('kill', 'Kill it from the menu.');
    await menu(port, 'Kill process');
    await confirm('Kill');
    await result('Process 41388 killed', () => gone(port));
    await click('#clearBtn', {nativeLabel: 'Clear'});

    beat('sessions', 'Close a terminal session.');
    await tab('sessions', 'Sessions');
    const session = '#sessionsView tr[data-key="tmux:docs"]';
    await menu(session, 'Close session');
    await confirm('Close');
    await result('Closed docs', () => gone(session));

    beat('containers', 'Stop a container.');
    await tab('containers', 'Containers');
    await wait(exists('#containersView .seg[aria-label="Runtime"]') + ' !== null', 'the Kubernetes switch');
    await pause(400);
    const db = '#containersView tr[data-key^="c:a1f3"]';
    await menu(db, 'Stop');
    await result('Stopped storefront-db-1', () => wait(exists(db + ' [title^="Exited"]') + ' !== null', 'exited container'));

    beat('apps', 'Quit an app.');
    await tab('apps', 'Apps');
    const app = '#appsView tr[data-key="a:1118"]';
    await menu(app, 'Quit');
    await confirm('Quit');
    await result('Quit Zed', () => gone(app));

    beat('agents', 'Stop a coding agent.');
    await tab('coding', 'Agents');
    const agent = '#codingView tr[data-key="g:41200"]';
    await menu(agent, 'Stop');
    await confirm('Stop');
    await result('Stopped 1 agent', () => gone(agent));

    beat('machines', 'Stop a remote container.');
    await tab('machines', 'Machines');
    await click('#machinesView .mcard.online[onclick*="a1b2c3d4e5f6"] .mtitle b');
    await click('#machinesView .mtabs [aria-label="Containers"]', {nativeLabel: 'Containers'});
    const remote = '#machinesView tr[data-key="c:c1a1b2c3d4e5f6"]';
    await menu(remote, 'Stop');
    await result('Done: book-web', () => wait(exists(remote + ' td[title^="Exited"]') + ' !== null', 'remote container status'));

    beat('storage', 'Clean old build files.');
    await tab('storage', 'Storage');
    await click('#stPanes [data-v="clean"]', {nativeLabel: 'Clean'});
    await click('#stClean header[data-v="builds"]');
    const item = '#stClean input[data-pick="build:1"]';
    await click(item + ':not(:checked)');
    await click('#stFoot [data-act="review"]', {nativeLabel: 'Review'});
    const selected = '.st-plan li[data-id="build:1"] .st-plan-t';
    await expect(await point(selected), 'storefront/node_modules');
    await pause(600);
    await click('#stRvGo', {nativeLabel: 'Clean'});
    await wait(exists('.st-review.celebrate li.done[data-id="build:1"]') + ' !== null', 'successful cleanup');
    await expect(await point('#stRvDone'), 'Done');
    await pause(1000);
    await click('#stRvDone');
    await gone(item);
    await pause(800);

    beat('jobs', 'Run a scheduled job.');
    await tab('jobs', 'Jobs');
    const job = '#jobsView tr[data-key="d1"]';
    await menu(job, 'Run now');
    await result('Started Example backup', () => wait(exists(job + ' .chip-live') + ' !== null', 'running job'));
  }

  async function waitForFrames() {
    for (let i = 0; i < 100 && started === undefined; i++) await pause(80);
    if (started === undefined) throw Error('No display frames received. Check the FFmpeg input and Screen Recording permission.');
  }

  try {
    await tab('home', 'Home');
    await point('#homeView .hcard:has([data-key="41530:"]) .danger');
    encoder = spawn('ffmpeg', ['-v', 'error', '-stats_period', '0.1', '-progress', 'pipe:1',
      '-f', 'avfoundation', '-capture_cursor', '1', '-framerate', '60', '-i', device + ':none',
      '-vf', `crop=2800:1700:${wx * 2}:${wy * 2}`, '-c:v', 'libx264', '-preset', 'ultrafast',
      '-tune', 'zerolatency', '-crf', '12', join(stage, 'take.mp4')], {stdio: ['pipe', 'pipe', 'inherit'], signal});
    createInterface({input: encoder.stdout}).on('line', line => {
      if (/^out_time_us=\d+$/.test(line)) {
        const ms = Number(line.slice(12)) / 1000;
        if (ms > 0) started ??= performance.now() - ms;
      }
    });
    const finished = once(encoder, 'close');
    await Promise.race([drive(), finished.then(([code]) => { throw Error('Recording stopped (' + code + ')'); })]);
    encoder.stdin.end('q\n');
    const [code] = await finished;
    if (code !== 0) throw Error('FFmpeg exited with ' + code);
    const seconds = Number(execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'format=duration',
      '-of', 'csv=p=0', join(stage, 'take.mp4')], {encoding: 'utf8'}).trim());
    const edit = timeline(beats, {seconds, moves});
    console.log('Desktop timeline: ' + (edit.frames / 60).toFixed(1) + 's before the end card');
    for (const [file, value] of [['beats.json', beats], ['travel.json', {seconds, moves}]]) {
      await writeFile(join(stage, file), JSON.stringify(value, null, 2) + '\n');
    }
    for (const file of ['take.mp4', 'beats.json', 'travel.json']) await rename(join(stage, file), join(destination, file));
    console.log(`Recorded ${seconds.toFixed(1)}s in ${destination}`);
  } finally {
    if (encoder?.exitCode === null) encoder.kill();
    driver.kill();
    await rm(stage, {recursive: true, force: true});
  }
}
await runCapture(record, {notifications: false, theme: 'dark', palette: 'hunt'});
