// Linux: the Apps tab against /proc, dpkg and the icon theme, with Chrome opened as a menu opens it and a small app of our own.
// Opens and ends programs, so it only runs on GitHub's machines.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, readdirSync, readlinkSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

const sleep = ms => new Promise(r => setTimeout(r, ms));
const run = (cmd, ...args) => { try { return execFileSync(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, DISPLAY } }).toString().trimEnd(); } catch (e) { return `${e.stdout ?? ''}${e.stderr ?? ''}`.trimEnd(); } };
// what gio opens keeps gio's output: waiting for that to end would wait for the app
const open = f => execFileSync('gio', ['launch', f], { stdio: 'ignore', env: { ...process.env, DISPLAY } });
const until = async (what, ms = 20000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(300)) { const v = await what(); if (v) return v; } return null; };
const DISPLAY = ':97';
const read = f => { try { return readFileSync(f, 'utf8'); } catch { return ''; } };
const exe = pid => { try { return readlinkSync(`/proc/${pid}/exe`); } catch { return ''; } };
/** every process below this one, itself first */
const tree = root => {
  const kids = new Map();
  for (const p of readdirSync('/proc').filter(n => /^\d+$/.test(n))) { const up = read(`/proc/${p}/stat`).split(') ').at(-1)?.split(' ')[1]; if (up) kids.set(up, [...(kids.get(up) ?? []), p]); }
  const out = [String(root)];
  for (const p of out) out.push(...(kids.get(p) ?? []));
  return out;
};

export async function apps({ api, check, project, url, base, headers, page }) {
  if (!process.env.CI) throw new Error('This opens and ends programs: only on a CI machine');
  let rows = [];
  const ws = new WebSocket(url, { headers });
  ws.onmessage = e => { const m = JSON.parse(e.data); if (m.type === 'source' && m.id === 'apps') rows = m.data.apps; };
  const act = (name, body) => api(`/api/sources/apps/${name}`, body);
  const no = async (name, body) => { try { await act(name, body); return 'done'; } catch (e) { return e.message.match(/: (\d+) /)?.[1] ?? e.message; } };
  const row = (name, ok = () => true) => until(() => rows.find(a => a.name === name && ok(a)));
  const own = a => a.processes.filter(p => p.own).map(p => p.pid).sort().join(' ');
  const menu = join(homedir(), '.local/share/applications'), bin = join(project, 'app/hunt check app');
  const ours = [], started = [];
  // a program of our own in a folder of its own, and its menu entry. A real binary: what runs a script is the shell
  const program = (id, name, path, args = '', more = '') => {
    mkdirSync(join(path, '..'), { recursive: true });
    copyFileSync('/bin/bash', path);
    writeFileSync(join(menu, `${id}.desktop`), `[Desktop Entry]\nType=Application\nName=${name}\nExec="${path}" ${args}\n${more}`);
    ours.push(join(menu, `${id}.desktop`));
  };
  const live = (...args) => { const p = spawn('systemd-run', ['--user', ...args], { stdio: 'ignore' }); started.push(p); return p; };
  const running = path => readdirSync('/proc').filter(n => /^\d+$/.test(n) && exe(n) === path);
  const screen = spawn('Xvfb', [DISPLAY, '-screen', '0', '1024x768x24'], { stdio: 'ignore' });
  try {
    await sleep(1000);
    // an app of our own: a helper from its folder, and a shell in a terminal as an editor or terminal window has. It won't quit when told to
    mkdirSync(menu, { recursive: true });
    const helperBin = join(project, 'app/helper'), code = join(project, 'app/run');
    program('hunt-check', 'Hunt check', bin, `"${code}" %u`, `Icon=${join(project, 'icon.svg')}\n`);
    copyFileSync('/bin/bash', helperBin); // sleep may be one program with many names, which a copy under another name isn't
    writeFileSync(join(project, 'app/idle'), `mkfifo "$0.pipe"\nexec 3<>"$0.pipe"\nwhile :; do read -t 60 -u 3; done\n`);
    writeFileSync(code, `"${helperBin}" "${join(project, 'app/idle')}" &\nscript -qc 'sleep 302; true' /dev/null </dev/null >/dev/null 2>&1 &\ntrap '' TERM\nwait\nwait\n`);
    writeFileSync(join(project, 'icon.svg'), '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1" fill="red"/></svg>');
    open(ours[0]);
    let a = await row('Hunt check', x => x.processes.length >= 5);
    const kids = a ? tree(a.pid) : [];
    check('an app with a terminal in it: its processes', a?.processes.map(p => p.pid).sort().join(' ') ?? `missing: ${JSON.stringify(rows.map(x => [x.name, x.processes.map(p => p.name).join(' ')]))}`, kids.slice().sort().join(' '), '/proc', !!a && a.processes.map(p => p.pid).sort().join() === kids.slice().sort().join());
    const part = kids.filter(p => [bin, helperBin].includes(exe(p))).sort(), rest = kids.filter(p => !part.includes(p));
    check('those of its own', a ? own(a) : 'missing', part.join(' '), 'what runs from its folder', !!a && part.length === 2 && rest.length >= 3 && own(a) === part.join(' '));
    check('kind, version, id', a && `${a.kind}, ${a.version}, ${a.bundleId}`, 'app, null, hunt-check', 'its .desktop file', !!a && a.kind === 'app' && a.version === null && a.bundleId === 'hunt-check' && a.hasIcon);
    const helper = a.processes.find(p => read(`/proc/${p.pid}/cmdline`).includes('app/idle'));
    check('stop with another start time', await no('kill', { pid: helper.pid, started: 1 }), '404', 'expected', await no('kill', { pid: helper.pid, started: 1 }) === '404' && exe(helper.pid) !== '');
    await act('kill', { pid: helper.pid, started: helper.startedAt });
    check('stop one of its processes', await until(() => !exe(helper.pid)) && exe(a.pid) ? 'only that one' : 'no', 'only that one', '/proc', !exe(helper.pid) && !!exe(a.pid));
    const told = await no('quit', { pid: a.pid, started: a.startedAt });
    check('quit, and it stays', told, '409', 'expected', told === '409' && !!exe(a.pid));
    await act('forceQuit', { pid: a.pid, started: a.startedAt });
    check('force quit', await until(() => !part.some(exe)) ? 'gone' : 'still there', 'gone', '/proc', !part.some(exe));
    check('what it started', rest.filter(exe).length, 'some', '/proc', rest.some(exe));
    for (const p of rest.filter(exe)) process.kill(p);
    check('and it leaves the list', await until(() => !rows.some(x => x.name === 'Hunt check')) ? 'left' : 'still listed', 'left', 'expected', !rows.some(x => x.name === 'Hunt check'));

    // the desktop itself: stand-ins with menu entries, one known by its name, one by its unit, one by the screen it holds.
    // The window manager starts an app itself, as sway and Hyprland do under uwsm, and D-Bus starts another
    const shell = join(project, 'shell/gnome-shell'), other = join(project, 'wm/hunt-wm'), child = join(project, 'child/hunt-child'), bus = join(project, 'bus/hunt-bus'), alone = join(project, 'alone/hunt-login'), wait = join(project, 'wait');
    writeFileSync(wait, 'while :; do sleep 1; done\n');
    program('org.gnome.Shell', 'GNOME Shell', shell);
    program('hunt-wm', 'Hunt WM', other);
    writeFileSync(join(project, 'wm/run'), `"${child}" "${wait}" &\nwhile :; do sleep 1; done\n`);
    program('hunt-child', 'Hunt child', child);
    program('hunt-bus', 'Hunt bus', bus);
    writeFileSync(join(menu, 'hunt-screen.desktop'), '[Desktop Entry]\nType=Application\nName=Hunt screen\nExec=Xvfb\n');
    ours.push(join(menu, 'hunt-screen.desktop'));
    live('--unit=org.gnome.Shell@hunt.service', shell, wait);
    live('--unit=wayland-wm@hunt.service', '--slice=session.slice', other, join(project, 'wm/run'));
    const services = join(homedir(), '.local/share/dbus-1/services');
    mkdirSync(services, { recursive: true });
    writeFileSync(join(services, 'org.hunt.Check.service'), `[D-BUS Service]\nName=org.hunt.Check\nExec=${bus} ${wait}\n`);
    ours.push(join(services, 'org.hunt.Check.service'));
    const toBus = (...args) => ['--user', 'call', 'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus', ...args];
    run('busctl', ...toBus('ReloadConfig'));
    started.push(spawn('busctl', toBus('StartServiceByName', 'su', 'org.hunt.Check', '0'), { stdio: 'ignore' })); // waits for a name that never comes

    // a terminal in a unit of its own, with a tmux server started in it
    const term = join(project, 'term/hunt-term'), tmux = (...args) => run('tmux', '-L', 'hunt-check-term', ...args);
    program('hunt-term', 'Hunt terminal', term);
    writeFileSync(join(project, 'term/run'), "tmux -L hunt-check-term -f /dev/null new-session -d -s kept 'sleep 303'\nwhile :; do sleep 1; done\n");
    live('--scope', '--unit=app-gnome-hunt\\x2dterm-1.scope', term, join(project, 'term/run'));
    a = await row('Hunt terminal', x => x.processes.some(p => p.name.startsWith('tmux')));
    const server = tmux('display-message', '-p', '#{pid}');
    check('a terminal, and the tmux server in its unit', a ? `${read(`/proc/${server}/cgroup`).includes('hunt\\x2dterm') ? 'one unit' : 'two units'}, ${a.processes.find(p => p.pid === server)?.own ? 'its own' : 'not its own'}` : 'missing', 'one unit, not its own', 'tmux and /proc', !!a && a.processes.find(p => p.pid === server)?.own === false && read(`/proc/${server}/cgroup`).includes('hunt\\x2dterm'));
    if (a) await act('forceQuit', { pid: a.pid, started: a.startedAt });
    await until(() => !running(term).length);
    check('force quit the terminal: the tmux session', tmux('list-sessions', '-F', '#S'), 'kept', 'tmux list-sessions', tmux('list-sessions', '-F', '#S') === 'kept' && !running(term).length);
    await until(() => !rows.some(x => x.name === 'Hunt terminal'));
    await sleep(3000);
    check('and it is no terminal', rows.find(x => x.processes.some(p => p.pid === server))?.name ?? 'not listed', 'not listed', 'expected', !rows.some(x => x.processes.some(p => p.pid === server)));
    tmux('kill-server');

    for (const [what, path, name] of [['by its name and unit', shell, 'GNOME Shell'], ['by its unit', other, 'Hunt WM'], ['by the screen it holds', exe(screen.pid), 'Hunt screen']]) {
      const [pid] = running(path).filter(p => name !== 'Hunt screen' || +p === screen.pid);
      const asked = [];
      for (const name of ['quit', 'restart', 'forceQuit', 'kill']) asked.push(await no(name, { pid }));
      for (const force of [false, true]) asked.push(await until(async () => { try { await api('/api/sources/home/kill', { pid, force }); return 'done'; } catch (e) { const s = e.message.match(/: (\d+) /)?.[1]; return s !== '410' && `${s}${/desktop session/.test(e.message) ? ' session' : ''}`; } }));
      const listed = rows.some(x => x.name === name && x.pid === pid);
      check(`the desktop itself, ${what}`, `${listed ? 'listed' : 'not listed'}, ${asked.join(' ')}, ${exe(pid) ? 'runs' : 'ended'}`, 'not listed, 404 404 404 404 400 session 400 session, runs', 'expected', !!pid && !listed && asked.join() === '404,404,404,404,400 session,400 session' && !!exe(pid));
    }

    // what the desktop or D-Bus started in their own units is closed like any app, and they go on
    for (const [what, path, name, unit] of [['the window manager', child, 'Hunt child', 'wayland-wm@hunt.service'], ['D-Bus', bus, 'Hunt bus', 'dbus']]) {
      a = await row(name, () => true);
      const [pid] = running(path), where = read(`/proc/${pid}/cgroup`).trim().split('/').at(-1);
      const got = a ? await no('quit', { pid: a.pid, started: a.startedAt }) : 'not listed';
      const gone = await until(() => !running(path).length, 5000);
      check(`an app ${what} started`, `in ${where}, quit ${got}, ${gone ? 'gone' : 'still there'}, ${running(other).length ? 'the desktop runs' : 'the desktop ended'}`, `in ${unit}, quit, gone, the desktop runs`, '/proc', where.startsWith(unit) && !!a && a.pid === pid && gone && !!running(other).length);
    }

    // a login without a screen, as cron and ssh have on some systems: its first process is no desktop
    mkdirSync(join(alone, '..'), { recursive: true });
    copyFileSync('/bin/bash', alone);
    run('sudo', 'systemd-run', `--uid=${process.getuid()}`, '--unit=hunt-login', '-p', 'PAMName=login', alone, wait);
    const first = await until(() => running(alone)[0]);
    await sleep(1500);
    const scope = read(`/proc/${first}/cgroup`).trim().split('/').at(-1), note = read(`/run/systemd/sessions/${scope.match(/^session-(.+)\.scope$/)?.[1]}`);
    const leads = note.match(/^LEADER=(\d+)/m)?.[1] === first, seat = /^SEAT=/m.test(note);
    let ended; try { await api('/api/sources/home/kill', { pid: first, force: false }); ended = await until(() => !running(alone).length, 5000) ? 'ended' : 'still there'; } catch (e) { ended = e.message.slice(0, 120); }
    check('the first process of a login without a screen', `${scope}, ${leads ? 'its leader' : 'not its leader'}, ${seat ? 'a seat' : 'no seat'}, ${ended}`, 'a session, its leader, no seat, ended', 'logind', /^session-/.test(scope) && leads && !seat && ended === 'ended');

    // Chrome, as a menu starts it. The one this check looks at pages with is listed too, as a second copy
    const others = new Set(rows.filter(x => x.name === 'Google Chrome').map(x => x.pid));
    // its icon, where its package puts it on a desktop
    const icons = join(homedir(), '.local/share/icons/hicolor/64x64/apps'), logo = '/opt/google/chrome/product_logo_64.png';
    mkdirSync(icons, { recursive: true });
    copyFileSync(logo, join(icons, 'google-chrome.png'));
    open('/usr/share/applications/google-chrome.desktop');
    a = await row('Google Chrome', x => !others.has(x.pid) && x.processes.length > 4);
    await sleep(6000);
    a = rows.find(x => x.pid === a?.pid);
    const theirs = a ? tree(a.pid).filter(p => exe(p).startsWith('/opt/google/chrome/')).sort().join(' ') : '';
    const listed = a?.processes.filter(p => exe(p.pid).startsWith('/opt/google/chrome/') && tree(a.pid).includes(p.pid)).map(p => p.pid).sort().join(' ');
    check('Chrome: its processes', listed ?? 'missing', theirs, '/proc', !!a && listed === theirs);
    // its start script leaves two cats for its output. A tab's exe is closed to others, its command line isn't
    const chrome = a ? tree(a.pid).filter(p => exe(p).startsWith('/opt/google/chrome/') || read(`/proc/${p}/cmdline`).startsWith('/opt/google/chrome/')).sort().join(' ') : '';
    const extra = a?.processes.filter(p => !p.own).map(p => p.name) ?? [];
    check('Chrome: those of its own', `${a ? own(a) : 'missing'}, not ${extra.join(' ') || 'any'}`, chrome, 'command lines in /proc', !!a && own(a) === chrome && extra.every(n => n === 'cat'));
    const version = run('google-chrome', '--version').match(/[\d.]+/)?.[0];
    check('its version', a?.version ?? 'unknown', version, 'google-chrome --version', a?.version === version);
    const mb = a.processes.filter(p => p.own).reduce((n, p) => n + +(read(`/proc/${p.pid}/smaps_rollup`).match(/^Anonymous:\s+(\d+)/m)?.[1] ?? 0) / 1024, 0);
    check('its memory, MB', String(a.memMB), mb.toFixed(1), 'smaps_rollup Anonymous, all its own', Math.abs(a.memMB - mb) < Math.max(30, mb * 0.15));
    const icon = await fetch(`${base}/api/app-icon/${a.pid}`, { headers });
    const real = readFileSync(logo), got = Buffer.from(await icon.arrayBuffer());
    check('its icon', `${icon.headers.get('content-type')}, ${got.equals(real) ? 'the same picture' : 'another'}`, 'image/png, the same picture', 'the icon theme', icon.headers.get('content-type') === 'image/png' && got.equals(real));
    await act('restart', { pid: a.pid, started: a.startedAt });
    const again = await row('Google Chrome', x => !others.has(x.pid) && x.pid !== a.pid);
    check('restart', again && !exe(a.pid) ? 'another copy' : 'no', 'another copy', '/proc', !!again && !exe(a.pid) && exe(again.pid) === '/opt/google/chrome/chrome');
    check('raise its window, not possible here', await no('show', { pid: again?.pid }), '404', 'expected', await no('show', { pid: again?.pid }) === '404');

    await page.run('closeSettings()');
    await page.click('#tabs [data-tab="apps"]', 2000);
    await page.run(`HuntViews.apps.toggle('${again.pid}')`);
    await sleep(800);
    await page.picture('apps');
    const text = await page.run(`document.getElementById('appsView').innerText`);
    check('in the page', /Google Chrome/.test(text) && text.includes(version) ? 'listed, with its version' : text.slice(0, 200), 'listed, with its version', 'expected', /Google Chrome/.test(text) && text.includes(version));
    const drawn = await page.run(`(() => { const i = document.querySelector('.app-icon[src$="/${again.pid}"]'); return i ? i.naturalWidth : 0; })()`);
    check('in the page: its icon is drawn', `${drawn} px wide`, '64 px or more', 'expected', drawn >= 64);
    await page.run(`void HuntViews.vitals.app('quit', '${again.pid}', 'Google Chrome', ${again.startedAt})`);
    const asks = await until(() => page.run(`document.getElementById('confirmModal').style.display !== 'none' && document.getElementById('confirmDetail').textContent`), 5000);
    await page.run(`document.getElementById('confirmNo').click()`);
    await sleep(1000);
    check('quit from Home asks first', asks || 'nothing', 'Unsaved work may be lost.', 'expected', asks === 'Unsaved work may be lost.' && !!exe(again.pid));
    await act('quit', { pid: again.pid, started: again.startedAt });
    check('quit', await until(() => !exe(again.pid)) ? 'gone' : 'still there', 'gone', '/proc', !exe(again.pid));
    const { errors } = page;
    check('script errors in the Apps tab', errors.join(' | ') || 'none', 'none', 'expected', !errors.length);
  } finally {
    ws.close();
    for (const f of ours) rmSync(f, { force: true });
    run('systemctl', '--user', 'stop', 'org.gnome.Shell@hunt.service', 'wayland-wm@hunt.service');
    run('sudo', 'systemctl', 'stop', 'hunt-login');
    run('tmux', '-L', 'hunt-check-term', 'kill-server');
    for (const p of started) p.kill();
    screen.kill();
  }
}
