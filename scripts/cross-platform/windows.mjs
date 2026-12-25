// What check.mjs checks on Windows only. The CI job sets up a WSL distribution named hunt-test with tmux in it.
import { execFileSync } from 'node:child_process';
import { copies } from './sessions.mjs';

const DISTRO = 'hunt-test', MUX = `tmux:${DISTRO}`, ONE = 'hunt one';
const sleep = ms => new Promise(r => setTimeout(r, ms));
const wsl = (...args) => { try { return execFileSync('wsl.exe', args, { env: { ...process.env, WSL_UTF8: '1' }, stdio: ['ignore', 'pipe', 'pipe'] }).toString().trim(); } catch (e) { return `failed: ${e.stderr}${e.stdout}`; } };
const tmux = (...args) => wsl('-d', DISTRO, '--exec', 'tmux', ...args);
const until = async (what, ms = 20000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(300)) { const v = await what(); if (v) return v; } };

/** Before Hunt starts, so its first look finds the session */
export function prepare() {
  console.log(wsl('--list', '--verbose'), tmux('-V'), tmux('new-session', '-d', '-s', ONE, '-c', '/tmp'));
  tmux('new-window', '-d', '-t', `=${ONE}:`);
}

export async function sessions({ ws, source, check, base, headers, page }) {
  const listed = name => source.sessions?.sessions.find(s => s.mux === MUX && s.id === name);
  const post = (action, body) => fetch(`${base}/api/sources/sessions/${action}`, { method: 'POST', headers, body: JSON.stringify({ mux: MUX, ...body }) });
  const s = await until(() => listed(ONE));
  const [windows, attached, created, cwd] = tmux('display-message', '-p', '-t', `=${ONE}:`, '#{session_windows}|#{session_attached}|#{session_created}|#{pane_current_path}').split('|');
  const said = s && [s.windows, s.attached, s.createdAt / 1000, s.cwd].join(' '), theirs = [windows, attached !== '0', created, cwd].join(' ');
  check('tmux session in WSL', said ?? 'missing', theirs, 'tmux display-message', said === theirs);

  // Hunt's terminal, through ConPTY and wsl.exe, as the page opens it
  let out = '', exit;
  const listen = e => {
    const m = JSON.parse(e.data);
    if (m.type === 'term-exit') exit = m;
    if (m.type !== 'term-out') return;
    out += m.data;
    if (m.data.includes('\x1b[6n')) send('term-in', { data: '\x1b[1;1R' }); // where the cursor is, which xterm.js answers
  };
  const send = (type, more) => ws.send(JSON.stringify({ type, ...more }));
  const open = () => { out = ''; exit = null; send('term-open', { gen: 1, source: 'sessions', params: { mux: MUX, id: ONE }, cols: 100, rows: 30 }); };
  const clients = () => tmux('display-message', '-p', '-t', `=${ONE}:`, '#{session_attached}');
  ws.addEventListener('message', listen);
  open();
  await until(() => out.includes('[hunt one]') || out.includes('hunt one'));
  send('term-in', { data: 'echo h$((40+2))i\r' });
  check('typing in it from Hunt', await until(() => out.includes('h42i')) ? 'answers' : `nothing: ${JSON.stringify(exit ?? out.slice(-300))}`, 'answers', 'expected', out.includes('h42i'));
  check('attached while open', clients(), '1', 'tmux', clients() === '1');
  send('term-close');
  check('attached once closed', await until(() => clients() === '0') ? '0' : clients(), '0', 'tmux', clients() === '0');
  open();
  await until(() => out.includes('h42i'));
  send('term-in', { data: '\x02d' });
  await until(() => exit);
  check('its own detach key', exit?.reason, 'Detached', 'expected', exit?.reason === 'Detached' && exit.code === 0);
  send('term-close');

  // closed while it prints nonstop, the page's connection goes on: the next one opens and answers
  open();
  await until(() => out.includes('h42i'));
  send('term-in', { data: 'yes 0123456789\r' });
  await until(() => out.length > 100000);
  const printed = out.length;
  send('term-close');
  const t0 = Date.now();
  open();
  const again = await until(() => out.includes('0123456789')), took = Date.now() - t0;
  send('term-in', { data: '\x03' });
  await sleep(1000);
  send('term-in', { data: 'clear; echo h$((50+3))i\r' });
  const answers = await until(() => out.includes('h53i'));
  check('a new terminal after closing one that prints nonstop', `${printed > 100000 && again && answers ? 'answers' : 'nothing'}, ${took} ms after ${printed} characters`, 'answers', 'expected', printed > 100000 && !!again && !!answers);
  send('term-close');
  ws.removeEventListener('message', listen);

  await page.run(`document.querySelector('#tabs [data-tab="sessions"]').click()`);
  await sleep(1500);
  await page.run(`[...document.querySelectorAll('#sessionsView .link-btn')].find(b => b.textContent === ${JSON.stringify(ONE)})?.click()`);
  await sleep(3000);
  await page.type('echo copy-me'); await page.key('Enter', 13);
  await sleep(1500);
  await page.picture('sessions-terminal');
  await copies(page, check);
  await page.key('.', 190, 'ctrl');

  const names = () => tmux('list-sessions', '-F', '#{session_name}');
  const NEW = 'hunt; $(id);'; // one name begins the other, and tmux ends a command at a last ; so only the one that was picked may change
  tmux('new-session', '-d', '-s', 'hunt; $(id)', '-c', '/');
  const renamed = await post('rename', { id: ONE, name: NEW });
  check('rename', `${renamed.status} ${names().split(/\r?\n/).sort().join(', ')}`, `200 hunt; $(id), ${NEW}`, 'tmux list-sessions', renamed.ok && names().split(/\r?\n/).sort().join() === `hunt; $(id),${NEW}`);
  const gone = await post('kill', { id: 'hun' });
  check('close one that is not there', String(gone.status), '404', 'expected', gone.status === 404);
  const killed = await post('kill', { id: NEW });
  check('close', `${killed.status} ${names()}`, '200 hunt; $(id)', 'tmux list-sessions', killed.ok && names() === 'hunt; $(id)');
  await post('kill', { id: 'hunt; $(id)' });
  check('none left', await until(() => source.sessions?.sessions.length === 0) ? '0' : 'some', '0', 'expected', source.sessions?.sessions.length === 0);
  // without tmux, the page says so rather than that there are no sessions
  const at = tmux('-V') && wsl('-d', DISTRO, '--exec', 'which', 'tmux');
  wsl('-d', DISTRO, '--exec', 'mv', at, `${at}.off`);
  await post('kill', { id: 'none' }); // makes it look again
  const why = `tmux isn't installed in ${DISTRO}.`;
  const told = await until(async () => { const t = await page.run(`document.querySelector('#sessionsView').innerText`); return t?.includes(why) && t; });
  await page.picture('sessions-no-tmux');
  check('a distribution without tmux', told ? why : JSON.stringify(source.sessions?.muxes), why, 'the page', !!told);
  wsl('-d', DISTRO, '--exec', 'mv', `${at}.off`, at);
  // with nothing in it, WSL may put the distribution to sleep though Hunt is open
  const running = () => wsl('--list', '--running', '--quiet').includes(DISTRO);
  const t = Date.now(), stopped = await until(() => !running(), 150000);
  check('WSL can sleep while Hunt runs', stopped ? `after ${Math.round((Date.now() - t) / 1000)} s` : 'kept awake', 'stops', 'wsl --list --running', !!stopped);
  // none running isn't an error
  const quiet = await until(() => source.sessions?.muxes.length === 0, 45000);
  check('once none runs', JSON.stringify(source.sessions?.muxes), '[]', 'expected', !!quiet);
}
