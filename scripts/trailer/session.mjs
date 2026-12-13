// Run with Node 22+ after building Hunt. See README.md in this directory.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { constants } from 'node:fs';
import { access, mkdir, mkdtemp, rm, stat } from 'node:fs/promises';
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

export async function runCapture(render) {
  try {
    const ffmpeg = await findFfmpeg();
    await mkdir(home);
    const auth = await startDevDock();
    const browser = await start('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      ['--headless=new', '--use-mock-keychain', '--password-store=basic', '--remote-debugging-port=0', '--disable-background-networking', '--no-first-run',
        '--force-color-profile=srgb', '--lang=en-US', '--no-default-browser-check',
        '--user-data-dir=' + join(tmp, 'chrome'), 'about:blank'],
      { env }, 'stderr', /DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/\S+)/);
    const cdp = await connect(await pageTarget(browser));
    const js = async expression => {
      const reply = await cdp('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
      if (reply.exceptionDetails) throw Error(reply.exceptionDetails.exception?.description || 'Page evaluation failed');
      return reply.result.value;
    };
    const png = async () => {
      const text = await js(`[document.body.innerText, ...Array.from(document.querySelectorAll('input,textarea'),
        e => e.getBoundingClientRect().width ? e.value : '')].join('\\n')`);
      if (privateText(text, realUser)) throw Error('Unexpected path visible in capture');
      const { data } = await cdp('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
      return Buffer.from(data, 'base64');
    };
    await render({ cdp, js, png, auth, root, tmp, home, signal, encode: args => encode(ffmpeg, args) });
  } finally {
    for (const err of await cleanup()) {
      process.exitCode ||= 1;
      console.error('Cleanup failed:', err);
    }
  }
}
