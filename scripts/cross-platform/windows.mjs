// What check.mjs checks on Windows only. The CI job sets up a WSL distribution named hunt-test with tmux in it.
import { execFileSync } from 'node:child_process';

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

export async function sessions({ ws, source, check, base, headers }) {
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
  ws.removeEventListener('message', listen);

  const names = () => tmux('list-sessions', '-F', '#{session_name}');
  tmux('new-session', '-d', '-s', 'hunt', '-c', '/'); // one name begins the other: only the one that was picked may change
  const renamed = await post('rename', { id: ONE, name: 'hunt two; $(id)' });
  check('rename', `${renamed.status} ${names().split(/\r?\n/).sort().join(', ')}`, '200 hunt, hunt two; $(id)', 'tmux list-sessions', renamed.ok && names().split(/\r?\n/).sort().join() === 'hunt,hunt two; $(id)');
  const gone = await post('kill', { id: 'hun' });
  check('close one that is not there', String(gone.status), '404', 'expected', gone.status === 404);
  const killed = await post('kill', { id: 'hunt' });
  check('close', `${killed.status} ${names()}`, '200 hunt two; $(id)', 'tmux list-sessions', killed.ok && names() === 'hunt two; $(id)');
  await post('kill', { id: 'hunt two; $(id)' });
  check('none left', await until(() => source.sessions?.sessions.length === 0) ? '0' : 'some', '0', 'expected', source.sessions?.sessions.length === 0);
  // with nothing in it, WSL may put the distribution to sleep though Hunt is open
  const running = () => wsl('--list', '--running', '--quiet').includes(DISTRO);
  const t = Date.now(), stopped = await until(() => !running(), 150000);
  check('WSL can sleep while Hunt runs', stopped ? `after ${Math.round((Date.now() - t) / 1000)} s` : 'kept awake', 'stops', 'wsl --list --running', !!stopped);
}
