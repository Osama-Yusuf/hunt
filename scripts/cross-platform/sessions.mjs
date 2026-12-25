// Linux: terminal sessions of its own (tmux, screen, Zellij), what Hunt says about each, and the terminal in the page.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

const sleep = ms => new Promise(r => setTimeout(r, ms));
const run = (cmd, ...args) => { try { return execFileSync(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'] }).toString().trimEnd(); } catch (e) { return `${e.stdout ?? ''}${e.stderr ?? ''}`.trimEnd(); } };
const until = async (what, ms = 15000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(300)) { const v = await what(); if (v) return v; } return null; };
const NAME = 'hunt check', PORT = 45873;

/** Ctrl Shift C in the page's terminal, which shows copy-me */
export async function copies(page, check) {
  await page.run(`document.addEventListener('copy', e => { window.copied = e.clipboardData.getData('text/plain'); }); term.selectAll()`);
  await page.key('C', 67, 'ctrl', 'shift');
  const copied = await page.run('window.copied');
  check('in the page: Ctrl Shift C copies', copied?.includes('copy-me') ? 'the text' : String(copied), 'the text', 'its copy event', !!copied?.includes('copy-me'));
}

export async function sessions({ api, check, project, url, headers, page }) {
  const seen = new Map();
  let started = 0, shown = '';
  const ws = new WebSocket(url, { headers });
  await new Promise(r => { ws.onopen = r; });
  ws.onmessage = e => {
    const m = JSON.parse(e.data);
    if (m.type === 'source' && m.id === 'sessions') { seen.clear(); for (const s of m.data.sessions) seen.set(`${s.mux}:${s.name}`, s); }
    if (m.type === 'term-start') { started++; shown = ''; }
    if (m.type === 'term-out') shown = (shown + m.data).slice(-3000);
    if (m.type === 'term-exit') console.log('terminal ended:', m.reason, m.code ?? '');
  };
  const act = (name, mux, id, more = {}) => api(`/api/sources/sessions/${name}`, { mux, id, ...more });
  const send = m => ws.send(JSON.stringify(m));
  const tmux = (...a) => run('tmux', ...a);
  try {
    tmux('new-session', '-d', '-s', NAME, '-c', project, '-x', '100', '-y', '30');
    tmux('new-session', '-d', '-s', 'hunt check two');
    tmux('new-window', '-t', `=${NAME}:`, '-c', project, `exec node -e "require('http').createServer().listen(${PORT},'127.0.0.1')"`);
    tmux('select-window', '-t', `=${NAME}:0`);
    run('screen', '-dmS', 'hunt-check');
    // with no config Zellij opens its first-run questions, which take what's typed
    const kdl = join(homedir(), '.config/zellij');
    if (process.env.CI && !existsSync(join(kdl, 'config.kdl'))) { mkdirSync(kdl, { recursive: true }); writeFileSync(join(kdl, 'config.kdl'), 'show_startup_tips false\nshow_release_notes false\n'); }
    run('zellij', 'attach', '--create-background', 'hunt-check');

    // what the list says
    const s = await until(() => seen.get(`tmux:${NAME}`)?.ports.length && seen.get(`tmux:${NAME}`));
    const asked = tmux('display-message', '-p', '-t', `=${NAME}:`, '#{session_windows} #{session_attached} #{session_created} #{pane_current_path}');
    const says = s && `${s.windows} ${+s.attached} ${s.createdAt / 1000} ${s.cwd}`;
    check('tmux session: windows, attached, created, folder', says === asked ? 'the same' : says, says === asked ? 'the same' : asked, 'tmux display-message', says === asked);
    check('ports inside it', s?.ports.join(' ') ?? 'nothing', String(PORT), 'what it runs', s?.ports.join() === String(PORT));
    const row = await until(async () => (await api('/api/ports')).ports.find(p => p.port === PORT));
    check('its row in Ports names the pane', row?.tmux?.target ?? 'nothing', `${NAME}:1.0`, 'where it was started', row?.tmux?.target === `${NAME}:1.0`);
    const names = [...seen.values()].filter(x => x.mux === 'tmux').map(x => x.name).sort().join(', '), all = tmux('list-sessions', '-F', '#{session_name}').split('\n').sort().join(', ');
    check('tmux sessions', names, all, 'tmux list-sessions', names === all);
    const scr = seen.get('screen:hunt-check'), ls = run('screen', '-ls').match(/\t(\d+\.hunt-check)\t/)?.[1];
    check('screen session', scr ? `${scr.id}, attached: ${scr.attached}` : 'nothing', `${ls}, attached: false`, 'screen -ls', !!ls && scr?.id === ls && scr.attached === false);
    const age = Date.now() - (scr?.createdAt ?? 0);
    check('screen session started', `${Math.round(age / 1000)} s ago`, 'under a minute ago', 'when it was started', age > 0 && age < 60000);
    const zel = await until(() => seen.get('zellij:hunt-check')), zls = run('zellij', 'list-sessions', '--no-formatting');
    check('Zellij session', zel?.state ?? 'nothing', 'running', 'zellij list-sessions', zel?.state === 'running' && zls.includes('hunt-check [Created') && !zls.includes('EXITED'));

    // a terminal of Hunt's own: what's typed arrives, and closing it leaves the session alone
    let gen = 0;
    for (const [mux, id] of [['tmux', NAME], ['screen', ls], ['zellij', 'hunt-check']]) {
      const said = join(project, `typed-${mux}`), n = started;
      send({ type: 'term-open', gen: ++gen, source: 'sessions', params: { mux, id }, cols: 90, rows: 25 });
      await until(() => started > n);
      await sleep(2500);
      send({ type: 'term-in', data: `echo "$((40+2)) $(tty)" > '${said}'\r` });
      const text = await until(() => existsSync(said) && readFileSync(said, 'utf8').trim());
      check(`${mux}: typed in Hunt's terminal`, text ?? 'nothing', '42 and a tty', 'what its shell wrote', /^42 \/dev\/pts\/\d+$/.test(text ?? ''));
      if (!text) console.log(`${mux} showed:`, JSON.stringify(shown));
      if (mux === 'tmux') {
        const on = await until(() => seen.get(`tmux:${NAME}`)?.attached === true), theirs = tmux('list-clients', '-t', `=${NAME}`, '-F', '#{client_width}x#{client_height}');
        check('it shows as attached, at the size asked for', `${on ? 'attached' : 'not attached'}, 90x25`, `attached, ${theirs}`, 'tmux list-clients', !!on && theirs === '90x25');
      }
      send({ type: 'term-close' });
      await sleep(800);
    }
    const left = await until(() => tmux('list-clients') === '' && seen.get(`tmux:${NAME}`)?.attached === false);
    check('closed terminal', left ? 'detached, session still there' : 'still attached', 'detached, session still there', 'tmux list-clients', !!left);

    // the page: open it from the list, type, interrupt with Ctrl C, copy
    await page.run('closeSettings()');
    await page.click('#tabs [data-tab="sessions"]', 1500);
    await page.picture('sessions');
    await page.run(`[...document.querySelectorAll('#sessionsView .link-btn')].find(b => b.textContent === ${JSON.stringify(NAME)})?.click()`);
    await sleep(2500);
    const paged = join(project, 'typed-page');
    await page.type('sleep 300'); await page.key('Enter', 13);
    await sleep(500);
    await page.key('c', 67, 'ctrl');
    await sleep(500);
    await page.type(`echo copy-me; echo interrupted > '${paged}'`); await page.key('Enter', 13);
    const interrupted = await until(() => existsSync(paged) && readFileSync(paged, 'utf8').trim());
    check('in the page: typing, and Ctrl C reaches the session', interrupted ?? 'nothing', 'interrupted', 'what its shell wrote', interrupted === 'interrupted');
    await page.picture('sessions-terminal');
    await copies(page, check);
    await page.key('.', 190, 'ctrl');
    const closed = await page.run(`document.getElementById('termModal').style.display`);
    check('in the page: Ctrl . closes it', closed, 'none', 'expected', closed === 'none');

    // rename and close reach the one picked, not another whose name starts the same
    await act('rename', 'tmux', NAME, { name: 'hunt renamed' });
    let list = tmux('list-sessions', '-F', '#{session_name}');
    check('rename', list.replace('\n', ', '), 'hunt check two, hunt renamed', 'tmux list-sessions', list === 'hunt check two\nhunt renamed');
    await until(() => seen.has('tmux:hunt renamed'));
    await act('kill', 'tmux', 'hunt renamed');
    await act('kill', 'screen', ls);
    await act('kill', 'zellij', 'hunt-check');
    await sleep(1000);
    list = `${tmux('list-sessions', '-F', '#{session_name}')}, screen: ${run('screen', '-ls').includes('hunt-check')}, zellij: ${/hunt-check(?!.*EXITED)/.test(run('zellij', 'list-sessions', '--no-formatting'))}`;
    check('close', list, 'hunt check two, screen: false, zellij: false', 'each one\'s own list', list === 'hunt check two, screen: false, zellij: false');
  } finally {
    ws.close();
    for (const n of [NAME, 'hunt check two', 'hunt renamed']) tmux('kill-session', '-t', `=${n}`);
    run('screen', '-S', 'hunt-check', '-X', 'quit');
    run('zellij', 'delete-session', '--force', 'hunt-check');
  }
}
