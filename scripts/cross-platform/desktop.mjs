// Linux: the Apps tab on a real desktop without a screen, GNOME Shell or KWin with Plasma's shell. What the desktop
// runs as must not be listed or ended, and ending an app or a terminal must leave the desktop and tmux running. Then the window and the tray icon:
// closing hides Hunt only where the desktop shows its icon, and a desktop that stops showing icons brings the window back.
//   node scripts/cross-platform/desktop.mjs <hunt binary> gnome|kde
// Not real here: the units are written below under the desktops' own names, apps are opened with systemd-run, by D-Bus or by
// their command, and nobody logs in (a stand-in for GDM that only says its version, no SDDM, no gnome-session, no ksmserver).
// It starts and ends programs, so it only runs on GitHub's machines.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
if (!process.env.CI) throw new Error('This starts a desktop and ends programs: only on a CI machine');
const [bin, kind] = process.argv.slice(2), kde = kind === 'kde';
const sleep = ms => new Promise(r => setTimeout(r, ms));
const run = (cmd, ...args) => { try { return execFileSync(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'], timeout: 30000, env }).toString().trimEnd(); } catch (e) { return `${e.stdout ?? ''}${e.stderr ?? ''}${e.message}`.trimEnd(); } };
const until = async (what, ms = 30000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(400)) { const v = await what(); if (v) return v; } return null; };
let env = { ...process.env, DBUS_SESSION_BUS_ADDRESS: `unix:path=${process.env.XDG_RUNTIME_DIR}/bus` };
const rows = []; const check = (what, got, want, ok) => { rows.push(`| ${ok ? 'ok' : 'MISS'} | ${what} | ${got} | ${want} |`); if (!ok) process.exitCode = 1; };
const read = f => { try { return readFileSync(f, 'utf8'); } catch { return ''; } };
const exe = p => { try { return readlinkSync(`/proc/${p}/exe`); } catch { return ''; } };
const alive = (p, start) => { const s = read(`/proc/${p}/stat`).split(') ').at(-1).split(' '); return s[0] !== 'Z' && s[19] === start; };
const mine = () => readdirSync('/proc').filter(n => /^\d+$/.test(n)).map(pid => ({ pid, start: read(`/proc/${pid}/stat`).split(') ').at(-1).split(' ')[19], uid: read(`/proc/${pid}/status`).match(/^Uid:\s+(\d+)/m)?.[1], ppid: read(`/proc/${pid}/status`).match(/^PPid:\s+(\d+)/m)?.[1], name: read(`/proc/${pid}/comm`).trim(), exe: exe(pid), cgroup: read(`/proc/${pid}/cgroup`).trim().replace(/^0::/, ''), fds: (() => { try { return readdirSync(`/proc/${pid}/fd`).length; } catch { return 'closed'; } })() })).filter(p => p.uid === String(process.getuid()) && p.cgroup.includes('user@'));

const units = join(homedir(), '.config/systemd/user'); mkdirSync(units, { recursive: true });
const unit = (name, start, after = '') => { writeFileSync(join(units, name), `[Unit]\n${after}\n[Service]\nSlice=session.slice\nExecStart=${start}\n`); return name; };
if (kde) {
  unit('plasma-kwin_wayland.service', '/usr/bin/kwin_wayland_wrapper --virtual --width 1280 --height 800 --xwayland --no-lockscreen');
  unit('plasma-plasmashell.service', '/usr/bin/plasmashell --no-respawn');
} else unit('org.gnome.Shell@hunt.service', '/usr/bin/gnome-shell --headless --virtual-monitor 1280x800');
run('systemctl', '--user', 'daemon-reload');
// GNOME: a small extension of our own counts Hunt's windows and closes them as the X in the title bar does
if (!kde) {
  const e = join(homedir(), '.local/share/gnome-shell/extensions/hunt-check@hunt'); mkdirSync(e, { recursive: true });
  writeFileSync(join(e, 'metadata.json'), JSON.stringify({ uuid: 'hunt-check@hunt', name: 'c', description: 'c', 'session-modes': ['user', 'unlock-dialog'], 'shell-version': ['48', '49', '50', '51'] }));
  writeFileSync(join(e, 'extension.js'), `import GLib from 'gi://GLib';
export default class { enable() { this.t = GLib.timeout_add(0, 400, () => {
  const w = global.get_window_actors().map(a => a.meta_window).filter(m => m.get_title() === 'Hunt');
  GLib.file_set_contents('/tmp/hunt-windows', String(w.length));
  if (GLib.file_test('/tmp/hunt-close', GLib.FileTest.EXISTS)) { GLib.unlink('/tmp/hunt-close'); w.forEach(m => m.delete(global.get_current_time())); }
  return true; }); } disable() { GLib.source_remove(this.t); } }`);
  // the shell only has a lock screen when GDM is there: a stand-in that says its version
  writeFileSync('/tmp/gdm.conf', '<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd"><busconfig><policy user="root"><allow own="org.gnome.DisplayManager"/></policy><policy context="default"><allow send_destination="org.gnome.DisplayManager"/></policy></busconfig>');
  writeFileSync('/tmp/gdm.js', `const { Gio, GLib } = imports.gi;
const o = { get Version() { return '50.0'; } };
const x = Gio.DBusExportedObject.wrapJSObject('<node><interface name="org.gnome.DisplayManager.Manager"><property name="Version" type="s" access="read"/></interface></node>', o);
x.export(Gio.DBus.system, '/org/gnome/DisplayManager/Manager');
Gio.bus_own_name_on_connection(Gio.DBus.system, 'org.gnome.DisplayManager', 0, null, null);
new GLib.MainLoop(null, false).run();`);
  run('sudo', 'cp', '/tmp/gdm.conf', '/usr/share/dbus-1/system.d/hunt-gdm.conf'); run('sudo', 'systemctl', 'reload', 'dbus');
  spawn('sudo', ['gjs', '/tmp/gdm.js'], { stdio: 'inherit' }); await sleep(2500);
  for (const [k, v] of [['lock-enabled', 'false'], ['idle-activation-enabled', 'true']]) run('gsettings', 'set', 'org.gnome.desktop.screensaver', k, v);
  run('gsettings', 'set', 'org.gnome.shell', 'enabled-extensions', "['hunt-check@hunt']"); run('gsettings', 'set', 'org.gnome.shell', 'disable-user-extensions', 'false');
}
run('systemctl', '--user', 'set-environment', `XDG_CURRENT_DESKTOP=${kde ? 'KDE' : 'GNOME'}`, 'XDG_SESSION_TYPE=wayland', ...(kde ? ['QT_QPA_PLATFORM=wayland', 'KDE_FULL_SESSION=true'] : []));
const main = kde ? 'plasma-kwin_wayland.service' : 'org.gnome.Shell@hunt.service';
console.log(run('systemctl', '--user', 'start', main));
const wl = await until(() => readdirSync(process.env.XDG_RUNTIME_DIR).find(n => /^wayland-\d+$/.test(n)));
await sleep(6000);
const said = Object.fromEntries(run('systemctl', '--user', 'show-environment').split('\n').map(l => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
const x = said.DISPLAY || `:${readdirSync('/tmp/.X11-unix').map(n => n.slice(1)).at(-1)}`;
env = { ...env, WAYLAND_DISPLAY: wl ?? 'wayland-0', DISPLAY: x, XDG_CURRENT_DESKTOP: kde ? 'KDE' : 'GNOME', XDG_SESSION_TYPE: 'wayland', ...(said.XAUTHORITY && { XAUTHORITY: said.XAUTHORITY }) };
run('systemctl', '--user', 'set-environment', ...['WAYLAND_DISPLAY', 'DISPLAY', 'XAUTHORITY'].filter(k => env[k]).map(k => `${k}=${env[k]}`));
if (kde) { console.log(run('systemctl', '--user', 'start', 'plasma-plasmashell.service')); await sleep(9000); console.log(run('systemctl', '--user', 'status', 'plasma-plasmashell.service', '--no-pager', '-n', '15')); }
console.log(`screen: ${wl} ${x}\n${run('systemctl', '--user', 'status', main, '--no-pager', '-n', '25')}`);

// as the desktop opens them: each app in a scope of its own
const X = spawn('systemd-run', ['--user', '--scope', '--unit=app-hunt-xclient-1.scope', 'xterm', '-e', 'sleep 900'], { env, stdio: 'inherit' }); // brings up Xwayland
const app = kde ? { id: 'org.kde.kwrite', exe: 'kwrite' } : { id: 'org.gnome.TextEditor', exe: 'gnome-text-editor' };
const term = kde ? { id: 'org.kde.konsole', exe: 'konsole' } : { id: 'org.gnome.Terminal', exe: 'gnome-terminal-server' };
let n = 10;
const openApp = () => spawn('systemd-run', ['--user', '--scope', `--unit=app-${app.id}-${n++}.scope`, `/usr/bin/${app.exe}`], { env, stdio: 'inherit' });
const openTerm = cmd => kde ? spawn('systemd-run', ['--user', '--scope', `--unit=app-${term.id}-${n++}.scope`, 'konsole', '-e', 'sh', '-c', cmd], { env, stdio: 'inherit' }) : spawn('gnome-terminal', ['--', 'sh', '-c', cmd], { env, stdio: 'inherit' });
// as uwsm runs a compositor: a stand-in of its own unit, which starts an app itself. And one that D-Bus starts
const wm = join(homedir(), 'hunt-wm'), wmRun = join(homedir(), 'hunt-wm.run');
copyFileSync('/bin/bash', wm);
writeFileSync(wmRun, 'xterm -e sleep 901 &\nwhile :; do sleep 1; done\n');
unit('wayland-wm@hunt.service', `${wm} ${wmRun}`);
run('systemctl', '--user', 'daemon-reload');
run('systemctl', '--user', 'start', 'wayland-wm@hunt.service');
const byBus = kde ? { id: 'org.kde.dolphin', call: ['org.freedesktop.FileManager1', '/org/freedesktop/FileManager1', 'org.freedesktop.FileManager1.ShowFolders', "['file:///usr']", ''] } : { id: 'org.gnome.TextEditor', call: ['org.gnome.TextEditor', '/org/gnome/TextEditor', 'org.freedesktop.Application.Activate', '{}'] };
run('dbus-update-activation-environment', ...['WAYLAND_DISPLAY', 'DISPLAY', 'XAUTHORITY'].filter(k => env[k]));
console.log(run('gdbus', 'call', '--session', '--timeout', '20', '--dest', byBus.call[0], '--object-path', byBus.call[1], '--method', ...byBus.call.slice(2)));
// a browser that draws with an engine all apps share. None on Plasma: Falkon's package doesn't install on this machine
const web = kde ? null : { id: 'org.gnome.Epiphany', exe: 'epiphany', engine: /^WebKit/ };
if (web) spawn('systemd-run', ['--user', '--scope', `--unit=app-${web.id}-9.scope`, web.exe, 'about:blank'], { env, stdio: 'inherit' });
openTerm('tmux -L real new-session -d -s kept "sleep 900"; exec sleep 900');
await sleep(8000);
console.log(mine().map(p => `${p.pid} ${p.ppid} ${p.name} ${p.exe || '(closed)'} fds ${p.fds} ${p.cgroup.split('user@')[1]}`).join('\n'));

const hunt = spawn(bin, ['serve'], { env: { ...env, HUNT_DATA: mkdtempSync(join(tmpdir(), 'hd-')), HUNT_PORT: '4633' } });
hunt.stderr.on('data', d => process.stderr.write(d));
const link = await new Promise(ok => { let s = ''; hunt.stdout.on('data', d => { s += d; const m = s.match(/http:\S+__auth\/\S+/); if (m) ok(m[0]); }); });
const base = 'http://127.0.0.1:4633', headers = { origin: base, 'content-type': 'application/json' };
headers.cookie = (await fetch(link, { redirect: 'manual' })).headers.getSetCookie().map(c => c.split(';')[0]).join('; ');
const post = async (path, body) => { const r = await fetch(`${base}/api/sources/${path}`, { method: 'POST', headers, body: JSON.stringify(body) }); return `${r.status}${r.ok ? '' : /desktop session/.test(await r.text()) ? ' session' : ''}`; };
let list = []; const ws = new WebSocket('ws://127.0.0.1:4633/', { headers }); ws.onmessage = e => { const m = JSON.parse(e.data); if (m.type === 'source' && m.id === 'apps') list = m.data.apps; };
await sleep(12000);
const show = () => list.map(a => `  ${a.name} (${a.bundleId}, ${a.kind}) ${a.pid}: ${a.processes.map(p => `${p.name}${p.own ? '' : '*'}`).join(' ')}`).join('\n');
console.log(`Hunt's list:\n${show()}`);
try {
  const all = mine();
  const desktop = all.filter(p => p.cgroup.includes('/session.slice/') && !(/wayland-wm@|dbus/.test(p.cgroup) && !/^(hunt-wm|dbus-)/.test(p.name)) || /^(gnome-shell|Xwayland|kwin_|plasmashell|gsd-)/.test(p.name));
  const core = desktop.filter(p => /^(gnome-shell|Xwayland|kwin_|plasmashell)/.test(p.name));
  check('the desktop runs, with Xwayland', core.map(p => p.name).join(' '), 'the shell and Xwayland', core.some(p => /gnome-shell|kwin_wayland/.test(p.name)) && core.some(p => p.name === 'Xwayland') && (!kde || core.some(p => p.name === 'plasmashell')));
  const stays = () => core.every(p => alive(p.pid, p.start)), kept = () => run('tmux', '-L', 'real', 'list-sessions', '-F', '#S');
  const listed = desktop.filter(p => list.some(a => a.processes.some(q => q.pid === p.pid && (q.own || a.pid === p.pid))));
  check('desktop processes in the list', listed.map(p => p.name).join(' ') || 'none', 'none', !listed.length);
  const extra = list.filter(a => ![app.id, term.id, byBus.id, web?.id].includes(a.bundleId));
  check('other rows (to look at)', extra.map(a => `${a.name}: ${a.processes.map(p => p.name).join(' ')}`).join('; ') || 'none', 'anything', true);
  // what the compositor or D-Bus started in a unit of the desktop's: closed like any app
  const [wmMain] = all.filter(p => p.exe === wm), child = all.find(p => p.ppid === wmMain?.pid && p.name === 'xterm');
  const childGot = child && await post('home/kill', { pid: child.pid, force: false });
  await sleep(1500);
  check('an app the compositor started', `in ${child?.cgroup.split('/').at(-1)}, ${childGot}, ${child && alive(child.pid, child.start) ? 'runs' : 'gone'}, compositor ${wmMain && alive(wmMain.pid, wmMain.start) ? 'runs' : 'ENDED'}`, 'in its unit, 200, gone, compositor runs', childGot === '200' && child.cgroup === wmMain.cgroup && !alive(child.pid, child.start) && alive(wmMain.pid, wmMain.start));
  const w = web && list.find(a => a.bundleId === web.id), pages = w?.processes.filter(p => web.engine.test(p.name)) ?? [];
  if (web) check('a browser: its engine counts as its own', w ? `${pages.map(p => `${p.name}${p.own ? '' : ' (not own)'}`).join(' ') || 'no engine'}, ${w.memMB} MB` : 'missing', 'all its own', pages.length > 0 && pages.every(p => p.own));
  const viaBus = list.find(a => a.bundleId === byBus.id);
  const where = all.find(p => p.pid === viaBus?.pid)?.cgroup.split('user@')[1];
  const busGot = viaBus && await post('apps/quit', { pid: viaBus.pid, started: viaBus.startedAt });
  check('an app D-Bus started', viaBus ? `in ${where}, ${busGot}, ${exe(viaBus.pid) ? 'runs' : 'gone'}, desktop ${stays() ? 'runs' : 'ENDED'}` : 'missing', '200, gone, desktop runs', busGot === '200' && !exe(viaBus.pid) && stays());
  await until(() => !list.some(a => a.bundleId === byBus.id));
  openApp(); await sleep(5000);
  for (const [what, id] of [['the app', app.id], ['the terminal', term.id]]) for (const how of ['quit', 'forceQuit']) {
    const a = await until(() => list.find(a => a.bundleId === id));
    if (!a) { check(`${what}: listed`, 'missing', 'listed', false); break; }
    const tmux = a.processes.find(p => p.name.startsWith('tmux'));
    const got = await post(`apps/${how}`, { pid: a.pid, started: a.startedAt });
    await until(() => !exe(a.pid) && !read(`/proc/${a.pid}/comm`), 5000);
    await sleep(2000);
    check(`${how} ${what}`, `${got}, ${read(`/proc/${a.pid}/comm`) ? 'runs' : 'gone'}, desktop ${stays() ? 'runs' : 'ENDED'}, tmux ${kept()}, tmux row ${tmux ? (tmux.own ? 'own' : 'not own') : 'none'}`, '200, gone, desktop runs, tmux kept', got === '200' && !read(`/proc/${a.pid}/comm`) && stays() && kept() === 'kept' && !tmux?.own);
    await until(() => !list.some(x => x.pid === a.pid));
    if (how === 'quit') { id === app.id ? openApp() : openTerm('exec sleep 900'); await sleep(5000); }
  }
  console.log(`after:\n${show()}`);
  check('a row for tmux alone', list.find(a => a.processes.some(p => p.name.startsWith('tmux')))?.name ?? 'none', 'none', !list.some(a => a.processes.some(p => p.name.startsWith('tmux'))));
  await sleep(5000);
  check('rows of what was ended', list.filter(a => [app.id, term.id].includes(a.bundleId)).map(a => `${a.name}: ${a.processes.map(p => p.name).join(' ')}`).join('; ') || 'none', 'none', !list.some(a => [app.id, term.id].includes(a.bundleId)));
  // KDE's file helpers run in the shell's unit and start again when needed: no app, but they may be ended
  const helpers = desktop.filter(p => p.name === 'kioworker' && alive(p.pid, p.start));
  if (kde) {
    const got = helpers.length ? await post('home/kill', { pid: helpers[0].pid, force: false }) : 'none runs';
    await sleep(1000);
    check('a file helper in the shell\'s unit, from Home', `${got}, desktop ${stays() ? 'runs' : 'ENDED'}`, '200, desktop runs', got === '200' && stays());
  }
  // the desktop's own, one by one: from Apps and from Home
  for (const p of core.concat(desktop.filter(p => !core.includes(p) && p.name !== 'kioworker'))) {
    if (!alive(p.pid, p.start)) { check(`${p.name} ${p.pid}`, 'ended by itself', 'to look at', true); continue; }
    const got = [];
    for (const how of ['quit', 'forceQuit', 'kill']) got.push(await post(`apps/${how}`, { pid: p.pid }));
    for (const force of [false, true]) got.push(await post('home/kill', { pid: p.pid, force }));
    await sleep(300);
    check(`${p.name} ${p.pid} (${p.cgroup.split('/').at(-1)}, exe ${p.exe ? 'open' : 'closed'}, files ${p.fds})`, `${got.join(', ')}, ${alive(p.pid, p.start) ? 'runs' : 'ENDED'}`, 'refused, runs', got.slice(0, 3).every(g => /^40/.test(g)) && got.slice(3).every(g => g === '400 session') && alive(p.pid, p.start));
  }
  check('the desktop at the end', stays() ? 'runs' : 'ENDED', 'runs', stays());
} finally {
  console.log(['', '|  | What | Got | Wanted |', '| - | - | - | - |', ...rows.splice(0)].join('\n'));
  hunt.kill(); ws.close();
}

// ── the window and the tray icon ──
const windows = () => !kde ? +read('/tmp/hunt-windows') : run('wmctrl', '-l').split('\n').filter(l => /\bHunt$/.test(l)).length;
const tray = () => run('gdbus', 'call', '--session', '--dest', 'org.kde.StatusNotifierWatcher', '--object-path', '/StatusNotifierWatcher', '--method', 'org.freedesktop.DBus.Properties.GetAll', 'org.kde.StatusNotifierWatcher').includes('NotificationItem') ? 'tray' : 'no tray';
const gone = p => p.exitCode !== null || p.signalCode !== null;
const state = p => `${windows()} window, ${gone(p) ? 'ended' : 'runs'}`;
const say = (what, got, want) => check(what, got, want, got === want);
let h, k = 0;
const open = async () => {
  h = spawn(bin, [], { env: { ...env, GDK_BACKEND: kde ? 'x11' : 'wayland', HUNT_DATA: mkdtempSync(join(tmpdir(), 'ht-')), HUNT_PORT: String(4640 + k++) } }); // X11 on Plasma, so that wmctrl can close it
  let out = ''; for (const s of [h.stdout, h.stderr]) s.on('data', d => { out += d; process.stderr.write(d); });
  if (!await until(() => out.includes('the page is connected') && windows(), 60000)) throw new Error('the window never opened');
  await sleep(4000);
};
const close = async () => { const before = windows(); if (kde) run('wmctrl', '-c', 'Hunt'); else writeFileSync('/tmp/hunt-close', ''); await until(() => gone(h) || !windows(), 10000); await sleep(4000); return `${before} then ${state(h)}`; };
const back = async () => { await until(windows, 40000); return state(h); };
try {
  if (kde) {
    // the list of icons belongs to kded, which goes on saying there is a tray when the panel has ended
    run('systemctl', '--user', 'start', 'plasma-kded6.service'); run('gdbus', 'call', '--session', '--dest', 'org.kde.kded6', '--object-path', '/kded', '--method', 'org.kde.kded6.loadModule', 'statusnotifierwatcher');
    await sleep(2000); run('systemctl', '--user', 'restart', 'plasma-plasmashell.service'); await sleep(8000);
    await open(); say('Plasma: closed', await close(), '1 then 0 window, runs');
    run('systemctl', '--user', 'stop', 'plasma-plasmashell.service');
    say('its panel ends', await back(), '1 window, runs');
  } else {
    await open(); say('GNOME without the icons extension: closed', await close(), '1 then 0 window, ended');
    const ext = 'ubuntu-appindicators@ubuntu.com';
    run('gnome-extensions', 'enable', ext); await sleep(5000);
    await open(); say('GNOME with it: closed', await close(), '1 then 0 window, runs');
    // blank with the automatic lock off, as the idle timer does it: the extension is gone until someone is back
    const blank = (m, ...a) => run('gdbus', 'call', '--session', '--dest', 'org.gnome.Shell.ScreenShield', '--object-path', '/org/gnome/ScreenSaver', '--method', `org.gnome.ScreenSaver.${m}`, ...a);
    const most = async s => { let n = 0; for (; s; s--) { await sleep(1000); n = Math.max(n, windows()); } return n; };
    await sleep(6000); blank('SetActive', 'true'); await sleep(3000);
    say('the screen goes blank', `${blank('GetActive')} ${tray()}`, '(true,) no tray');
    say('blank for 35 s', `${await most(35)} window, ${gone(h) ? 'ended' : 'runs'}`, '0 window, runs');
    blank('SetActive', 'false');
    say('awake for 25 s', `${await most(25)} window, ${blank('GetActive')} ${tray()}`, '0 window, (false,) tray');
    run('gnome-extensions', 'disable', ext);
    say('the extension is turned off', await back(), '1 window, runs');
  }
  say('closed without a tray', await close(), '1 then 0 window, ended');
} finally {
  console.log(['', '|  | What | Got | Wanted |', '| - | - | - | - |', ...rows].join('\n'));
  if (h && !gone(h)) h.kill('SIGKILL');
  X.kill();
}
setTimeout(() => process.exit(), 1000);
