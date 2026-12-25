// What check.mjs checks on Windows only. The CI job sets up a WSL distribution named hunt-test with tmux in it.
import { execFileSync } from 'node:child_process';
import { copies } from './sessions.mjs';
import { readdirSync } from 'node:fs';
import { join } from 'node:path';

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
