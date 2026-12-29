// Linux and Windows: start `hunt serve` once and compare what it says with the system's own tools.
//   node scripts/cross-platform/check.mjs <hunt binary> [folder for screenshots]
// It starts a server of its own to look for, and stops only that. Prints a table; exits 1 on a miss.
import { spawn, execFileSync } from 'node:child_process';
import { appendFileSync, mkdirSync, mkdtempSync, openSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { openPage } from './browser.mjs';
import { apps } from './apps.mjs';
import { next } from './hunt.mjs';
import { jobs } from './jobs.mjs';
import { sessions } from './sessions.mjs';
import { storage } from './storage.mjs';
import * as windows from './windows.mjs';

const win = process.platform === 'win32';
if (!win && process.platform !== 'linux') throw new Error('For Linux and Windows');
const [bin, shots = 'shots'] = process.argv.slice(2).map(p => resolve(p));
const PORT = 4603, OURS = 45871, TITLED = 45872;
const sleep = ms => new Promise(r => setTimeout(r, ms));
const sh = c => (win ? execFileSync('powershell', ['-NoProfile', '-Command', c]) : execFileSync('sh', ['-c', c], { env: { ...process.env, LC_ALL: 'C' } })).toString().trim();
const num = c => { const s = sh(c), n = parseFloat(s); if (Number.isNaN(n)) throw new Error(`${c}: ${s}`); return n; };

const rows = [];
const check = (what, hunt, theirs, tool, ok) => { rows.push([ok ? 'ok' : 'MISS', what, hunt, theirs, tool]); next(`${ok ? 'ok' : 'MISS'}: ${what}`); if (!ok) process.exitCode = 1; };
const socket = headers => new Promise(r => { const w = new WebSocket(`ws://127.0.0.1:${PORT}/`, { headers }); w.onopen = () => { w.close(); r('open'); }; w.onerror = () => r('refused'); });
const near = (what, hunt, theirs, tool, slack) => check(what, hunt == null ? 'nothing' : hunt.toFixed(1), theirs.toFixed(1), tool, hunt != null && Math.abs(hunt - theirs) <= slack);

// a project server that holds 120 MB and keeps about 60% of one core busy (Windows' paths are long names here)
const project = realpathSync.native(mkdtempSync(join(win ? homedir() : tmpdir(), 'hunt-check-')));
const data = mkdtempSync(join(tmpdir(), 'hunt-data-'));
writeFileSync(join(project, 'package.json'), '{}');
writeFileSync(join(project, 'server.js'), `const b = Buffer.alloc(120e6, 1);
setInterval(() => { const t = Date.now() + 60; while (Date.now() < t); }, 100);
require('http').createServer((q, r) => r.end('hi' + b[5])).listen(${OURS}, '127.0.0.1', () => console.log('a line for the log'));`);
const log = openSync(join(project, 'out.log'), 'w');
const child = spawn(process.execPath, ['server.js'], { cwd: project, stdio: ['ignore', log, log] });
let exited = false;
child.on('exit', () => { exited = true; });
const pid = child.pid;
// what `ng serve` and webpack do: on Linux the title replaces the process's name
const titled = spawn(process.execPath, ['-e', `process.title = 'ng serve'; require('http').createServer((q, r) => r.end()).listen(${TITLED}, '127.0.0.1')`], { cwd: project, stdio: 'ignore' });
await sleep(1500);
if (win) { next('a tmux session in WSL'); windows.prepare(); }

next('start Hunt');
// apps it opens again need a screen, as Hunt has on a desktop: the one apps.mjs starts
const hunt = spawn(bin, ['serve'], { env: { ...process.env, ...(!win && { DISPLAY: ':97' }), HUNT_DATA: data, HUNT_PORT: String(PORT), HUNT_RES: dirname(bin) } });
hunt.stderr.on('data', d => process.stderr.write(d));
const link = await new Promise((ok, no) => {
  let s = '';
  hunt.stdout.on('data', d => { s += d; const m = s.match(/http:\S+__auth\/\S+/); if (m) ok(m[0]); });
  hunt.on('exit', c => no(new Error(`hunt serve ended with ${c}: ${s}`)));
  setTimeout(() => no(new Error('hunt serve said nothing in 30 s')), 30000).unref();
});

try {
  const base = `http://127.0.0.1:${PORT}`;
  const cookie = (await fetch(link, { redirect: 'manual' })).headers.getSetCookie().map(c => c.split(';')[0]).join('; ');
  const headers = { cookie, origin: base, 'content-type': 'application/json' };
  const api = async (path, body) => { const r = await fetch(base + path, { headers, ...(body && { method: 'POST', body: JSON.stringify(body) }) }); if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`); return r.json(); };
  next('the API and its key');
  const ping = JSON.stringify(await api('/api/ping'));
  check('answers', ping, '{"ok":true}', 'expected', ping === '{"ok":true}');
  // nothing on the API or the socket answers without the key, or with a wrong one (ping, which only says Hunt runs, is open)
  const wrong = cookie.replace(/=.*/, `=${'0'.repeat(64)}`);
  for (const [who, h] of [['no key', { origin: base }], ['a wrong key', { origin: base, cookie: wrong }]]) {
    const got = [];
    for (const [method, path] of [['GET', '/api/ports'], ['GET', '/api/settings'], ['PUT', '/api/settings'], ['POST', '/api/sources/home/top'], ['POST', `/api/kill/${pid}`]]) got.push((await fetch(base + path, { method, headers: h, ...(method !== 'GET' && { body: '{}' }) })).status);
    check(`API with ${who}`, got.join(' '), '401 each', 'expected', got.every(s => s === 401));
    check(`WebSocket with ${who}`, await socket(h), 'refused', 'expected', await socket(h) === 'refused');
  }
  check('WebSocket with the key', await socket(headers), 'open', 'expected', await socket(headers) === 'open');

  // a page on the socket is what makes Hunt scan
  next('wait for the first scan');
  const home = [], source = {};
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}/`, { headers });
  ws.onmessage = e => { const m = JSON.parse(e.data); if (m.type === 'source') source[m.id] = m.data; if (m.type === 'source' && m.id === 'home') home.push(m.data.vitals); };
  let row;
  for (let i = 0; i < 40 && !row; i++) { await sleep(500); row = (await api('/api/ports')).ports.find(p => p.port === OURS); }
  if (!row) throw new Error(`Hunt never listed port ${OURS}`);
  await sleep(3000);

  // ports
  next('ports');
  const renamed = (await api('/api/ports')).ports.find(p => p.port === TITLED);
  check('a Node server that renamed itself', renamed ? `${renamed.runtime}, ${renamed.pid}` : 'not listed', `node, ${titled.pid}`, 'how it was started', renamed?.runtime === 'node' && renamed.pid === String(titled.pid));
  const listed = win ? num(`(Get-NetTCPConnection -State Listen -LocalPort ${OURS}).OwningProcess`) : num(`ss -Hltnp 'sport = :${OURS}' | sed 's/.*pid=//;s/,.*//'`);
  check(`port ${OURS}: process`, row.pid, String(listed), win ? 'Get-NetTCPConnection' : 'ss', row.pid === String(listed) && listed === pid);
  check('its folder', row.scriptPath === project.replaceAll('\\', '/') ? 'right' : row.scriptPath, 'right', 'where it was started', row.scriptPath === project.replaceAll('\\', '/'));
  check('its runtime', `${row.runtime}, only this computer: ${row.localOnly}`, 'node, only this computer: true', 'how it was started', row.runtime === 'node' && row.localOnly === true);
  const mine = (await api('/api/ports')).ports.map(p => `${p.pid}:${p.port}`);
  const theirs = new Set((win ? sh(`Get-NetTCPConnection -State Listen | ForEach-Object { "$($_.OwningProcess):$($_.LocalPort)" }`)
    : sh(`ss -Hltnp | awk '{n=split($4,a,":"); while (match($0,/pid=[0-9]+/)) {print substr($0,RSTART+4,RLENGTH-4)":"a[n]; $0=substr($0,RSTART+RLENGTH)}}'`)).split(/\s+/));
  check('every port listed is open', `${mine.length} listed`, `${mine.filter(m => theirs.has(m)).length} found`, win ? 'Get-NetTCPConnection' : 'ss', mine.every(m => theirs.has(m)));

  next('CPU');
  // CPU over the same seconds: the process, and the whole computer
  const cpuTime = () => win ? num(`(Get-Process -Id ${pid}).TotalProcessorTime.TotalMilliseconds`) : num(`awk '{print ($14+$15)*10}' /proc/${pid}/stat`);
  home.length = 0;
  const samples = [];
  const whole = new Promise((ok, no) => {
    const c = win ? spawn('typeperf', ['\\Processor(_Total)\\% Processor Time', '-sc', '15']) : spawn('vmstat', ['15', '2']);
    let s = '';
    c.stdout.on('data', d => { s += d; });
    c.on('error', no);
    c.on('exit', () => {
      if (!win) { const f = s.trim().split('\n').at(-1).trim().split(/\s+/); return ok(100 - f[14] - f[15]); }
      const v = [...s.matchAll(/^"[^"]*\d:\d[^"]*","([\d.]+)"/gm)].map(m => +m[1]);
      ok(v.reduce((a, b) => a + b, 0) / v.length);
    });
  });
  const t0 = Date.now(), c0 = cpuTime(), t1 = Date.now();
  for (let i = 0; i < 6; i++) { await sleep(2000); samples.push((await api('/api/sources/home/top', { by: 'cpu' })).groups.find(g => g.pid == pid)?.cpu ?? 0); }
  const t2 = Date.now(), c1 = cpuTime(), t3 = Date.now();
  const mean = a => a.reduce((x, y) => x + y, 0) / a.length;
  near('its CPU, % of one core', mean(samples), (c1 - c0) / ((t2 + t3) / 2 - (t0 + t1) / 2) * 100, win ? 'Get-Process, before and after' : '/proc/pid/stat, before and after', 12);
  const wholeCpu = await whole;
  near('whole computer CPU, %', home.length ? mean(home.map(v => v.machine.cpu).filter(v => v != null)) : null, wholeCpu, win ? 'typeperf' : 'vmstat', 12);

  // memory
  next('memory');
  const top = (await api('/api/sources/home/top', { by: 'mem' })).groups.find(g => g.pid == pid);
  const mem = win ? num(`(Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter 'IDProcess=${pid}').WorkingSetPrivate / 1MB`) : num(`awk '/^Anonymous:/{print $2/1024}' /proc/${pid}/smaps_rollup`);
  near('its memory, MB', top?.mem, mem, win ? 'WorkingSetPrivate counter' : 'smaps_rollup Anonymous', Math.max(8, mem * 0.08));
  // memory freed since Hunt's last look isn't Hunt's mistake: compare with one made just now
  home.length = 0;
  for (let i = 0; i < 80 && !home.length; i++) await sleep(250);
  const used = win ? num('$o = Get-CimInstance Win32_OperatingSystem; ($o.TotalVisibleMemorySize - $o.FreePhysicalMemory) / 1024') : num(`free -b | awk '/^Mem:/{print ($2-$7)/1048576}'`);
  near('whole computer memory, MB', home.at(-1)?.machine.mem, used, win ? 'Win32_OperatingSystem' : 'free', Math.max(150, used * 0.06));

  if (!win) { const l = await api(`/api/logs/${pid}`); check('its log', l.logs[0]?.text.trim() ?? 'nothing', 'a line for the log', 'what it wrote', l.logs[0]?.text.includes('a line for the log') ?? false); }

  // what isn't ready must refuse, and never look like it found nothing
  const no = await fetch(`${base}/api/sources/servers/scan`, { method: 'POST', headers, body: '{}' });
  check('a tab that isn’t ready', String(no.status), '404', 'expected', no.status === 404);

  if (win) { next('storage'); await windows.storage({ source, check, api, bin }); }
  mkdirSync(shots, { recursive: true });
  next('the page');
  const page = await openPage(link, shots);
  const seen = await page.tour();
  const TABS = 'home servers sessions containers apps coding machines storage jobs';
  check('tabs in the page', seen.tabs.join(' '), TABS, 'expected', seen.tabs.join(' ') === TABS);
  if (win) check('the session on its tab', seen.text.sessions.includes('hunt one') ? 'listed' : seen.text.sessions, 'listed', 'expected', seen.text.sessions.includes('hunt one'));
  if (win) check('the map on its tab', ['Windows', 'Users', 'Program Files'].filter(n => seen.text.storage.includes(n)).join(', ') || seen.text.storage, 'Windows, Users, Program Files', 'expected', ['Windows', 'Users', 'Program Files'].every(n => seen.text.storage.includes(n)));
  check('script errors in the page', seen.errors.join(' | ') || 'none', 'none', 'expected', !seen.errors.length);
  check('our server on the page', seen.ports.some(p => p.includes(String(OURS))) ? 'listed' : 'missing', 'listed', 'expected', seen.ports.some(p => p.includes(String(OURS))));
  check('arrow keys in a row menu and Settings', seen.arrows ? 'move' : 'stuck', 'move', 'expected', seen.arrows);
  if (!win) next('sessions');
  if (!win) await sessions({ api, check, project, url: `ws://127.0.0.1:${PORT}/`, headers, page });
  if (win) {
    next('apps'); await windows.apps({ source, check, base, headers, data });
    next('jobs'); await windows.jobs({ source, check, base, headers, data, page });
    next('sessions'); await windows.sessions({ ws, source, check, base, headers, page });
  }
  if (!win) next('jobs');
  if (!win) await jobs({ api, check, data, url: `ws://127.0.0.1:${PORT}/`, headers, page });
  if (!win) next('apps');
  if (!win) await apps({ api, check, project, url: `ws://127.0.0.1:${PORT}/`, base, headers, page });
  if (!win) { next('storage'); await storage({ api, check, project, url: `ws://127.0.0.1:${PORT}/`, headers, page }); }
  await page.close();
  if (win) { next('storage cleaning'); await windows.cleaning({ bin, check, shots }); }

  next('stop');
  // stop: only the process that was picked
  const stale = await fetch(`${base}/api/kill/${pid}?started=1000`, { method: 'POST', headers });
  check('stop with another start time', `${stale.status}, running: ${!exited}`, 'refused, running: true', 'expected', !stale.ok && !exited);
  await api(`/api/kill/${pid}?started=${row.startedAt}`, {});
  for (let i = 0; i < 20 && !exited; i++) await sleep(250);
  check('stop', exited ? 'stopped' : 'still running', 'stopped', 'its own exit', exited);
  ws.close();
} finally {
  next('clean up');
  child.kill();
  titled.kill();
  hunt.removeAllListeners('exit');
  const gone = new Promise(r => hunt.on('exit', r));
  hunt.kill();
  await gone;
  await sleep(500);
  for (const d of [project, data]) rmSync(d, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
  const table = [['', 'What', 'Hunt', 'Reference', 'From'], ['-', '-', '-', '-', '-'], ...rows].map(r => `| ${r.join(' | ')} |`).join('\n');
  console.log(table);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `### Hunt on ${process.platform}\n\n${table}\n`);
}
process.exit();
