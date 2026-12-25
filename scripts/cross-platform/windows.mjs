// What check.mjs checks on Windows only. The CI job sets up a WSL distribution named hunt-test with tmux in it.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';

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

const ps = cmd => execFileSync('powershell', ['-NoProfile', '-Command', `$ErrorActionPreference = 'Stop'; ${cmd}`], { maxBuffer: 1 << 26 }).toString().trim();

/** Scheduled tasks. Everything changed here is a task this made. */
export async function jobs({ source, check, base, headers, data }) {
  const all = () => source.jobs?.jobs ?? [];
  const find = path => all().find(j => j.path === path);
  const act = async (action, body) => { const r = await fetch(`${base}/api/sources/jobs/${action}`, { method: 'POST', headers, body: JSON.stringify(body) }); return { status: r.status, ...await r.json() }; };
  const same = (what, hunt, theirs, tool) => check(what, String(hunt), String(theirs), tool, String(hunt) === String(theirs));
  const task = (path, get) => { const i = path.lastIndexOf('\\') + 1; return ps(`$t = Get-ScheduledTask -TaskPath '${path.slice(0, i)}' -TaskName '${path.slice(i)}'; $i = $t | Get-ScheduledTaskInfo; ${get}`).replaceAll('\r', ''); };

  // someone's own task, with a condition and a description that an edit must leave alone
  ps(`$s = New-ScheduledTaskSettingsSet -WakeToRun; $g = New-ScheduledTaskTrigger -Weekly -DaysOfWeek Monday,Friday -At 07:15; $g.StartBoundary = '2026-01-05T07:15:00'
    Register-ScheduledTask -TaskName 'hunt check' -Description 'kept' -Settings $s -Action (New-ScheduledTaskAction -Execute 'cmd.exe' -Argument '/c exit 0') -Trigger $g | Out-Null
    Register-ScheduledTask -TaskName 'hunt check system' -User SYSTEM -Action (New-ScheduledTaskAction -Execute 'cmd.exe') | Out-Null`);
  await fetch(`${base}/api/settings`, { method: 'PUT', headers, body: JSON.stringify({ hiddenTabs: [] }) });
  await until(() => find('\\hunt check'), 90000);

  const theirs = JSON.parse(ps(`ConvertTo-Json -Compress @(Get-ScheduledTask | ForEach-Object { $i = $_ | Get-ScheduledTaskInfo; $again = $_ | Get-ScheduledTaskInfo; @{ p = $_.TaskPath + $_.TaskName; on = [string]$_.State -ne 'Disabled'; r = $i.LastTaskResult; n = "$(if ($i.NextRunTime) { $i.NextRunTime.ToString('s') })"; any = $i.NextRunTime -ne $again.NextRunTime -or [bool]($_.Triggers | Where-Object { $_.RandomDelay }) -or [bool]$_.Settings.MaintenanceSettings } })`));
  const missing = theirs.filter(t => !find(t.p)).length, extra = all().filter(j => !theirs.some(t => t.p === j.path)).length;
  check('scheduled tasks', `${all().length} listed`, `${theirs.length}, ${missing} missing, ${extra} extra`, 'Get-ScheduledTask', missing + extra === 0);
  // Windows' own tasks run and move on while this reads them one by one
  const off = (what, bad) => { const n = theirs.filter(t => find(t.p) && bad(find(t.p), t)); check(what, `${theirs.length - n.length} agree`, `${theirs.length}, 4 may have moved on`, 'Get-ScheduledTaskInfo', n.length <= 4); if (n.length) console.log(what, n.map(t => [t, find(t.p).lastExit, find(t.p).nextRun, find(t.p).loaded])); };
  off('on or off', (j, t) => j.loaded !== t.on);
  off('last result', (j, t) => j.lastExit != null && j.lastExit !== t.r);
  // Windows picks a new moment each time it's asked about a task with a random delay
  off('next run', (j, t) => !t.any && (j.nextRun ?? '').slice(0, 16) !== (t.on && t.n || '').slice(0, 16));
  const mine = find('\\hunt check');
  same('a weekly task', JSON.stringify([mine.schedule, mine.program, mine.scope, mine.app]), JSON.stringify([{ calendar: [1, 5].map(Weekday => ({ Weekday, Hour: 7, Minute: 15 })) }, 'cmd.exe /c exit 0', 'user', true]), 'as it was made');

  // a new one
  const PATH = '\\Hunt\\check-job', made = { scheduler: 'task', label: 'check-job', command: 'cmd /c "echo a b & exit 3"', schedule: { StartCalendarInterval: [1, 2, 3, 4, 5].map(Weekday => ({ Weekday, Hour: 9, Minute: 30 })) }, advanced: { cwd: '~/', timeout: 60 } };
  same('new job', JSON.stringify(await act('create', made)), '{"status":200,"ok":true}', 'expected');
  same('as Windows has it', task(PATH, `$a = $t.Actions[0]; $g = $t.Triggers[0]; ($a.Execute.ToLower(), $a.Arguments, $a.WorkingDirectory.ToLower().TrimEnd('\\'), $g.DaysOfWeek, $g.StartBoundary.Substring(11), $t.Settings.ExecutionTimeLimit, $t.Principal.LogonType, $t.Principal.RunLevel, $i.LastTaskResult) -join '|'`),
    [`${process.env.SystemRoot}\\system32\\cmd.exe`.toLowerCase(), '/c "echo a b & exit 3"', process.env.USERPROFILE.toLowerCase(), 62, '09:30:00', 'PT1M', 'Interactive', 'Limited', 267011].join('|'), 'Get-ScheduledTask');
  await until(() => find(PATH));
  same('not run yet', `${find(PATH)?.lastExit} ${find(PATH)?.lastRun}`, 'null null', 'expected');
  same('the same label again', (await act('create', made)).status, 400, 'expected');
  same('run now', (await act('run', { id: PATH })).status, 200, 'expected');
  let end;
  await until(() => (end = task(PATH, '$i.LastTaskResult')) === '3', 40000);
  for (let i = 0; i < 5 && find(PATH)?.lastExit !== 3; i++) { await act('name', { label: 'x' }); await act('toggle', { id: PATH, enable: true }); await sleep(1500); }
  same('how it ended', find(PATH)?.lastExit, end, 'Get-ScheduledTaskInfo');

  // every three hours counts from midnight, which has passed: saving it must not start it
  same('every 3 hours', (await act('create', { scheduler: 'task', label: 'check-hours', command: 'cmd /c exit 0', schedule: { StartCalendarInterval: Array.from({ length: 8 }, (_, i) => ({ Hour: i * 3, Minute: 5 })) } })).status, 200, 'expected');
  await sleep(8000);
  same('it waits for its time', task('\\Hunt\\check-hours', '$i.LastTaskResult'), 267011, 'has not run yet');
  await until(() => find('\\Hunt\\check-hours')?.nextRun);
  const next = new Date(); next.setSeconds(0, 0); next.setMinutes(next.getMinutes() + 1); while (next.getHours() % 3 || next.getMinutes() !== 5) next.setMinutes(next.getMinutes() + 1);
  same('its next run', new Date(find('\\Hunt\\check-hours')?.nextRun).toISOString(), next.toISOString(), 'worked out here');

  // edits keep what they don't touch, and the ten versions before them
  for (let i = 0; i < 12; i++) { const r = await act('save', { id: '\\hunt check', schedule: { StartCalendarInterval: { Hour: 6, Minute: i } }, ...(i === 11 && { command: 'cmd.exe /c exit 1' }) }); if (r.status !== 200) check('edit', JSON.stringify(r), '200', 'expected', false); }
  same('edited', task('\\hunt check', `($t.Triggers[0].StartBoundary.Substring(11), $t.Triggers.Count, $t.Actions[0].Arguments, $t.Description, $t.Settings.WakeToRun) -join '|'`), '06:11:00|1|/c exit 1|kept|True', 'Get-ScheduledTask');
  const backups = readdirSync(join(data, 'jobs-backup')).filter(f => f.startsWith('task.hunt_check.')).sort();
  same('versions kept', backups.length, 10, 'expected');
  ps(`Register-ScheduledTask -TaskName 'hunt check back' -Xml (Get-Content -Raw '${join(data, 'jobs-backup', backups[0])}') | Out-Null`);
  same('one of them put back', task('\\hunt check back', `($t.Triggers[0].StartBoundary.Substring(11), $t.Description) -join '|'`), '06:01:00|kept', 'Register-ScheduledTask -Xml');

  // what isn't yours stays as it is
  const windows = theirs.find(t => t.p.startsWith('\\Microsoft\\') && t.on).p;
  for (const id of ['\\hunt check system', windows]) for (const [a, more] of [['save', { command: 'cmd.exe' }], ['toggle', { enable: false }], ['run', {}], ['delete', {}], ['bulk', { op: 'delete', ids: [PATH, id] }]]) {
    const r = await act(a, { id, ...more });
    if (r.status !== 403) check(`${a} on ${id}`, JSON.stringify(r), '403', 'expected', false);
  }
  same('the system’s tasks', `${task('\\hunt check system', '$t.State')} ${task(windows, "[string]$t.State -ne 'Disabled'")} ${task(PATH, '$t.State')}`, 'Ready True Ready', 'untouched, Get-ScheduledTask');
  same('one that isn’t listed', (await act('delete', { id: '\\nope' })).status, 404, 'expected');

  same('turn off two', JSON.stringify(await act('bulk', { op: 'disable', ids: [PATH, '\\hunt check'] })), '{"status":200,"ok":true,"done":2,"failed":[]}', 'expected');
  same('both are off', `${task(PATH, '$t.State')} ${task('\\hunt check', '$t.State')}`, 'Disabled Disabled', 'Get-ScheduledTask');
  await act('toggle', { id: PATH, enable: true });
  same('on again', task(PATH, '$t.State'), 'Ready', 'Get-ScheduledTask');
  same('delete', JSON.stringify(await act('bulk', { op: 'delete', ids: [PATH, '\\Hunt\\check-hours', '\\hunt check'] })), '{"status":200,"ok":true,"done":3,"failed":[]}', 'expected');
  same('what is left', ps(`(Get-ScheduledTask | Where-Object { $_.TaskPath -eq '\\Hunt\\' -or $_.TaskName -like 'hunt check*' } | ForEach-Object TaskName | Sort-Object) -join ','`), 'hunt check back,hunt check system', 'Get-ScheduledTask');
  ps(`'hunt check back', 'hunt check system' | ForEach-Object { Unregister-ScheduledTask -TaskName $_ -Confirm:$false }`);
}

/** Windows of this check's own: one that closes, one that refuses to, one with a question open, and a folder */
export async function apps({ source, check, base, headers, data }) {
  const all = () => source.apps?.apps ?? [];
  const app = pid => all().find(a => a.pid === String(pid));
  const act = async (action, body) => { const r = await fetch(`${base}/api/sources/apps/${action}`, { method: 'POST', headers, body: JSON.stringify(body) }); return { status: r.status, ...await r.json().catch(() => ({})) }; };
  const same = (what, hunt, theirs, tool = 'expected') => check(what, String(hunt), String(theirs), tool, String(hunt) === String(theirs));
  const alive = pid => { try { process.kill(pid, 0); return true; } catch { return false; } };
  const read = f => { try { return readFileSync(join(data, f), 'utf8').trim(); } catch { return ''; } };
  const form = (title, more) => spawn('powershell', ['-NoProfile', '-Command', `Add-Type -AssemblyName System.Windows.Forms; $f = New-Object Windows.Forms.Form; $f.Text = '${title}'; ${more}; [Windows.Forms.Application]::Run($f)`], { stdio: 'ignore' });
  const polite = form('hunt polite', `$b = [byte[]]::new(100MB); for ($i = 0; $i -lt $b.Length; $i += 4096) { $b[$i] = 1 }; $f.add_FormClosing({ Set-Content '${join(data, 'closed')}' $_.CloseReason })`);
  const stubborn = form('hunt stubborn', `$p = Start-Process ping '-n 300 127.0.0.1' -NoNewWindow -PassThru; Set-Content '${join(data, 'ping')}' $p.Id; $f.add_FormClosing({ $_.Cancel = $true })`);
  const asking = form('hunt asking', `$f.add_Shown({ [void][Windows.Forms.MessageBox]::Show($f, 'Save?', 'hunt question') })`);
  ps(`(New-Object -ComObject Shell.Application).Open('${data}')`);
  await until(() => [polite, stubborn, asking].every(p => app(p.pid)) && all().some(a => /\/explorer\.exe$/i.test(a.path)), 60000);
  await sleep(6000);

  const theirs = JSON.parse(ps(`ConvertTo-Json -Compress @(Get-Process | Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle } | ForEach-Object { @{ pid = "$($_.Id)"; title = $_.MainWindowTitle; name = $_.MainModule.FileVersionInfo.FileDescription; version = $_.MainModule.FileVersionInfo.ProductVersion } })`));
  console.log('windows:', theirs, all().map(a => [a.pid, a.name, a.path, a.processes.length]));
  const pids = a => a.map(x => x.pid).sort().join(' ');
  // Explorer's folder windows aren't its main window: the shell lists those
  const folders = ps(`@((New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.FullName }).Count`) > 0 ? [{ pid: ps('(Get-Process explorer | Select-Object -First 1).Id') }] : [];
  same('programs with a window', pids(all()), pids([...theirs.filter(t => t.pid !== folders[0]?.pid), ...folders]), 'Get-Process and Shell.Application');
  const mine = app(polite.pid), t = theirs.find(x => x.pid === String(polite.pid));
  same('its name and version', `${mine?.name} ${mine?.version}`, `${t?.name} ${t?.version}`, 'FileVersionInfo');
  const mem = +ps(`(Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter 'IDProcess=${polite.pid}').WorkingSetPrivate / 1MB`);
  check('an app’s memory, MB', mine?.memMB, mem.toFixed(1), 'WorkingSetPrivate counter', Math.abs(mine?.memMB - mem) < 10 && mem > 100);
  const icon = await fetch(`${base}/api/app-icon/${polite.pid}`, { headers }), bytes = Buffer.from(await icon.arrayBuffer());
  writeFileSync(join(data, '..', 'hunt-icon.png'), bytes);
  same('its icon', ps(`Add-Type -AssemblyName System.Drawing; $i = [Drawing.Image]::FromFile('${join(data, '..', 'hunt-icon.png')}'); "$($i.Width)x$($i.Height)"`), '64x64', 'System.Drawing');
  const ping = +read('ping');
  same('what an app started', app(stubborn.pid)?.processes.map(p => `${p.pid} ${p.own}`).join(), `${stubborn.pid} true,${ping} false`, 'how it was started');

  const quit = p => act('quit', { pid: String(p.pid), started: app(p.pid)?.startedAt });
  same('quit with another start time', (await act('quit', { pid: String(polite.pid), started: 1000 })).status !== 200 && alive(polite.pid), true);
  same('quit', `${(await quit(polite)).status} ${await until(() => read('closed'))} ${await until(() => !alive(polite.pid))}`, '200 TaskManagerClosing true', 'how WinForms names a WM_CLOSE from another program');
  const no = await quit(stubborn);
  same('quit one that stays open', `${no.status} ${alive(stubborn.pid)}`, '409 true');
  const busy = await quit(asking);
  same('quit one that is asking', `${busy.status} ${/asking/.test(busy.error)} ${alive(asking.pid)}`, '409 true true');
  same('force quit', `${(await act('forceQuit', { pid: String(stubborn.pid), started: app(stubborn.pid)?.startedAt })).status} ${await until(() => !alive(stubborn.pid))} ${alive(ping)}`, '200 true true', 'gone, and what it started runs on');
  same('end a process', `${(await act('kill', { pid: String(asking.pid), started: app(asking.pid)?.startedAt })).status} ${await until(() => !alive(asking.pid))}`, '200 true');
  process.kill(ping);

  const shell = all().find(a => /\/explorer\.exe$/i.test(a.path));
  same('the desktop is never ended', `${(await act('forceQuit', { pid: shell?.pid, started: shell?.startedAt })).status} ${(await act('kill', { pid: shell?.pid, started: shell?.startedAt })).status} ${alive(+shell?.pid)}`, '400 400 true');
  same('its folder windows close', `${(await act('quit', { pid: shell?.pid, started: shell?.startedAt })).status} ${ps('@((New-Object -ComObject Shell.Application).Windows()).Count')} ${alive(+shell?.pid)}`, '200 0 true', 'Shell.Application');
  const other = +ps('(Get-Process lsass).Id');
  same('one with no window', (await act('forceQuit', { pid: String(other), started: 1 })).status, 404);
}

/** The whole system drive, read only, against what Windows says about the same folders. */
export async function storage({ source, check, api }) {
  const act = (action, body = {}) => api(`/api/sources/storage/${action}`, body);
  const scan = () => source.storage?.scan ?? {};
  await until(() => source.storage?.disk, 30000);
  // stopped halfway, there's no map to show
  await act('scan');
  await until(() => scan().running && scan().files > 1000, 30000);
  await act('stop');
  await until(() => !scan().running, 20000);
  check('a stopped scan', `${scan().running}, scanned: ${scan().at}`, 'false, scanned: 0', 'expected', scan().running === false && scan().at === 0);
  await act('scan');
  await until(() => !scan().running && scan().at, 600000);
  const [size, free] = ps(`$d = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$env:SystemDrive'"; "$($d.Size) $($d.FreeSpace)"`).split(' ').map(Number), gb = n => `${(n / 1e9).toFixed(1)} GB`;
  await until(() => Math.abs(source.storage.disk.free - free) < 1e9, 15000);
  const { disk } = source.storage;
  check('the drive', `${gb(disk.total)}, ${gb(disk.free)} free`, `${gb(size)}, ${gb(free)} free`, 'Win32_LogicalDisk', disk.total === size && Math.abs(disk.free - free) < 1e9);
  const share = scan().scanned / (size - free);
  check('every folder together', `${gb(scan().scanned)} in ${Math.round(scan().took / 1000)} s`, `${gb(size - free)} used`, 'Win32_LogicalDisk', share > 0.85 && share < 1.02);
  for (const dir of ['Program Files\\dotnet', 'Program Files (x86)\\Windows Kits']) {
    const t = await act('tree', { path: '/' + dir.replaceAll('\\', '/'), depth: 1 });
    // whole clusters; a file under about 700 bytes lives in the drive's index and takes none
    const [files, bytes] = ps(`$f = Get-ChildItem -LiteralPath "$env:SystemDrive\\${dir}" -Recurse -Force -File; $s = 0; $f | ForEach-Object { $s += [math]::Ceiling($_.Length / 4096) * 4096 }; "$(@($f).Count) $s"`).split(' ').map(Number);
    check(dir, `${t.f} files, ${gb(t.s)}`, `${files} files, ${gb(bytes)}`, 'Get-ChildItem, in 4 KB clusters', t.f === files && Math.abs(t.s - bytes) < bytes * 0.03);
  }
}

/** Clean, on a Hunt of its own whose whole world is a throwaway folder. What it moves goes to this machine's real Recycle Bin. */
export async function cleaning({ bin, check }) {
  const same = (what, hunt, theirs, tool = 'expected') => check(what, String(hunt), String(theirs), tool, String(hunt) === String(theirs));
  const root = realpathSync.native(mkdtempSync(join(homedir(), 'hunt-clean-'))), home = join(root, 'home'), PORT = 4606;
  const big = p => { mkdirSync(dirname(join(home, p)), { recursive: true }); writeFileSync(join(home, p), Buffer.alloc(24 << 20, 1)); };
  for (const p of ['AppData/Local/npm-cache/_cacache/a', 'AppData/Local/pip/Cache/a', 'AppData/Local/Yarn/Cache/a', 'code/app/node_modules/dep/a', 'code/linked/node_modules/a', 'Documents/keep.mov']) big(p);
  for (const p of ['app', 'linked']) { mkdirSync(join(home, 'code', p, '.git')); writeFileSync(join(home, 'code', p, 'package.json'), '{}'); }
  mkdirSync(join(root, 'outside')); writeFileSync(join(root, 'outside/keep'), 'untouched');
  symlinkSync(join(root, 'outside'), join(home, 'code/linked/node_modules/out'), 'junction');
  const hunt = spawn(bin, ['serve'], { env: { ...process.env, USERPROFILE: home, HUNT_STORAGE_ROOT: root, HUNT_DATA: join(root, 'data'), HUNT_PORT: String(PORT) } });
  const gone = new Promise(r => hunt.on('exit', r));
  try {
    const link = await new Promise((ok, no) => { let s = ''; hunt.stdout.on('data', d => { s += d; const m = s.match(/http:\S+__auth\/\S+/); if (m) ok(m[0]); }); gone.then(() => no(new Error(`hunt serve ended: ${s}`))); });
    const base = `http://127.0.0.1:${PORT}`, headers = { origin: base, 'content-type': 'application/json', cookie: (await fetch(link, { redirect: 'manual' })).headers.getSetCookie().map(c => c.split(';')[0]).join('; ') };
    const act = async (action, body = {}) => { const r = await fetch(`${base}/api/sources/storage/${action}`, { method: 'POST', headers, body: JSON.stringify(body) }); return { status: r.status, ...await r.json() }; };
    await act('scan');
    let list;
    await until(async () => (list = (await act('clean')).items)?.length >= 5, 60000);
    const inside = '/home/code/app/node_modules', linked = '/home/code/linked/node_modules';
    same('what it offers', list.map(i => i.id).sort().join(' '), ['AppData/Local/Yarn/Cache', 'AppData/Local/npm-cache', 'AppData/Local/pip/Cache', `build:${inside}`, `build:${linked}`].sort().join(' '));
    // swapped for a way out after the scan
    const yarn = join(home, 'AppData/Local/Yarn/Cache');
    renameSync(yarn, `${yarn}2`); symlinkSync(join(root, 'outside'), yarn, 'junction');
    const refused = [['a cache that became a junction', 'AppData/Local/Yarn/Cache', 400], ['a build folder with a junction in it', `build:${linked}`, 400], ['a path that isn’t on the list', '/home/Documents', 404], ['nothing', '', 404]];
    for (const [what, id, status] of refused) { const r = await act('run', { id, path: '/home/Documents' }); check(`${what} is refused`, `${r.status} ${r.error}`, status, 'expected', r.status === status); }
    same('what it refused is still there', [yarn, join(home, 'code/linked/node_modules/a'), join(home, 'Documents/keep.mov')].every(existsSync) && readFileSync(join(root, 'outside/keep'), 'utf8'), 'untouched');
    for (const id of ['AppData/Local/npm-cache', `build:${inside}`]) { const r = await act('run', { id }); same(`${id}`, `${r.status} freed ${r.freed}, ${r.size >> 20} MB`, '200 freed 0, 24 MB'); }
    same('they’re gone from there', [existsSync(join(home, 'AppData/Local/npm-cache')), existsSync(join(home, 'code/app/node_modules')), existsSync(join(home, 'code/app/package.json'))], 'false,false,true');
    const binned = `@((New-Object -ComObject Shell.Application).NameSpace(10).Items() | Where-Object { "$($_.ExtendedProperty('System.Recycle.DeletedFrom'))".StartsWith('${home}') })`;
    same('the Recycle Bin has them', ps(`(${binned} | ForEach-Object { $_.ExtendedProperty('System.Recycle.DeletedFrom') + '\\' + $_.Name } | Sort-Object) -join ' '`), [join(home, 'AppData\\Local\\npm-cache'), join(home, 'code\\app\\node_modules')].join(' '), 'Shell.Application');
    ps(`${binned} | Where-Object { $_.Name -eq 'node_modules' } | ForEach-Object { $_.InvokeVerb('undelete') }`);
    same('and gives one back whole', await until(() => { try { return statSync(join(home, 'code/app/node_modules/dep/a')).size; } catch { return 0; } }, 20000), 24 << 20, 'restored by the shell');
    same('the list after', (await act('clean')).items.map(i => i.id).includes('AppData/Local/npm-cache'), false);
    same('its log', readFileSync(join(root, 'data/storage-log.jsonl'), 'utf8').trim().split('\n').map(l => JSON.parse(l).status).join(' '), 'failed failed done done');
  } finally {
    hunt.kill();
    await gone;
    await sleep(500);
    rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
  }
}
