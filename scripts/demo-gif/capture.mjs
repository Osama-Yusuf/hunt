// Run with Node 22+ after building Hunt. See README.md in this directory.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { constants } from 'node:fs';
import { access, mkdir, mkdtemp, writeFile, copyFile, rm, stat } from 'node:fs/promises';
import { delimiter, join, resolve } from 'node:path';
import { randomInt } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';
import { createInterface } from 'node:readline';

const root = fileURLToPath(new URL('../../', import.meta.url));
const controller = new AbortController();
const { signal } = controller;
for (const [name, code] of [['SIGINT', 130], ['SIGTERM', 143]]) {
  process.on(name, () => {
    process.exitCode = code;
    controller.abort(Error('Received ' + name));
  });
}
const realUser = process.env.USER;
const tmp = await mkdtemp('/private/tmp/devdock-hero-');
const home = join(tmp, 'demo');
const env = { ...process.env, HOME: home, CFFIXED_USER_HOME: home, USER: 'demo', LOGNAME: 'demo' };
const children = [];
let socket;

// Use the endpoints announced by our own children. Never reuse a running app or Chrome profile.
async function start(exe, args, options, stream, match) {
  signal.throwIfAborted();
  const child = spawn(exe, args, { cwd: root, stdio: ['ignore', 'pipe', 'pipe'], ...options });
  children.push(child);
  let bindError = false;
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(20000)]);
  let onAbort;
  const ready = new Promise((resolve, reject) => {
    onAbort = () => reject(signal.aborted ? signal.reason : Error('Timed out starting ' + exe));
    deadline.addEventListener('abort', onAbort, { once: true });
    child.once('error', reject);
    // close follows the final output, including a bind diagnostic just before exit.
    child.once('close', (code, reason) => {
      const err = Error(exe + ' exited: ' + (reason || code));
      if (bindError) err.code = 'EADDRINUSE';
      reject(err);
    });
    for (const name of ['stdout', 'stderr']) {
      createInterface({ input: child[name], crlfDelay: Infinity }).on('line', line => {
        if (name === stream) {
          const found = line.match(match);
          if (found) resolve(found[1]);
        } else {
          if (/^Hunt: port \d+ is taken .*address already in use/i.test(line)) bindError = true;
          process.stderr.write(line.replace(/\/__auth\/\S+/g, '/__auth/[redacted]') + '\n');
        }
      });
    }
  });
  try {
    return await ready;
  } finally {
    deadline.removeEventListener('abort', onAbort);
  }
}

async function pageTarget(browser, timeout = 10000) {
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(timeout)]);
  while (true) {
    deadline.throwIfAborted();
    try {
      const response = await fetch('http://' + new URL(browser).host + '/json/list', { signal: deadline });
      if (response.ok) {
        const targets = await response.json();
        const page = targets.find(t => t.type === 'page' && t.webSocketDebuggerUrl);
        if (page) return page.webSocketDebuggerUrl;
      }
    } catch (err) {
      if (!(err instanceof TypeError)) throw err;
    }
    await sleep(100, undefined, { signal: deadline });
  }
}

async function connect(url) {
  socket = new WebSocket(url);
  await once(socket, 'open', { signal: AbortSignal.any([signal, AbortSignal.timeout(5000)]) });
  let id = 0;
  const pending = new Map();
  socket.onmessage = ({ data }) => {
    const reply = JSON.parse(data);
    pending.get(reply.id)?.(reply);
  };
  return (method, params = {}) => new Promise((resolve, reject) => {
    signal.throwIfAborted();
    const key = ++id;
    const onAbort = () => finish(() => reject(signal.reason));
    const timer = setTimeout(() => finish(() => reject(Error(method + ' timed out'))), 10000);
    function finish(settle) {
      pending.delete(key);
      clearTimeout(timer);
      signal.removeEventListener('abort', onAbort);
      settle();
    }
    signal.addEventListener('abort', onAbort, { once: true });
    pending.set(key, reply => finish(() => {
      if (reply.error) reject(Error(method + ': ' + reply.error.message));
      else resolve(reply.result);
    }));
    socket.send(JSON.stringify({ id: key, method, params }));
  });
}

async function capture(cdp) {
  const js = async expression => {
    const reply = await cdp('Runtime.evaluate', { expression, returnByValue: true });
    if (reply.exceptionDetails) throw Error(reply.exceptionDetails.exception?.description || expression);
    return reply.result.value;
  };
  const element = selector => 'document.querySelector(' + JSON.stringify(selector) + ')';
  async function visible(selector) {
    for (let i = 0; i < 100; i++) {
      if (await js(element(selector) + '?.getBoundingClientRect().height > 0')) return;
      await sleep(100);
    }
    throw Error('Missing visible element: ' + selector);
  }
  async function point(selector, click = false, modifiers = 0) {
    await visible(selector);
    const { x, y } = await js(`(() => {
      const el = ${element(selector)};
      el.scrollIntoView({ block: 'nearest' });
      const r = el.getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
    })()`);
    const mouse = (type, extra) => cdp('Input.dispatchMouseEvent', { type, x, y, modifiers, ...extra });
    await mouse('mouseMoved');
    if (click) {
      await mouse('mousePressed', { button: 'left', clickCount: 1 });
      await mouse('mouseReleased', { button: 'left', clickCount: 1 });
    }
  }
  const caption = title => js('document.getElementById("demo-caption").textContent = ' + JSON.stringify(title));
  const frames = [];
  async function hold(milliseconds) {
    const end = performance.now() + milliseconds;
    do {
      const text = await js('document.body.innerText');
      if (privateText(text, realUser)) throw Error('Unexpected path visible in capture');
      const timestamp = performance.now();
      const { data } = await cdp('Page.captureScreenshot', { format: 'png' });
      const file = frames.length + '.png';
      frames.push({ file, timestamp });
      await writeFile(join(tmp, file), Buffer.from(data, 'base64'));
      const next = Math.min(end, timestamp + 100);
      await sleep(Math.max(0, next - performance.now()), undefined, { signal });
    } while (performance.now() < end);
  }
  const tab = key => '#tabs [data-tab="' + key + '"]';
  const row = '#tableBody tr[data-key="41388:3000"]';
  const session = '#sessionsView tr[data-key="tmux:storefront"]';
  const stop = '#homeView .hcard:has([data-key="41388:"]) .danger';
  await visible(tab('home'));
  await point(tab('home'), true);
  await visible(stop);
  await js(`(() => {
    const el = document.createElement('div');
    el.id = 'demo-caption';
    el.style.cssText = 'position:fixed;z-index:100000;left:50%;bottom:32px;transform:translateX(-50%);white-space:nowrap;padding:13px 24px;border-radius:14px;background:#172832;color:#fff;border:1px solid #72ccbe;box-shadow:0 5px 24px #0006;font:600 25px/1.25 system-ui;pointer-events:none';
    document.body.append(el);
  })()`);
  await caption('What started the server on port 3000?');
  await hold(2200);
  await point(tab('servers'), true);
  await point('[data-g="session"]', true);
  await point('#searchInput', true);
  await caption('Search Ports for 3000');
  await hold(700);
  for (const text of '3000') {
    await cdp('Input.insertText', { text });
    await hold(300);
  }
  await visible(row + ' .agent-ico');
  await caption('Claude Code started storefront on feat/checkout');
  await point(row + ' .agent-ico');
  await hold(3500);
  await copyFile(join(tmp, frames.at(-1).file), join(tmp, 'still.png'));
  await caption('Open Sessions to find the owning terminal');
  await point(tab('sessions'));
  await hold(1400);
  await point(tab('sessions'), true);
  await point(session + ' td:first-child', true, 4); // Command-click selects the session.
  await visible(session + '.is-selected');
  await js("document.getElementById('demo-caption').style.bottom = '100px'");
  await caption('The storefront tmux session owns port 3000');
  await hold(3400);
  await point(tab('home'), true);
  await point(stop);
  await js("document.getElementById('demo-caption').style.bottom = '32px'");
  await caption('CPU running away? Stop the server from Home');
  await hold(3400);
  return { frames, end: performance.now() };
}

function privateText(text, user) {
  if (/\/Users\/(?!demo(?:\/|\s|$))|\/(?:tmp|private\/var|var\/folders|Volumes|__auth)\//.test(text)) return true;
  // A displayed path can contain spaces, including before the username.
  return Boolean(user) && text.split(/\r?\n/).some(line => {
    const slash = line.indexOf('/');
    if (slash < 0) return false;
    const start = line.slice(0, slash).search(/\S*$/);
    return line.includes(user, start);
  });
}

async function startDevDock() {
  for (let attempt = 1; ; attempt++) {
    try {
      return await start(join(root, 'src-tauri/target/debug/devdock'), ['serve'], {
        env: { ...env, DEVDOCK_PORT: String(randomInt(30000, 49000)), DEVDOCK_DEMO: '1', DEVDOCK_RES: root,
          DEVDOCK_DATA: tmp, DEVDOCK_SETTINGS: join(tmp, 'settings.json'), DEVDOCK_STORAGE_ROOT: home },
      }, 'stdout', /^Hunt: open (http:\/\/127\.0\.0\.1:\d+\/__auth\/\S+)$/);
    } catch (err) {
      if (err.code !== 'EADDRINUSE' || attempt >= 5) throw err;
    }
  }
}

async function findFfmpeg() {
  const candidates = (process.env.PATH || '').split(delimiter).map(dir => resolve(dir, 'ffmpeg'));
  for (const file of [...candidates, '/opt/homebrew/bin/ffmpeg']) {
    try {
      await access(file, constants.X_OK);
      if ((await stat(file)).isFile()) return file;
    } catch { /* Try the next PATH entry. */ }
  }
  throw Error('ffmpeg executable missing from PATH and /opt/homebrew/bin');
}

async function encode(exe, args) {
  signal.throwIfAborted();
  const child = spawn(exe, ['-v', 'error', '-y', ...args], { cwd: tmp, stdio: ['ignore', 'ignore', 'inherit'] });
  children.push(child);
  const [code] = await once(child, 'close', { signal });
  if (code !== 0) throw Error('ffmpeg exited: ' + code);
}

async function stopChild(child) {
  if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
  for (const sig of ['SIGTERM', 'SIGKILL']) {
    const limit = AbortSignal.timeout(2000);
    const exited = once(child, 'exit', { signal: limit });
    child.kill(sig);
    try {
      await exited;
      return;
    } catch (err) {
      if (!limit.aborted) throw err;
    }
  }
  throw Error('Timed out stopping child ' + child.pid);
}

async function cleanup() {
  const errors = [];
  try { socket?.close(); } catch (err) { errors.push(err); }
  for (const child of children.reverse()) {
    try { await stopChild(child); } catch (err) { errors.push(err); }
  }
  try {
    await rm(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  } catch (err) { errors.push(err); }
  return errors;
}

try {
  const ffmpeg = await findFfmpeg();
  await mkdir(home);
  const auth = await startDevDock();
  const browser = await start('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    ['--headless=new', '--remote-debugging-port=0', '--disable-background-networking', '--no-first-run',
      '--no-default-browser-check', '--user-data-dir=' + join(tmp, 'chrome'), 'about:blank'],
    { env }, 'stderr', /DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/\S+)/);
  const cdp = await connect(await pageTarget(browser));
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await cdp('Page.navigate', { url: auth });
  const { frames, end } = await capture(cdp);
  const manifest = frames.map(({ file, timestamp }, i) => {
    const seconds = ((frames[i + 1]?.timestamp ?? end) - timestamp) / 1000;
    return `file '${file}'\noption framerate 100\nduration ${seconds.toFixed(6)}\n`;
  }).join('');
  await writeFile(join(tmp, 'frames.ffconcat'), manifest);
  // GIF stores centiseconds. Its muxer needs the final delay explicitly.
  const finalDelay = Math.max(1, Math.round((end - frames.at(-1).timestamp) / 10));
  await encode(ffmpeg, ['-f', 'concat', '-safe', '0', '-i', 'frames.ffconcat', '-filter_complex',
    'scale=1120:-1:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse=dither=bayer:bayer_scale=3',
    '-fps_mode', 'vfr', '-final_delay', String(finalDelay), '-loop', '0', 'demo.gif']);
  if ((await stat(join(tmp, 'demo.gif'))).size > 6000000) throw Error('GIF exceeds 6 MB');
  await encode(ffmpeg, ['-i', 'still.png', '-vf', 'scale=1120:-1:flags=lanczos', '-frames:v', '1', 'demo.png']);
  for (const name of ['demo.png', 'demo.gif']) await copyFile(join(tmp, name), join(root, 'docs', name));
} catch (err) {
  process.exitCode ||= 1;
  console.error(signal.aborted ? signal.reason : err);
} finally {
  for (const err of await cleanup()) {
    process.exitCode ||= 1;
    console.error('Cleanup failed:', err);
  }
}
