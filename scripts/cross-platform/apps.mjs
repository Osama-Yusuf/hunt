// Linux: the Apps tab against /proc, dpkg and the icon theme, with Chrome opened as a menu opens it and a small app of our own.
// Opens and ends programs, so it only runs on GitHub's machines.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, readlinkSync, rmSync, writeFileSync } from 'node:fs';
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
  const menu = join(homedir(), '.local/share/applications'), file = join(menu, 'hunt-check.desktop'), bin = join(project, 'hunt check app');
  const screen = spawn('Xvfb', [DISPLAY, '-screen', '0', '1024x768x24'], { stdio: 'ignore' });
  try {
    await sleep(1000);
    // an app of our own: a helper, and a shell in a terminal as an editor or terminal window has
    mkdirSync(menu, { recursive: true });
    writeFileSync(bin, "#!/bin/sh\nsleep 301 &\nscript -qc 'sleep 302; true' /dev/null </dev/null >/dev/null 2>&1 &\nwait\n", { mode: 0o755 });
    writeFileSync(file, `[Desktop Entry]\nType=Application\nName=Hunt check\nIcon=${join(project, 'icon.svg')}\nExec="${bin}" %u\n`);
    writeFileSync(join(project, 'icon.svg'), '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1" fill="red"/></svg>');
    open(file);
    let a = await row('Hunt check', x => x.processes.length >= 5);
    const inPty = a ? tree(a.pid).filter(p => read(`/proc/${p}/stat`).split(') ').at(-1).split(' ')[4] !== '0') : [];
    const kids = a ? tree(a.pid) : [];
    check('an app with a terminal in it: its processes', a?.processes.map(p => p.pid).sort().join(' ') ?? 'missing', kids.slice().sort().join(' '), '/proc', !!a && a.processes.map(p => p.pid).sort().join() === kids.slice().sort().join());
    check('those of its own', a ? own(a) : 'missing', kids.filter(p => !inPty.includes(p)).sort().join(' '), 'which have a terminal', !!a && inPty.length > 0 && own(a) === kids.filter(p => !inPty.includes(p)).sort().join(' '));
    check('kind, version, id', a && `${a.kind}, ${a.version}, ${a.bundleId}`, 'app, null, hunt-check', 'its .desktop file', !!a && a.kind === 'app' && a.version === null && a.bundleId === 'hunt-check' && a.hasIcon);
    const helper = a.processes.find(p => read(`/proc/${p.pid}/cmdline`).startsWith('sleep\x00301'));
    check('stop with another start time', await no('kill', { pid: helper.pid, started: 1 }), '404', 'expected', await no('kill', { pid: helper.pid, started: 1 }) === '404' && exe(helper.pid) !== '');
    await act('kill', { pid: helper.pid, started: helper.startedAt });
    check('stop one of its processes', await until(() => !exe(helper.pid)) && exe(a.pid) ? 'only that one' : 'no', 'only that one', '/proc', !exe(helper.pid) && !!exe(a.pid));
    await act('forceQuit', { pid: a.pid, started: a.startedAt });
    check('force quit', await until(() => !kids.some(exe)) ? 'all gone' : 'still there', 'all gone', '/proc', !kids.some(exe));
    check('and it leaves the list', await until(() => !rows.some(x => x.name === 'Hunt check')) ? 'left' : 'still listed', 'left', 'expected', !rows.some(x => x.name === 'Hunt check'));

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
    check('Chrome: its processes', listed ?? 'missing', theirs, '/proc', !!a && listed === theirs && own(a).split(' ').length === a.processes.length);
    const version = run('google-chrome', '--version').match(/[\d.]+/)?.[0];
    check('its version', a?.version ?? 'unknown', version, 'google-chrome --version', a?.version === version);
    const mb = a.processes.reduce((n, p) => n + +(read(`/proc/${p.pid}/smaps_rollup`).match(/^Anonymous:\s+(\d+)/m)?.[1] ?? 0) / 1024, 0);
    check('its memory, MB', String(a.memMB), mb.toFixed(1), 'smaps_rollup Anonymous, all of them', Math.abs(a.memMB - mb) < Math.max(30, mb * 0.15));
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
    await act('quit', { pid: again.pid, started: again.startedAt });
    check('quit', await until(() => !exe(again.pid)) ? 'gone' : 'still there', 'gone', '/proc', !exe(again.pid));
    const { errors } = page;
    check('script errors in the Apps tab', errors.join(' | ') || 'none', 'none', 'expected', !errors.length);
  } finally {
    ws.close();
    if (existsSync(file)) rmSync(file);
    screen.kill();
  }
}
