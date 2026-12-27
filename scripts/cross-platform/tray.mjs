// Linux: Hunt's icon in a real tray (Xfce's panel), closing the window with and without one, and a notification (dunst).
//   dbus-run-session -- node scripts/cross-platform/tray.mjs <hunt binary> [folder for screenshots]
// Needs xvfb, openbox, wmctrl, xprop, xterm, xfce4-panel, dunst and gdbus. The bus, screen and home are its own.
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const [bin, shots = 'shots'] = process.argv.slice(2).map(p => resolve(p));
mkdirSync(shots, { recursive: true });
const home = mkdtempSync(join(tmpdir(), 'hunt-tray-')), data = join(home, 'data');
mkdirSync(data);
writeFileSync(join(data, 'hunt-settings.json'), '{"onboarded":true}');
Object.assign(process.env, { HOME: home, XDG_CONFIG_HOME: join(home, '.config'), XDG_CACHE_HOME: join(home, '.cache'), XDG_DATA_HOME: join(home, '.local/share'), DISPLAY: ':96', HUNT_DATA: data, HUNT_PORT: '4605' });
delete process.env.WAYLAND_DISPLAY;

const sleep = ms => new Promise(r => setTimeout(r, ms));
const run = (cmd, ...args) => { try { return execFileSync(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000 }).toString().trimEnd(); } catch (e) { return `${e.stdout ?? ''}${e.stderr ?? ''}`.trimEnd(); } };
const until = async (what, ms = 20000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(300)) { const v = await what(); if (v) return v; } return null; };
const rows = [];
const check = (what, hunt, wanted, ok) => { rows.push([ok ? 'ok' : 'MISS', what, hunt, wanted]); if (!ok) process.exitCode = 1; };
const started = [];
const start = (cmd, ...args) => { const p = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'] }); p.out = ''; for (const s of [p.stdout, p.stderr]) s.on('data', d => { p.out += d; }); p.on('error', e => { p.out += e; }); started.push(p); return p; };
const gone = p => p.exitCode !== null || p.signalCode !== null;
const windows = () => run('wmctrl', '-l').split('\n').filter(l => /\bHunt$/.test(l)).length;
const open = async () => { const h = start(bin); await until(() => h.out.includes('the page is connected') && windows() === 1, 60000); return h; };
const gdbus = (...a) => run('gdbus', 'call', '--session', ...a);
const items = () => [...gdbus('--dest', 'org.kde.StatusNotifierWatcher', '--object-path', '/StatusNotifierWatcher', '--method', 'org.freedesktop.DBus.Properties.Get', 'org.kde.StatusNotifierWatcher', 'RegisteredStatusNotifierItems').matchAll(/'([^']+)'/g)].map(m => m[1]);
const picture = name => run('import', '-window', 'root', join(shots, `${name}.png`));

try {
  start('Xvfb', ':96', '-screen', '0', '1440x900x24');
  await sleep(1500);
  start('openbox');
  await sleep(1000);

  // no tray: closing the window ends Hunt
  let hunt = await open();
  check('with no tray: the window', `${windows()} window, ${gone(hunt) ? 'ended' : 'running'}`, '1 window, running', windows() === 1 && !gone(hunt));
  run('wmctrl', '-c', 'Hunt');
  await until(() => gone(hunt));
  check('with no tray: closed', gone(hunt) ? `ended with ${hunt.exitCode}` : 'still running', 'ended with 0', hunt.exitCode === 0);

  // a tray: closing leaves the icon, and its menu brings the window back
  const panel = start('xfce4-panel', '--disable-wm-check');
  const dunst = start('dunst');
  await until(() => gdbus('--dest', 'org.kde.StatusNotifierWatcher', '--object-path', '/StatusNotifierWatcher', '--method', 'org.freedesktop.DBus.Properties.Get', 'org.kde.StatusNotifierWatcher', 'IsStatusNotifierHostRegistered').includes('true'));
  hunt = await open();
  const item = await until(() => items()[0]);
  check('the tray has its icon', item ? 'one' : `none (panel: ${panel.out.slice(-300)}; hunt: ${hunt.out.slice(-300)})`, 'one', items().length === 1);
  picture('tray');
  const server = createServer((q, r) => r.end()).listen(45874, '127.0.0.1');
  const told = await until(() => { const h = run('dunstctl', 'history') + run('dunstctl', 'count'); return h.includes('45874') && h; }, 25000) ?? '';
  picture('notification');
  run('dunstctl', 'close-all');
  const history = await until(() => { const h = run('dunstctl', 'history'); return h.includes('45874') && h; }, 5000);
  check('a server starts: notification', history?.match(/Port 45874[^"]*/)?.[0] ?? `nothing (${told.slice(0, 200)}; dunst: ${dunst.out.slice(-200)}; hunt: ${hunt.out.slice(-300)})`, 'Port 45874 …', !!history && /"data"\s*:\s*"Hunt"/.test(history));
  server.close();

  run('wmctrl', '-c', 'Hunt');
  await until(() => windows() === 0);
  await sleep(2000);
  const answers = async () => (await fetch('http://127.0.0.1:4605/healthz').catch(() => null))?.status;
  check('closed to the tray', `${windows()} windows, ${gone(hunt) ? 'ended' : 'running'}`, '0 windows, running', windows() === 0 && !gone(hunt));
  const said = () => (run('dunstctl', 'history').match(/"data"\s*:\s*"Hunt is still running"/g) ?? []).length;
  run('dunstctl', 'close-all');
  check('and says so', String(await until(() => { run('dunstctl', 'close-all'); return said(); }, 8000) ?? 0), '1', said() === 1);
  check('it still answers', String(await answers()), 'any answer', !!(await answers()));

  if (item) {
    const [, dest, path] = item.match(/^([^/@]+)@?(\/.*)$/);
    const menu = gdbus('--dest', dest, '--object-path', path, '--method', 'org.freedesktop.DBus.Properties.Get', 'org.kde.StatusNotifierItem', 'Menu').match(/objectpath '([^']+)'/)?.[1];
    const layout = () => gdbus('--dest', dest, '--object-path', menu, '--method', 'com.canonical.dbusmenu.GetLayout', '0', '--', '-1', '[]');
    const click = label => { const id = layout().match(new RegExp(`\\((\\d+), \\{[^}]*'label': <'${label}'>`))?.[1]; run('gdbus', 'call', '--session', '--dest', dest, '--object-path', menu, '--method', 'com.canonical.dbusmenu.Event', id ?? '0', 'clicked', '<0>', '0'); return id; };
    const labels = [...layout().matchAll(/'label': <'([^']*)'>/g)].map(m => m[1]).join(', ');
    check('its menu', labels || layout().slice(0, 300), 'Hunt: N listeners, Show Dashboard, Quit Hunt', /^Hunt: \d+ listeners?, Show Dashboard, Quit Hunt$/.test(labels));
    click('Show Dashboard');
    check('Show Dashboard', `${await until(() => windows()) ?? 0} window`, '1 window', windows() === 1);
    await sleep(3000);
    picture('tray-again');
    run('wmctrl', '-c', 'Hunt');
    await until(() => windows() === 0);
    await sleep(2500);
    run('dunstctl', 'close-all');
    check('closed once more: says it', `${said()} time in all`, '1 time in all', said() === 1);
    // opened from the menu again: the copy in the tray shows its window
    const second = start(bin);
    await until(() => gone(second) && windows() === 1);
    check('started a second time', `${windows()} window, the second ${gone(second) ? 'ended' : 'stays'}`, '1 window, the second ended', windows() === 1 && gone(second) && !gone(hunt));
    run('wmctrl', '-c', 'Hunt');
    await until(() => windows() === 0);
    click('Quit Hunt');
    await until(() => gone(hunt));
    check('Quit Hunt', gone(hunt) ? `ended with ${hunt.exitCode}` : 'still running', 'ended with 0', hunt.exitCode === 0);
  }

  // the tray goes away while Hunt is closed to it: the window comes back, and closing that ends Hunt
  hunt = await open();
  await until(() => items().length);
  run('wmctrl', '-c', 'Hunt');
  await until(() => windows() === 0);
  await sleep(2000);
  const hidden = windows() === 0 && !gone(hunt);
  start('xterm', '-T', 'someone typing');
  const front = () => run('xprop', '-id', run('xprop', '-root', '_NET_ACTIVE_WINDOW').split(' ').at(-1), 'WM_NAME').match(/"(.*)"/)?.[1];
  await until(() => front() === 'someone typing');
  panel.kill();
  await until(() => gone(panel));
  await until(() => windows(), 40000);
  check('closed, then the tray goes away', `${hidden ? 'was in the tray' : 'was not in the tray'}, ${windows()} window`, 'was in the tray, 1 window', hidden && windows() === 1);
  await sleep(3000);
  check('and leaves the focus where it was', front() ?? 'nowhere', 'someone typing', front() === 'someone typing');
  run('wmctrl', '-c', 'Hunt');
  await until(() => gone(hunt));
  check('closed again, with no tray', gone(hunt) ? 'ended' : 'still running', 'ended', gone(hunt));
} finally {
  for (const p of started.reverse()) if (!gone(p)) p.kill();
  console.log(['|  | What | Hunt | Expected |', '| - | - | - | - |', ...rows.map(r => `| ${r.map(x => String(x).replace(/[|\n]/g, ' ')).join(' | ')} |`)].join('\n'));
}
setTimeout(() => process.exit(), 1000).unref();
