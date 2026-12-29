// What check.mjs checks on Windows only. The CI job sets up a WSL distribution named hunt-test with tmux in it.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir, userInfo } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { openPage } from './browser.mjs';
import { running } from './running.mjs';
import { next } from './hunt.mjs';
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

  next('a terminal that prints nonstop');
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

  next('rename and close');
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
  next('WSL without tmux');
  const at = tmux('-V') && wsl('-d', DISTRO, '--exec', 'which', 'tmux');
  wsl('-d', DISTRO, '--exec', 'mv', at, `${at}.off`);
  await post('kill', { id: 'none' }); // makes it look again
  const why = `tmux isn't installed in ${DISTRO}.`;
  const told = await until(async () => { const t = await page.run(`document.querySelector('#sessionsView').innerText`); return t?.includes(why) && t; });
  await page.picture('sessions-no-tmux');
  check('a distribution without tmux', told ? why : JSON.stringify(source.sessions?.muxes), why, 'the page', !!told);
  wsl('-d', DISTRO, '--exec', 'mv', `${at}.off`, at);
  // with nothing in it, WSL may put the distribution to sleep though Hunt is open
  next('let WSL go to sleep');
  const running = () => wsl('--list', '--running', '--quiet').includes(DISTRO);
  const t = Date.now(), stopped = await until(() => !running(), 150000);
  check('WSL can sleep while Hunt runs', stopped ? `after ${Math.round((Date.now() - t) / 1000)} s` : 'kept awake', 'stops', 'wsl --list --running', !!stopped);
  // none running isn't an error
  const quiet = await until(() => source.sessions?.muxes.length === 0, 45000);
  check('once none runs', JSON.stringify(source.sessions?.muxes), '[]', 'expected', !!quiet);
}

const ps = cmd => execFileSync('powershell', ['-NoProfile', '-Command', `$ErrorActionPreference = 'Stop'; ${cmd}`], { maxBuffer: 1 << 26 }).toString().trim();

/** Scheduled tasks. Everything changed here is a task this made. */
export async function jobs({ source, check, base, headers, data, page }) {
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

  // one whose program is gone: its schedule can still change
  ps(`Register-ScheduledTask -TaskName 'hunt check gone' -Action (New-ScheduledTaskAction -Execute 'C:\\Gone Away\\app.exe' -Argument '--x') -Trigger (New-ScheduledTaskTrigger -Daily -At 07:00) | Out-Null`);
  await act('save', { id: PATH, schedule: made.schedule }); // looks again
  await until(() => find('\\hunt check gone'));
  same('a missing program', (await act('save', { id: '\\hunt check gone', schedule: { StartCalendarInterval: { Hour: 8, Minute: 0 } } })).status, 200, 'expected');
  same('keeps its command', task('\\hunt check gone', `($t.Actions[0].Execute, $t.Actions[0].Arguments, $t.Triggers[0].StartBoundary.Substring(11)) -join '|'`), 'C:\\Gone Away\\app.exe|--x|08:00:00', 'Get-ScheduledTask');
  await act('delete', { id: '\\hunt check gone' });

  // the page: a job made in its form, changed and deleted from its row
  const F = `document.querySelector('.job-form')`;
  const fill = (name, value) => page.run(`{ const i = ${F}.elements[${JSON.stringify(name)}]; i.value = ${JSON.stringify(value)}; i.dispatchEvent(new Event('input', { bubbles: true })); i.dispatchEvent(new Event('change', { bubbles: true })); }`);
  const row = id => `[...document.querySelectorAll('tr.job-row')].find(r => r.dataset.key === ${JSON.stringify(id)})`;
  await page.click('#tabs [data-tab="jobs"]', 1500);
  await page.click('#viewTools .madd-icon', 1000);
  await page.picture('jobs-new');
  await page.click('[data-tpl="custom"]', 1000);
  await fill('command', 'C:\\Program Files\\Hunt Check\\app.exe --x');
  await page.click('.job-form [data-next]', 1000);
  await page.click('.job-form .jc-seg [data-k="daily"]');
  await fill('time', '09:45');
  await page.picture('jobs-when');
  await page.click('.job-form [data-next]', 1000);
  await page.click('.job-form [data-create]', 2000);
  const refused = await page.run(`${F}?.querySelector('.job-form-err').textContent`);
  check('in the page: a path that needs quotes', refused ?? 'no form', 'says so', 'expected', !!refused?.includes('quotes around'));
  await page.click('.job-form [data-go="what"]', 1000);
  await fill('command', 'cmd /c "exit 0"');
  await page.click('.job-form [data-go="review"]', 1000);
  await page.picture('jobs-review');
  const label = await page.run(`${F}?.label.value`), FORM = `\\Hunt\\${label}`;
  await page.click('.job-form [data-create]', 2000);
  const shown = await until(() => page.run(`${row(FORM)}?.innerText`));
  check('in the page: a new job', shown ? 'listed' : `${label}: ${await page.run(`${F}?.querySelector('.job-form-err').textContent`)}`, 'listed', 'expected', !!shown);
  if (shown) {
    const saved = () => task(FORM, `($t.Actions[0].Execute.ToLower(), $t.Actions[0].Arguments, $t.Triggers[0].StartBoundary.Substring(11)) -join '|'`), cmd = `${process.env.SystemRoot}\\system32\\cmd.exe`.toLowerCase();
    same('in the page: as Windows has it', saved(), `${cmd}|/c "exit 0"|09:45:00`, 'Get-ScheduledTask');
    await page.run(`${row(FORM)}.click()`);
    await sleep(2500);
    await page.picture('jobs-open');
    const facts = await page.run(`document.querySelector('.job-detail')?.innerText`) ?? '';
    check('in the page: its open row', ['Next run', 'Task definition', '<Task '].filter(x => !facts.toLowerCase().includes(x.toLowerCase())).join(', ') || 'all there', 'all there', 'expected', ['next run', 'task definition', '<task '].every(x => facts.toLowerCase().includes(x)));
    await page.run(`[...document.querySelectorAll('.job-detail button')].find(b => b.textContent === 'Edit')?.click()`);
    await sleep(1500);
    await page.click('.job-form [data-go="when"]', 1000);
    await fill('time', '10:15');
    await page.click('.job-form [data-create]', 2500);
    same('in the page: a new time', saved(), `${cmd}|/c "exit 0"|10:15:00`, 'Get-ScheduledTask');
    if (!await page.run(`!!document.querySelector('.job-detail')`)) { await page.run(`${row(FORM)}.click()`); await sleep(1500); }
    await page.run(`[...document.querySelectorAll('.job-detail button')].find(b => b.textContent === 'Delete')?.click()`);
    await sleep(700);
    await page.picture('jobs-delete');
    await page.click('#confirmYes', 2500);
    same('in the page: deleted', `${await until(async () => !await page.run(`!!${row(FORM)}`)) ? 'gone' : 'listed'}, ${ps(`@(Get-ScheduledTask | Where-Object TaskName -eq '${label}').Count`)}`, 'gone, 0', 'Get-ScheduledTask');
  }
  check('script errors in the form', page.errors.join(' | ') || 'none', 'none', 'expected', !page.errors.length);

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

  // programs of this check's own: a window named by the first word, then what to start. "-" has no window and ends with its parent
  const suite = join(data, 'suite');
  mkdirSync(suite);
  const build = (file, version) => ps(`Add-Type -OutputType WindowsApplication -OutputAssembly '${join(suite, file)}' -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System; using System.Diagnostics; using System.IO; using System.Reflection; using System.Windows.Forms;
[assembly: AssemblyTitle("${file}")] [assembly: AssemblyInformationalVersion("${version}")]
static class P { [STAThread] static void Main(string[] a) {
  if (a[0] == "-") { try { Process.GetProcessById(int.Parse(a[1])).WaitForExit(); } catch {} var n = AppDomain.CurrentDomain.FriendlyName; System.Threading.Thread.Sleep(n == "slow.exe" ? 2000 : n == "late.exe" ? 60000 : 0); return; }
  var dir = AppDomain.CurrentDomain.BaseDirectory;
  for (int i = 1; i < a.Length; i++) { var w = a[i].EndsWith("!"); Process.Start(new ProcessStartInfo(Path.Combine(dir, a[i].TrimEnd('!')), w ? "started" : "- " + Process.GetCurrentProcess().Id) { UseShellExecute = false }); }
  var f = new Form { Text = a[0] };
  if (a[0] == "tray") f.FormClosing += (s, e) => { if (e.CloseReason != CloseReason.WindowsShutDown) { e.Cancel = true; f.Hide(); } };
  Application.Run(f);
} }
'@`);
  const run = (file, ...args) => spawn(join(suite, file), args, { stdio: 'ignore' }), named = file => all().find(a => a.path?.endsWith('/' + file));
  build('mail.exe', '1.0');
  copyFileSync(join(suite, 'mail.exe'), join(suite, 'helper.exe'));
  build('word.exe', '1.0');
  const start = async () => { const p = run('mail.exe', 'mail', 'word.exe!', ...Array(8).fill('helper.exe')); await until(() => app(p.pid)?.processes.length === 9 && named('word.exe'), 30000); return p; };
  let mail = await start(), word = +named('word.exe')?.pid;
  same('two programs in one folder', `${app(mail.pid)?.name} ${named('word.exe')?.name} ${app(mail.pid)?.processes.some(p => p.pid === String(word))} ${app(mail.pid)?.processes.length}`, 'mail.exe word.exe false 9', 'one started the other, and eight with no window');
  same('quit the first', `${(await quit(mail)).status} ${alive(mail.pid)} ${alive(word)}`, '200 false true', 'the other stays open');
  process.kill(word);
  await until(() => !named('word.exe'));
  mail = await start(); word = +named('word.exe')?.pid;
  const helpers = app(mail.pid)?.processes.map(p => +p.pid) ?? [];
  const force = await act('forceQuit', { pid: String(mail.pid), started: app(mail.pid)?.startedAt });
  same('force quit one with eight more processes', `${force.status} ${helpers.length} ${helpers.filter(alive).length} ${alive(word)}`, '200 9 0 true', 'all end, the other stays open');
  process.kill(word);

  // a helper of its own that takes two seconds to follow, one that stays, and a server it started from elsewhere, which may
  const server = join(data, 'server');
  mkdirSync(server);
  for (const [file, want] of [['slow.exe', '200  false, in 2 s or more'], ['late.exe', '409 mail.exe itself has closed. Helper processes of it still running: 1 true, in 2 s or more'], [join(server, 'late.exe'), '200  true, at once']]) {
    copyFileSync(join(suite, 'mail.exe'), resolve(suite, file));
    const p = run('mail.exe', 'mail', file);
    await until(() => app(p.pid)?.processes.length === 2, 30000);
    const helper = +app(p.pid)?.processes.find(x => +x.pid !== p.pid)?.pid, from = Date.now(), r = await quit(p), took = Date.now() - from;
    same(`quit one with ${file.startsWith(server) ? 'a server from elsewhere' : file}`, `${r.status} ${r.error ?? ''} ${alive(helper)}, ${took < 1900 ? 'at once' : 'in 2 s or more'}`, want, 'how it was made');
    if (alive(helper)) process.kill(helper);
  }

  const tray = run('mail.exe', 'tray');
  await until(() => app(tray.pid), 30000);
  const picked = { pid: String(tray.pid), started: app(tray.pid)?.startedAt }, hid = await act('quit', picked);
  same('quit one that goes to the tray', `${hid.status} ${hid.error} ${alive(tray.pid)}`, '409 mail.exe closed its windows but is still running true');
  same('and then', `${(await act('quit', picked)).status} ${alive(tray.pid)}`, '404 true', 'it has no window any more');
  process.kill(tray.pid);

  // updated in place
  await sleep(1000);
  build('mail.exe', '2.0');
  const newer = run('mail.exe', 'newer');
  await until(() => app(newer.pid), 30000);
  same('its version after an update', app(newer.pid)?.version, '2.0', 'as it was built');
  process.kill(newer.pid);

  // real programs, with their many processes
  for (const [name, exe] of [['Google Chrome', 'Google\\Chrome\\Application\\chrome.exe'], ['Microsoft Edge', 'Microsoft\\Edge\\Application\\msedge.exe']]) {
    const path = [process.env.ProgramFiles, process.env['ProgramFiles(x86)']].map(d => join(d, exe)).find(existsSync);
    if (!path) { console.log(name, "isn't installed here"); continue; }
    for (const [i, how] of ['quit', 'forceQuit'].entries()) {
      spawn(path, [`--user-data-dir=${join(data, `${name} ${i}`)}`, '--no-first-run', '--no-default-browser-check', '--do-not-de-elevate', 'about:blank'], { stdio: 'ignore' });
      const rows = () => all().filter(a => a.path?.toLowerCase() === path.replaceAll('\\', '/').toLowerCase());
      await until(() => rows()[0]?.processes.length > 3, 45000);
      await sleep(8000);
      const [a] = rows();
      // its processes come and go: compare until both saw the same ones.
      // Windows gives a dead parent's number to a new process, so a child older than its parent isn't its child
      let now, count, mb;
      const agree = () => {
        [count, mb] = ps(`$all = Get-CimInstance Win32_Process; $born = @{}; $all | ForEach-Object { $born[$_.ProcessId] = $_.CreationDate }; $ids = @(${a?.pid ?? 0}); do { $n = $ids.Count; $ids = @($ids + @($all | Where-Object { $ids -contains $_.ParentProcessId -and $_.CreationDate -ge $born[$_.ParentProcessId] } | ForEach-Object { $_.ProcessId }) | Sort-Object -Unique) } while ($ids.Count -gt $n)
          "$n $((Get-CimInstance Win32_PerfRawData_PerfProc_Process | Where-Object { $ids -contains $_.IDProcess } | Measure-Object WorkingSetPrivate -Sum).Sum / 1MB)"`).split(' ').map(Number);
        now = rows()[0];
        return rows().length === 1 && now.name === name && Math.abs(now.processes.length - count) < 2 && Math.abs(now.memMB / mb - 1) < 0.15;
      };
      const ok = !!await until(agree, 30000);
      check(`${name}`, `${rows().length} row, ${now?.name}, ${now?.processes.length} processes, ${now?.memMB} MB`, `1 row, ${name}, ${count} processes, ${mb.toFixed(1)} MB`, 'Win32_Process and WorkingSetPrivate', ok);
      const its = now?.processes.map(p => +p.pid) ?? [];
      const r = await act(how, { pid: a?.pid, started: a?.startedAt });
      // now and then a browser stays a while after its last window. Then Hunt has to say so
      const left = its.filter(alive).length, stays = how === 'quit' && alive(+a?.pid);
      same(`${name}: ${how}`, `${r.status} ${r.error ?? ''} ${left} left`, stays ? `409 ${name} closed its windows but is still running ${left} left` : '200  0 left');
      if (stays) process.kill(+a.pid);
    }
  }
}

/** The whole system drive, read only, against what Windows says about the same folders. */
export async function storage({ source, check, api, bin }) {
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
  // a fresh runner's disk is slow: 5 to 9 minutes the first time, 20 seconds once Windows has it in memory
  if (!await until(() => !scan().running && scan().at, 900000)) throw new Error(`No map after 15 minutes: ${JSON.stringify(scan())}`);
  const [size, free] = ps(`$d = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$env:SystemDrive'"; "$($d.Size) $($d.FreeSpace)"`).split(' ').map(Number), gb = n => `${(n / 1e9).toFixed(1)} GB`;
  await until(() => Math.abs(source.storage.disk.free - free) < 1e9, 15000);
  const { disk } = source.storage;
  check('the drive', `${gb(disk.total)}, ${gb(disk.free)} free`, `${gb(size)}, ${gb(free)} free`, 'Win32_LogicalDisk', disk.total === size && Math.abs(disk.free - free) < 1e9);
  const files = Number(ps('fsutil volume allocationreport $env:SystemDrive').match(/^User files\s*:.*Allocated:\s*([\d,.]+) bytes/m)?.[1].replace(/\D/g, ''));
  check('every folder together', `${gb(scan().scanned)} in ${Math.round(scan().took / 1000)} s`, gb(files), 'fsutil volume allocationreport', Math.abs(scan().scanned / files - 1) < 0.01);
  for (const dir of ['Program Files\\dotnet', 'Program Files (x86)\\Windows Kits']) {
    const t = await act('tree', { path: '/' + dir.replaceAll('\\', '/'), depth: 1 });
    // some of these Windows keeps packed, which compact.exe knows. It counts the rest by length; on disk they take whole clusters
    const [files, round] = ps(`$f = Get-ChildItem -LiteralPath "$env:SystemDrive\\${dir}" -Recurse -Force -File; $s = 0; $f | ForEach-Object { $s += (4096 - $_.Length % 4096) % 4096 }; "$(@($f).Count) $s"`).split(' ').map(Number);
    const bytes = Number(ps(`compact.exe /a /i /q "/s:$env:SystemDrive\\${dir}"`).match(/stored in\s+([\d,.]+)\s+bytes/)?.[1].replace(/\D/g, ''));
    check(dir, `${t.f} files, ${gb(t.s)}`, `${files} files, ${gb(bytes)} to ${gb(bytes + round)}`, 'Get-ChildItem and compact.exe', t.f === files && t.s > bytes * 0.99 && t.s < (bytes + round) * 1.01);
  }
  await ordinary({ check, bin, all: scan().scanned });
}

/** The same drive for someone without administrator rights: this machine's account may read everything, most people's may not */
async function ordinary({ check, bin, all }) {
  next('storage as an ordinary user');
  const at = 'C:\\Users\\Public\\hunt-check', me = userInfo().username, gb = n => `${(n / 1e9).toFixed(1)} GB`;
  mkdirSync(at);
  copyFileSync(existsSync(bin) ? bin : `${bin}.exe`, join(at, 'hunt.exe'));
  for (const d of ['public', 'views']) cpSync(d, join(at, d), { recursive: true });
  writeFileSync(join(at, 'go.cmd'), 'set HUNT_PORT=4607\r\n"%~dp0hunt.exe" serve > "%~dp0out.txt" 2>&1\r\n');
  // not Start-Process, which gives it this account's variables
  ps(`$w = ConvertTo-SecureString "Aa1!$([guid]::NewGuid())" -AsPlainText -Force; New-LocalUser hunt-ordinary -Password $w | Out-Null; Add-LocalGroupMember -SID S-1-5-32-545 -Member hunt-ordinary
    icacls '${at}' /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
    $i = New-Object Diagnostics.ProcessStartInfo "$env:SystemRoot\\System32\\cmd.exe", '/d /c "${at}\\go.cmd"'
    $i.UserName = 'hunt-ordinary'; $i.Password = $w; $i.Domain = $env:COMPUTERNAME; $i.LoadUserProfile = $true; $i.UseShellExecute = $false; $i.WorkingDirectory = '${at}'
    [void][Diagnostics.Process]::Start($i)`);
  try {
    const link = await until(() => existsSync(join(at, 'out.txt')) && readFileSync(join(at, 'out.txt'), 'utf8').match(/http:\S+__auth\/\S+/)?.[0], 30000), base = new URL(link).origin;
    const cookie = (await fetch(link, { redirect: 'manual' })).headers.getSetCookie().map(c => c.split(';')[0]).join('; ');
    const act = async (action, body = {}) => { const r = await fetch(`${base}/api/sources/storage/${action}`, { method: 'POST', headers: { cookie, origin: base, 'content-type': 'application/json' }, body: JSON.stringify(body) }); return r.ok && r.json(); };
    await act('scan');
    const t = await until(() => act('tree', { path: '/', depth: 1 }), 600000), other = await act('tree', { path: `/Users/${me}` }), own = await act('tree', { path: '/Users/hunt-ordinary' });
    check('an ordinary user’s total', gb(t.s), `under ${gb(all)}`, 'the scan before it', t.s > all / 2 && t.s < all);
    check('another account’s folder', `not read: ${!!other.closed}, ${other.s} bytes`, 'not read: true, 0 bytes', 'expected', !!other.closed && other.s === 0);
    check('their own', `not read: ${!!own.closed}, some files: ${own.f > 0}`, 'not read: false, some files: true', 'expected', !own.closed && own.f > 0);
  } finally {
    // Stop-Process fails on another account's process here
    ps(`Get-CimInstance Win32_Process -Filter "Name='hunt.exe'" | Where-Object ExecutablePath -eq '${at}\\hunt.exe' | Invoke-CimMethod -MethodName Terminate | Out-Null; Start-Sleep 2; Remove-Item '${at}' -Recurse -Force; Remove-LocalUser hunt-ordinary`);
  }
}

/** Clean, on a Hunt of its own whose whole world is a throwaway folder. What it moves goes to this machine's real Recycle Bin, so only on CI. */
export async function cleaning({ bin, check, shots }) {
  if (!process.env.CI) return console.log('Skipped: it would fill your own Recycle Bin');
  const same = (what, hunt, theirs, tool = 'expected') => check(what, String(hunt), String(theirs), tool, String(hunt) === String(theirs));
  const root = realpathSync.native(mkdtempSync(join(homedir(), 'hunt-clean-'))), home = join(root, 'home'), PORT = 4606;
  const big = p => { mkdirSync(dirname(join(home, p)), { recursive: true }); writeFileSync(join(home, p), Buffer.alloc(24 << 20, 1)); };
  for (const p of ['AppData/Local/npm-cache/_cacache/content-v2/a', 'AppData/Local/npm-cache/_npx/1/memory.jsonl', 'AppData/Local/pip/Cache/http-v2/a', 'AppData/Local/go-build/00/a', 'AppData/Local/Yarn/Cache/v6/npm-a/a',
    'AppData/Local/ms-playwright/chromium-1200/a', 'AppData/Local/ms-playwright/daemon/a', 'code/app/node_modules/dep/a', 'code/linked/node_modules/a', 'code/former/node_modules/a', 'Documents/keep.mov']) big(p);
  for (const p of ['app', 'linked', 'former']) { execFileSync('git', ['init', '-q', join(home, 'code', p)]); writeFileSync(join(home, 'code', p, 'package.json'), '{}'); }
  mkdirSync(join(root, 'outside')); writeFileSync(join(root, 'outside/keep'), 'untouched');
  symlinkSync(join(root, 'outside'), join(home, 'code/linked/node_modules/out'), 'junction');
  const hunt = spawn(bin, ['serve'], { env: { ...process.env, USERPROFILE: home, HUNT_STORAGE_ROOT: root, HUNT_RES: dirname(bin), HUNT_DATA: join(root, 'data'), HUNT_PORT: String(PORT) } });
  const gone = new Promise(r => hunt.on('exit', r));
  try {
    const link = await new Promise((ok, no) => { let s = ''; hunt.stdout.on('data', d => { s += d; const m = s.match(/http:\S+__auth\/\S+/); if (m) ok(m[0]); }); gone.then(() => no(new Error(`hunt serve ended: ${s}`))); });
    const base = `http://127.0.0.1:${PORT}`, headers = { origin: base, 'content-type': 'application/json', cookie: (await fetch(link, { redirect: 'manual' })).headers.getSetCookie().map(c => c.split(';')[0]).join('; ') };
    const act = async (action, body = {}) => { const r = await fetch(`${base}/api/sources/storage/${action}`, { method: 'POST', headers, body: JSON.stringify(body) }); return { status: r.status, ...await r.json() }; };
    await act('scan');
    let list;
    await until(async () => (list = (await act('clean')).items)?.length >= 8, 60000);
    const inside = '/home/code/app/node_modules', linked = '/home/code/linked/node_modules', former = '/home/code/former/node_modules';
    same('what it offers', list.map(i => i.id).sort().join(' '), ['AppData/Local/Yarn/Cache/v6', 'AppData/Local/go-build', 'AppData/Local/npm-cache/_cacache', 'AppData/Local/pip/Cache', 'AppData/Local/ms-playwright/chromium-1200', `build:${inside}`, `build:${linked}`, `build:${former}`].sort().join(' '));
    // swapped for a way out after the scan
    const yarn = join(home, 'AppData/Local/Yarn/Cache/v6'), pip = join(home, 'AppData/Local/pip/Cache');
    renameSync(yarn, `${yarn}2`); symlinkSync(join(root, 'outside'), yarn, 'junction');
    rmSync(join(home, 'code/former/package.json')); // no project any more
    const refused = [['a cache that became a junction', 'AppData/Local/Yarn/Cache/v6', 400], ['a build folder with a junction in it', `build:${linked}`, 400], ['a build folder whose project file went after the scan', `build:${former}`, 404], ['a path that isn’t on the list', '/home/Documents', 404], ['nothing', '', 404]];
    for (const [what, id, status] of refused) { const r = await act('run', { id, path: '/home/Documents' }); check(`${what} is refused`, `${r.status} ${r.error}`, status, 'expected', r.status === status); }
    same('what it refused is still there', [yarn, join(home, 'code/linked/node_modules/a'), join(home, 'code/former/node_modules/a'), join(home, 'Documents/keep.mov')].every(existsSync) && readFileSync(join(root, 'outside/keep'), 'utf8'), 'untouched');
    // the page: what goes, before it goes, and what became of it. The Yarn cache is blocked by now; pip's becomes a junction behind the page's back, and stays
    const page = await openPage(link, shots), rows = () => page.run(`[...document.querySelectorAll('.st-plan li')].map(l => l.innerText.replace(/\\s+/g, ' ').trim()).sort()`);
    try {
      for (const s of ['#tabs [data-tab="storage"]', '#stPanes [data-v="clean"]', '#stFoot [data-act="review"]']) await page.click(s, 2500);
      const before = await rows() ?? [], said = await page.run(`document.querySelector('.st-plan')?.innerText`);
      check('what the page says will go', before.join('; '), 'npm, pip and Go, each with its folder and size, to the Recycle Bin', 'expected',
        before.length === 3 && ['_cacache', 'pip', 'go-build'].every(n => before.some(r => r.includes(n) && /2[45](\.\d+)? MB/.test(r))) && said.includes('Moved to the Recycle Bin'));
      same('and nothing went yet', existsSync(join(home, 'AppData/Local/npm-cache/_cacache')), true);
      const group = await page.run(`document.querySelector('header[data-v="caches"] .st-gsize span')?.innerText`);
      check('what is blocked isn’t in the total', group, '100.7 MB of 5 caches: not Yarn’s', 'expected', /of 10[01](\.\d+)? MB .* 5 items/.test(group));
      renameSync(pip, `${pip}2`); symlinkSync(join(root, 'outside'), pip, 'junction');
      await page.picture('storage-review');
      await page.click('#stRvGo');
      await until(() => page.run(`!!document.querySelector('#stRvDone')`), 30000);
      await sleep(2000);
      await page.picture('storage-cleaned');
      const after = await page.run(`[document.querySelector('.st-review h3').innerText, document.querySelector('.st-fail')?.innerText, document.querySelectorAll('.st-plan li.done').length + ' done', document.querySelector('.st-plan li.failed .st-plan-reason')?.innerText].join(' | ')`);
      check('what it says afterwards', after, 'Freed 0, 1 couldn’t be cleaned, 2 done, why', 'expected', /^Freed 0\b.*\| 1 couldn't be cleaned \| 2 done \| It's behind a link/.test(after));
    } finally { await page.close(); }
    { const r = await act('run', { id: `build:${inside}` }); same('a build folder', `${r.status} freed ${r.freed}, ${r.size >> 20} MB`, '200 freed 0, 24 MB'); }
    same('what npx runs and Playwright’s profiles stay', ['npm-cache/_npx/1/memory.jsonl', 'ms-playwright/daemon/a'].every(p => existsSync(join(home, 'AppData/Local', p))), true);
    same('they’re gone from there', [existsSync(join(home, 'AppData/Local/npm-cache/_cacache')), existsSync(join(home, 'AppData/Local/go-build')), existsSync(join(home, 'code/app/node_modules')), existsSync(join(home, 'code/app/package.json'))], 'false,false,false,true');
    const binned = `@((New-Object -ComObject Shell.Application).NameSpace(10).Items() | Where-Object { "$($_.ExtendedProperty('System.Recycle.DeletedFrom'))".StartsWith('${home}') })`;
    same('the Recycle Bin has them', ps(`(${binned} | ForEach-Object { $_.ExtendedProperty('System.Recycle.DeletedFrom') + '\\' + $_.Name } | Sort-Object) -join ' '`), [join(home, 'AppData\\Local\\go-build'), join(home, 'AppData\\Local\\npm-cache\\_cacache'), join(home, 'code\\app\\node_modules')].join(' '), 'Shell.Application');
    ps(`${binned} | Where-Object { $_.Name -eq 'node_modules' } | ForEach-Object { $_.InvokeVerb('undelete') }`);
    same('and gives one back whole', await until(() => { try { return statSync(join(home, 'code/app/node_modules/dep/a')).size; } catch { return 0; } }, 20000), 24 << 20, 'restored by the shell');
    same('the list after', (await act('clean')).items.map(i => i.id).includes('AppData/Local/npm-cache/_cacache'), false);
    await running({ act, base, headers, link, shots, project: join(home, 'code/bot'), id: 'build:/home/code/bot/node_modules', name: () => 'node', check });
    same('its log', readFileSync(join(root, 'data/storage-log.jsonl'), 'utf8').trim().split('\n').map(l => JSON.parse(l).status).join(' '), 'failed failed done done failed done failed done');
  } finally {
    hunt.kill();
    await gone;
    await sleep(500);
    rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
  }
}
