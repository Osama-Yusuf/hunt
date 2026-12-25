// Linux: what Hunt says about systemd and cron against their own tools, and jobs made, changed and deleted from it.
// Changes the crontab and ~/.config/systemd/user, so it only runs on GitHub's machines.
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

const sleep = ms => new Promise(r => setTimeout(r, ms));
const run = (cmd, args, input) => { try { return execFileSync(cmd, args, { input, stdio: ['pipe', 'pipe', 'pipe'] }).toString().trimEnd(); } catch (e) { return `${e.stdout ?? ''}${e.stderr ?? ''}`.trimEnd(); } };
const until = async (what, ms = 15000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(300)) { const v = await what(); if (v) return v; } return null; };
const user = (...a) => run('systemctl', ['--user', ...a]);
const prop = (unit, p) => user('show', '-p', p, '--value', unit);

export async function jobs({ api, check, data, url, headers, page }) {
  let rows = [], schedulers = [], scans = 0;
  const ws = new WebSocket(url, { headers });
  ws.onmessage = e => { const m = JSON.parse(e.data); if (m.type === 'source' && m.id === 'jobs') { rows = m.data.jobs; schedulers = m.data.schedulers; scans++; } };
  const act = (name, body) => api(`/api/sources/jobs/${name}`, body);
  const no = async (name, body) => { try { await act(name, body); return 'done'; } catch (e) { return e.message.match(/: (\d+) /)?.[1] ?? e.message; } };
  // the list as it is now: any action, even a refused one, has it read again
  const row = async (label, ok = () => true) => until(async () => { await no('toggle', { id: 'none', enable: true }); await sleep(700); const r = rows.find(x => x.label === label && x.scope === 'user'); return r && ok(r) && r; });
  const units = join(homedir(), '.config/systemd/user'), file = n => join(units, n);
  const made = [];
  const create = async (label, command, schedule, advanced = {}) => { made.push(label); await act('create', { scheduler: 'systemd', label, command, schedule, advanced }); };
  const cron0 = '# a note\nMAILTO=""\n7 3 * * 1 /bin/echo mine 100\\%\n';
  if (!process.env.CI) throw new Error('This changes the crontab: only on a CI machine');
  try {
    run('crontab', ['-'], cron0);
    // the tab is off until someone wants it, and Hunt doesn't look while it is
    await page.run(`fetch('/api/settings', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: '{"hiddenTabs":[]}' }).then(() => location.reload())`);
    await sleep(4000);
    await until(() => scans);
    await no('toggle', { id: 'none', enable: true });
    await until(() => rows.some(r => r.kind === 'cron'));
    check('schedulers', schedulers.join(' '), 'systemd cron', 'both run here', schedulers.join(' ') === 'systemd cron');

    // the system's own
    // list-timers names masked ones too, which can't run, and leaves out what a stopped one starts: ask the unit itself
    const timers = JSON.parse(run('systemctl', ['list-timers', '--all', '-o', 'json']) || '[]').filter(t => t.unit && run('systemctl', ['show', '-p', 'LoadState', '--value', t.unit]) === 'loaded')
      .map(t => `${t.unit} ${run('systemctl', ['show', '-p', 'Unit', '--value', t.unit])}`).sort();
    const have = new Set(rows.filter(r => r.scope === 'daemon' && r.timer).map(r => `${r.timer} ${r.service}`));
    check('system timers and what they start', timers.filter(t => !have.has(t)).map(t => `${t} missing`).join(', ') || `${timers.length} listed`, `${timers.length} listed`, 'systemctl list-timers', timers.length > 0 && timers.every(t => have.has(t)));
    const running = run('systemctl', ['list-units', '--type=service', '--state=running', '--plain', '--no-legend']).split('\n').map(l => l.split(/\s+/)[0]).filter(n => !n.includes('@'));
    const wrong = running.filter(n => rows.find(r => r.scope === 'daemon' && r.service === n)?.pid !== +run('systemctl', ['show', '-p', 'MainPID', '--value', n]));
    check('running system services and their pids', wrong.length ? `differ: ${wrong.join(' ')}` : `${running.length} the same`, `${running.length} the same`, 'systemctl list-units, show', running.length > 0 && !wrong.length);
    const lines = run('sh', ['-c', "cat /etc/crontab /etc/cron.d/* | grep -cE '^[[:space:]]*([0-9*]|@)'"]);
    const sys = rows.filter(r => r.cronFile).length;
    check('lines in /etc/crontab and /etc/cron.d', String(sys), lines, 'grep', String(sys) === lines);
    const daemon = rows.find(r => r.service === 'cron.service');
    const refused = [await no('toggle', { id: daemon?.id, enable: false }), await no('delete', { id: daemon?.id }), await no('save', { id: daemon?.id, command: 'true' }), await no('run', { id: daemon?.id })].join(' ');
    check('changing a system service', `${refused}, ${run('systemctl', ['is-active', 'cron.service'])}`, '403 403 403 403, active', 'systemctl is-active', refused === '403 403 403 403' && run('systemctl', ['is-active', 'cron.service']) === 'active');

    // a job due on another day, turned on before the minute it is moved to: an edit must not run it (see below)
    const later = { Weekday: (new Date().getDay() + 3) % 7, Hour: 3, Minute: 7 }, marks = join(homedir(), 'hunt-ci-ran');
    mkdirSync(marks, { recursive: true });
    const ran = l => existsSync(join(marks, l));
    for (const l of ['hunt-ci-due', 'hunt-ci-due-login', 'hunt-ci-due-every']) await create(l, `touch ~/hunt-ci-ran/${l}`, { StartCalendarInterval: later, ...(l.endsWith('login') && { RunAtLoad: true }) });
    // the last one has run, a while before it is told to run more often than that
    await act('run', { id: (await row('hunt-ci-due-every')).id });
    await until(() => ran('hunt-ci-due-every'));
    run('rm', ['-f', join(marks, 'hunt-ci-due-every')]);
    const due = Date.now();

    // each kind of schedule: systemd takes it, and it reads back as it was sent
    const at = { Hour: 3, Minute: 7 };
    const kinds = { daily: { StartCalendarInterval: at }, weekly: { StartCalendarInterval: [{ Weekday: 1, ...at }, { Weekday: 5, ...at }] }, monthly: { StartCalendarInterval: { Day: 9, ...at } }, hourly: { StartCalendarInterval: { Minute: 20 } }, login: { RunAtLoad: true } };
    for (const [k, s] of Object.entries(kinds)) await create(`hunt-ci-${k}`, 'true', s);
    const back = async k => { const s = (await row(`hunt-ci-${k}`))?.schedule ?? {}; return JSON.stringify({ ...(s.calendar && { StartCalendarInterval: s.calendar }), ...(s.runAtLoad && { RunAtLoad: true }) }); };
    const sorted = s => JSON.stringify(JSON.parse(s), (_, v) => v && typeof v === 'object' && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort()) : v);
    const off = [];
    for (const [k, s] of Object.entries(kinds)) { const b = await back(k); if (sorted(b) !== sorted(JSON.stringify(s))) off.push(`${k}: ${b}`); }
    check('schedules read back', off.join(' ') || 'as they were sent', 'as they were sent', 'what was sent', !off.length);
    const next = run('systemctl', ['--user', 'show', '-p', 'NextElapseUSecRealtime', '--value', 'hunt-ci-monthly.timer']);
    check('the monthly one is next due', next || 'never', 'on the 9th at 03:07', 'systemctl show', /-09 03:07:00/.test(next));
    check('the login one is enabled, and not run yet', `${user('is-enabled', 'hunt-ci-login.service')}, ${prop('hunt-ci-login.service', 'ExecMainStartTimestampMonotonic')}`, 'enabled, 0', 'systemctl is-enabled, show', user('is-enabled', 'hunt-ci-login.service') === 'enabled' && prop('hunt-ci-login.service', 'ExecMainStartTimestampMonotonic') === '0');

    // one that repeats, with everything the form can set
    const log = join(homedir(), 'hunt-ci-logs/tick.log');
    await create('hunt-ci-tick', `echo "$WORD 100% $(pwd)"`, { StartInterval: 5 }, { cwd: '/usr/share', env: { WORD: 'two "words" $HOME' }, log: '~/hunt-ci-logs/tick.log', timeout: 30 });
    const said = await until(() => existsSync(log) && readFileSync(log, 'utf8').split('\n').length > 2 && readFileSync(log, 'utf8').split('\n')[0], 40000);
    check('a job every 5 s: its command, variable, folder and log', said ?? 'nothing', 'two "words" $HOME 100% /usr/share', 'its log', said === 'two "words" $HOME 100% /usr/share');
    let t = await row('hunt-ci-tick', r => r.lastExit === 0);
    check('its row', `${t?.schedule.interval} s, exit ${t?.lastExit}, on: ${t?.loaded}, ${t?.cwd}, timeout ${t?.args?.[3]}`, '5 s, exit 0, on: true, /usr/share, timeout 30', 'what was sent', t?.schedule.interval === 5 && t.lastExit === 0 && t.loaded === true && t.cwd === '/usr/share' && t.args[3] === '30' && t.env.WORD === 'two "words" $HOME');
    await act('toggle', { id: t.id, enable: false });
    const states = () => ['is-active', 'is-enabled'].map(v => user(v, 'hunt-ci-tick.timer')).join(' ');
    check('disabled', states(), 'inactive disabled', 'systemctl', states() === 'inactive disabled');
    t = await row('hunt-ci-tick', r => r.loaded === false);
    // an edit of one that's off leaves it off; twelve of them leave ten backups of each file
    for (let i = 1; i <= 12; i++) await act('save', { id: t.id, command: `exit ${i}`, schedule: null });
    check('edited while off', states(), 'inactive disabled', 'systemctl', states() === 'inactive disabled');
    const kept = existsSync(join(data, 'jobs-backup')) ? readdirSync(join(data, 'jobs-backup')) : [];
    const newest = kept.filter(f => f.startsWith('systemd.hunt-ci-tick.service.')).sort().at(-1);
    check('backups', `${kept.filter(f => f.startsWith('systemd.hunt-ci-tick.service.')).length}, the last holds exit 11: ${!!newest && readFileSync(join(data, 'jobs-backup', newest), 'utf8').includes('exit 11')}`, '10, the last holds exit 11: true', 'the folder', kept.filter(f => f.startsWith('systemd.hunt-ci-tick.service.')).length === 10 && readFileSync(join(data, 'jobs-backup', newest), 'utf8').includes('exit 11'));
    await act('toggle', { id: t.id, enable: true });
    await act('run', { id: t.id });
    t = await row('hunt-ci-tick', r => r.lastExit === 12);
    check('run now, and how it ended', String(t?.lastExit), prop('hunt-ci-tick.service', 'ExecMainStatus'), 'systemctl show', t?.lastExit === 12);
    await act('delete', { id: t.id });
    check('deleted', `${existsSync(file('hunt-ci-tick.timer')) || existsSync(file('hunt-ci-tick.service')) ? 'files left' : 'no files'}, ${prop('hunt-ci-tick.timer', 'LoadState')}`, 'no files, not-found', 'systemctl show', !existsSync(file('hunt-ci-tick.timer')) && !existsSync(file('hunt-ci-tick.service')) && prop('hunt-ci-tick.timer', 'LoadState') === 'not-found');

    // always running, with its output in the journal
    await create('hunt-ci-stay', 'echo here I am; exec sleep 600', { KeepAlive: true, RunAtLoad: true });
    let s = await row('hunt-ci-stay', r => r.pid);
    check('an always running job: pid', String(s?.pid), prop('hunt-ci-stay.service', 'MainPID'), 'systemctl show', String(s?.pid) === prop('hunt-ci-stay.service', 'MainPID'));
    const d = await until(async () => { const x = await act('detail', { id: s.id }); return x.stdout.includes('here I am') && x; });
    check('its details', d ? `journal, ${d.print.includes('active (running)') ? 'running' : d.print}` : 'nothing', 'journal, running', 'what it wrote', !!d?.print.includes('active (running)'));
    process.kill(s.pid, 'SIGKILL');
    const again = await row('hunt-ci-stay', r => r.pid && r.pid !== s.pid);
    check('killed, it comes back', again ? 'started again' : 'gone', 'started again', 'its new pid', !!again);
    check('a second job with its label', await no('create', { scheduler: 'systemd', label: 'hunt-ci-stay', command: 'true', schedule: { RunAtLoad: true } }), '400', 'expected', await no('create', { scheduler: 'systemd', label: 'hunt-ci-stay', command: 'true', schedule: { RunAtLoad: true } }) === '400');

    // from always running to a time: the old copy ends, or the timer would start nothing
    await act('save', { id: again.id, schedule: { StartCalendarInterval: at } });
    const stay = `${prop('hunt-ci-stay.service', 'ActiveState')}, ${user('is-active', 'hunt-ci-stay.timer')}`;
    check('moved from always running to daily', stay, 'inactive, active', 'systemctl show', stay === 'inactive, active');

    // moved to a time that passed today, after the timer was turned on; and to every minute, its last run longer ago
    await sleep(Math.max(0, 62000 - (Date.now() - due)));
    while (new Date().getSeconds() < 2 || new Date().getSeconds() > 40) await sleep(500);
    const past = new Date();
    for (const l of ['hunt-ci-due', 'hunt-ci-due-login']) await act('save', { id: (await row(l)).id, schedule: { StartCalendarInterval: { Hour: past.getHours(), Minute: past.getMinutes() }, ...(l.endsWith('login') && { RunAtLoad: true }) } });
    await act('save', { id: (await row('hunt-ci-due-every')).id, schedule: { StartInterval: 60 } });
    const saved = Date.now();
    await sleep(8000);
    const early = ['hunt-ci-due', 'hunt-ci-due-login', 'hunt-ci-due-every'].filter(ran);
    check('an edit runs nothing', early.join(' ') || 'none ran', 'none ran', 'a file each would make', !early.length);
    const tomorrow = new Date(past.getTime() + 864e5).toLocaleDateString('sv'), soon = prop('hunt-ci-due.timer', 'NextElapseUSecRealtime');
    check('it is next due', soon, `${tomorrow} at its time`, 'systemctl show', soon.includes(tomorrow));
    check('one that starts at login still does', user('is-enabled', 'hunt-ci-due-login.service'), 'enabled', 'systemctl is-enabled', user('is-enabled', 'hunt-ci-due-login.service') === 'enabled');
    const minute = await until(() => ran('hunt-ci-due-every') && Date.now() - saved, 75000);
    check('every minute, counted from the edit', minute ? `ran after ${Math.round(minute / 1000)} s` : 'never ran', 'after 60 s', 'the file', minute > 50000);

    // a job that starts at login and is running: a save and one that fails leave it running
    await create('hunt-ci-once', 'sleep 300', { RunAtLoad: true });
    await act('run', { id: (await row('hunt-ci-once')).id });
    const pid = () => prop('hunt-ci-once.service', 'MainPID');
    await until(() => pid() !== '0');
    const before = pid();
    await act('save', { id: (await row('hunt-ci-once', r => r.pid)).id, schedule: null, command: 'sleep 301' });
    await sleep(1000);
    check('a running one-shot, its command changed', pid(), before, 'its process id', before !== '0' && pid() === before);
    // a leftover that takes every time away from the timer: systemd refuses it
    const drop = file('hunt-ci-once.timer.d'), held = readFileSync(file('hunt-ci-once.service'), 'utf8');
    mkdirSync(drop, { recursive: true });
    writeFileSync(join(drop, 'none.conf'), '[Timer]\nOnCalendar=\n');
    const tell = async (name, body) => { try { return (await act(name, body)).message ?? 'done'; } catch (e) { return JSON.parse(e.message.replace(/^\S+ \d+ /, '')).error; } };
    const failed = await tell('save', { id: (await row('hunt-ci-once')).id, schedule: { StartCalendarInterval: at } });
    await sleep(1000);
    const same = `${pid()}, ${readFileSync(file('hunt-ci-once.service'), 'utf8') === held && !existsSync(file('hunt-ci-once.timer')) ? 'files as they were' : 'other files'}, ${user('is-enabled', 'hunt-ci-once.service')}`;
    check('and after a save that failed', `${/^Nothing was saved: systemd can't use hunt-ci-once.timer/.test(failed) ? 'not saved' : failed}, ${same}`, `not saved, ${before}, files as they were, enabled`, 'its process id', /^Nothing was saved: systemd can't use hunt-ci-once.timer/.test(failed) && same === `${before}, files as they were, enabled`);
    run('rm', ['-r', drop]);

    // one that takes longer to stop than Hunt waits: nothing is saved, and it comes back on
    made.push('hunt-ci-slow');
    const slow = `[Service]\nType=exec\nRestart=always\nTimeoutStopSec=16\nExecStart=/bin/sh -c "trap '' TERM; while :; do sleep 1; done"\n\n[Install]\nWantedBy=default.target\n`;
    writeFileSync(file('hunt-ci-slow.service'), slow);
    user('daemon-reload'); user('enable', '--now', 'hunt-ci-slow.service');
    const first = prop('hunt-ci-slow.service', 'MainPID');
    const late = await tell('save', { id: (await row('hunt-ci-slow', r => r.pid)).id, schedule: { StartCalendarInterval: at } });
    const back2 = await until(() => { const p = prop('hunt-ci-slow.service', 'MainPID'); return p !== '0' && p !== first && user('is-active', 'hunt-ci-slow.service') === 'active' && p; }, 40000);
    const slowNow = `${/^Nothing was saved/.test(late) ? 'not saved' : late}, ${back2 ? 'running again' : 'off'}, ${user('is-enabled', 'hunt-ci-slow.service')}, ${readFileSync(file('hunt-ci-slow.service'), 'utf8') === slow ? 'the same file' : 'another file'}`;
    check('one too slow to stop', slowNow, 'not saved, running again, enabled, the same file', 'systemctl', slowNow === 'not saved, running again, enabled, the same file');

    // turning a timer on: its service starts at login only if it did before
    made.push('hunt-ci-dormant', 'hunt-ci-wants');
    for (const [l, install] of [['dormant', '\n[Install]\nWantedBy=default.target\n'], ['wants', '']]) {
      writeFileSync(file(`hunt-ci-${l}.service`), `[Service]\nType=oneshot\nExecStart=/bin/true\n${install}`);
      writeFileSync(file(`hunt-ci-${l}.timer`), '[Timer]\nOnCalendar=monthly\n[Install]\nWantedBy=timers.target\n');
    }
    mkdirSync(file('default.target.wants'), { recursive: true });
    symlinkSync(file('hunt-ci-wants.service'), file('default.target.wants/hunt-ci-wants.service'));
    user('daemon-reload'); user('enable', '--now', 'hunt-ci-dormant.timer');
    for (const l of ['hunt-ci-dormant', 'hunt-ci-due-login']) { await act('toggle', { id: (await row(l)).id, enable: false }); await act('toggle', { id: (await row(l, r => !r.loaded)).id, enable: true }); }
    const logins = ['hunt-ci-dormant', 'hunt-ci-due-login'].map(l => `${user('is-active', `${l}.timer`)} ${user('is-enabled', `${l}.service`)}`).join(', ');
    check('timers off and on again: at login', logins, 'active disabled, active enabled', 'systemctl', logins === 'active disabled, active enabled');
    const byLink = `${await no('toggle', { id: (await row('hunt-ci-wants')).id, enable: true })}, ${lstatSync(file('default.target.wants/hunt-ci-wants.service'), { throwIfNoEntry: false }) ? 'still linked' : 'link gone'}`;
    check('turning on a timer whose service is linked by hand', byLink, '400, still linked', 'the link', byLink === '400, still linked');
    run('rm', ['-f', file('default.target.wants/hunt-ci-wants.service')]);

    // a new time clears how the last run ended, and the preview says it will
    await create('hunt-ci-exit', 'exit 3', { StartCalendarInterval: at });
    await act('run', { id: (await row('hunt-ci-exit')).id });
    const three = await row('hunt-ci-exit', r => r.lastExit === 3), hourly = { id: three.id, schedule: { StartCalendarInterval: { Minute: 20 } } };
    const says = (await act('preview', hourly)).text.split('\n')[0];
    await act('save', hourly);
    const now3 = await row('hunt-ci-exit', r => r.lastExit == null);
    check('a new time after a failed run', `${says}, ${now3 ? 'cleared' : 'still there'}`, '# Saving clears how its last run ended (exit 3), cleared', 'its row', says === '# Saving clears how its last run ended (exit 3)' && !!now3);
    // where Hunt looks for it on a systemd that has no `clean`
    const stamp = join(homedir(), '.local/share/systemd/timers/stamp-hunt-ci-exit.timer');
    check('the stamp of a timer', existsSync(stamp) ? 'there' : 'elsewhere', 'there', stamp.replace(homedir(), '~'), existsSync(stamp));

    // links in the folder are someone's own arrangement
    const dots = join(homedir(), 'hunt-ci-dots');
    mkdirSync(dots, { recursive: true });
    made.push('hunt-ci-link', 'hunt-ci-half');
    writeFileSync(join(dots, 'hunt-ci-link.service'), '[Service]\nExecStart=/bin/sleep 600\n[Install]\nWantedBy=default.target\n');
    writeFileSync(join(dots, 'hunt-ci-half.service'), '[Service]\nType=oneshot\nExecStart=/bin/true\n');
    writeFileSync(file('hunt-ci-half.timer'), '[Timer]\nOnCalendar=monthly\n[Install]\nWantedBy=timers.target\n');
    for (const l of ['link', 'half']) symlinkSync(join(dots, `hunt-ci-${l}.service`), file(`hunt-ci-${l}.service`));
    user('daemon-reload'); user('enable', '--now', 'hunt-ci-link.service', 'hunt-ci-half.timer');
    const kept2 = [];
    for (const l of ['hunt-ci-link', 'hunt-ci-half']) { const r = await row(l, x => x.loaded); kept2.push(await no('toggle', { id: r?.id, enable: false }), lstatSync(file(`${l}.service`), { throwIfNoEntry: false })?.isSymbolicLink() ? 'still linked' : 'link gone'); }
    check('disabling a linked unit, and a timer whose service is a link', kept2.join(', '), '403, still linked, 403, still linked', 'the links', kept2.join(', ') === '403, still linked, 403, still linked');

    // cron: one line changes, the rest stay as they were
    const tab = () => run('crontab', ['-l']) + '\n';
    await act('create', { scheduler: 'cron', command: 'date +%F', schedule: '*/5 * * * *' });
    check('a cron line added', tab() === `${cron0}*/5 * * * * date +\\%F\n` ? 'after the others' : tab(), 'after the others', 'crontab -l', tab() === `${cron0}*/5 * * * * date +\\%F\n`);
    let c = await until(() => rows.find(r => r.kind === 'cron' && r.program === 'date +%F'));
    await act('toggle', { id: c.id, enable: false });
    c = await until(() => rows.find(r => r.kind === 'cron' && r.program === 'date +%F' && r.loaded === false));
    check('disabled', tab().split('\n')[3], '#hunt-off# */5 * * * * date +\\%F', 'crontab -l', tab().split('\n')[3] === '#hunt-off# */5 * * * * date +\\%F');
    await act('delete', { id: c.id });
    check('and deleted', tab() === cron0 ? 'the crontab as it was' : tab(), 'the crontab as it was', 'crontab -l', tab() === cron0);

    // no cron running: the lines are still on, and marked
    run('sudo', ['systemctl', 'stop', 'cron.service']);
    const mine = await until(async () => { await no('toggle', { id: 'none', enable: true }); await sleep(700); const r = rows.find(x => x.kind === 'cron'); return r?.idle && r; });
    check('with no cron running', `${mine ? `on: ${mine.loaded}, marked` : 'not marked'}, ${schedulers.join(' ')}`, 'on: true, marked, systemd', 'expected', mine?.loaded === true && schedulers.join(' ') === 'systemd');
    await page.click('#tabs [data-tab="jobs"]', 2500);
    const chip = await page.run(`[...document.querySelectorAll('.job-row')].find(r => r.innerText.includes('mine 100'))?.querySelector('.chip-idle')?.textContent`);
    check('in the page', chip ?? 'nothing', 'not running', 'expected', chip === 'not running');
    run('sudo', ['systemctl', 'start', 'cron.service']);
    await until(async () => { await no('toggle', { id: 'none', enable: true }); await sleep(700); return schedulers.includes('cron'); });

    // the folder clean only takes what is old and yours to clean
    const clean = join(homedir(), 'Downloads/hunt-ci');
    run('mkdir', ['-p', clean]); run('touch', [join(clean, 'new')]);
    const dry = await act('dryrun', { clean: { cleaners: [], dir: '~/Downloads/hunt-ci', days: 1 } });
    check('a folder clean: new files, and another folder', `${dry.count}, ${await no('dryrun', { clean: { cleaners: [], dir: '~/.config', days: 1 } })}`, '0, 403', 'expected', dry.count === 0 && await no('dryrun', { clean: { cleaners: [], dir: '~/.config', days: 1 } }) === '403');

    // the form: a job made by hand, its preview the files that are written
    await page.click('#tabs [data-tab="jobs"]', 2500);
    await page.picture('jobs');
    await page.click('.jobs-sys input', 1000);
    await page.picture('jobs-system');
    await page.click('.jobs-sys input', 500);
    await page.click('#viewTools .madd-icon', 1500);
    await page.picture('jobs-templates');
    await page.click('.jc-card[data-tpl="custom"]', 800);
    await page.run(`(() => { const i = document.querySelector('.jc [name=command]'); i.value = 'echo "from the page"'; i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await sleep(600);
    await page.click('.jc [data-next]', 800);
    await page.picture('jobs-schedule');
    await page.click('.jc [data-next]', 800);
    await page.run(`(() => { const i = document.querySelector('.jc [name=label]'); i.value = 'hunt-ci-page'; i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    made.push('hunt-ci-page');
    await page.click('.jc [data-preview]', 1500);
    const preview = await page.run(`document.querySelector('.jc-prev pre').textContent`);
    await page.picture('jobs-preview');
    await page.click('.jc [data-create]', 2500);
    const written = ['timer', 'service'].map(x => existsSync(file(`hunt-ci-page.${x}`)) ? `# ~/.config/systemd/user/hunt-ci-page.${x}\n${readFileSync(file(`hunt-ci-page.${x}`), 'utf8')}` : 'missing').join('\n');
    check('in the page: the preview', preview === written ? 'the files as written' : preview, preview === written ? 'the files as written' : written, 'the files', preview === written);
    const shown = await until(() => page.run(`document.querySelector('.job-row.job-flash, .job-row')?.innerText.includes('') && [...document.querySelectorAll('.job-row')].map(r => r.innerText).find(t => t.includes('hunt-ci-page'))`));
    check('in the page: its row', shown?.replace(/\s+/g, ' ') ?? 'missing', 'Daily at 09:00', 'expected', !!shown?.includes('Daily at 09:00'));
    await page.run(`[...document.querySelectorAll('.job-row')].find(t => t.innerText.includes('hunt-ci-page')).click()`);
    await sleep(2000);
    await page.picture('jobs-detail');

    // a unit written by hand, its schedule changed in the form: everything else stays as it was
    const byHand = '[Unit]\nDescription=By hand\n\n[Service]\nType=notify\nTimeoutStartSec=300\nEnvironment=PATH=%h/bin:/usr/bin\nEnvironment=LANG=C\nExecStart=/bin/sh -c "run it"\n';
    const byHandTimer = '# mine\n[Timer]\nPersistent=true\nOnCalendar=*-*-* 03:07:00\nRandomizedDelaySec=5\n\n[Install]\nWantedBy=timers.target\n';
    made.push('hunt-ci-hand');
    writeFileSync(file('hunt-ci-hand.service'), byHand); writeFileSync(file('hunt-ci-hand.timer'), byHandTimer);
    user('daemon-reload'); user('enable', '--now', 'hunt-ci-hand.timer');
    const hand = await row('hunt-ci-hand', r => r.loaded);
    const edit = async change => {
      await page.run(`HuntViews.jobs.edit(${JSON.stringify(hand.id)})`); await sleep(1500);
      await page.run(change); await sleep(400);
      for (let i = 0; i < 2; i++) await page.click('.jc [data-next]', 600);
      await page.click('.jc [data-preview]', 1500);
      const text = await page.run(`document.querySelector('.jc-prev pre').textContent`);
      await page.picture('jobs-edit');
      await page.click('.jc [data-create]', 2500);
      return text;
    };
    const both = () => ['timer', 'service'].map(x => `# ~/.config/systemd/user/hunt-ci-hand.${x}\n${readFileSync(file(`hunt-ci-hand.${x}`), 'utf8')}`).join('\n');
    const said2 = await edit(`(() => { const i = document.querySelector('.jc [name=time]'); i.value = '04:08'; i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    const service = readFileSync(file('hunt-ci-hand.service'), 'utf8'), timer = readFileSync(file('hunt-ci-hand.timer'), 'utf8');
    check('in the page: a new time, the service file', service === byHand ? 'as it was' : service, 'as it was', 'the whole file', service === byHand);
    check('in the page: a new time, the timer file', timer === byHandTimer.replace('03:07', '04:08') ? 'only the time' : timer, 'only the time', 'the whole file', timer === byHandTimer.replace('03:07', '04:08'));
    check('in the page: and its preview', said2 === both() ? 'the files as written' : said2, 'the files as written', 'the files', said2 === both());
    // one of its variables holds %h, so none of them can be changed here
    const why = await edit(`(() => { document.querySelector('.jc [data-addenv]').click(); const r = document.querySelector('.jc-envrow:last-child'); r.querySelector('[data-ek]').value = 'FOO'; const v = r.querySelector('[data-ev]'); v.value = '1'; v.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    const shownErr = await page.run(`document.querySelector('.jc .job-form-err')?.textContent`);
    check('in the page: a new variable', `${/%h\/bin/.test(why) && /%h\/bin/.test(shownErr) ? 'refused, with the line' : `${why} / ${shownErr}`}, ${readFileSync(file('hunt-ci-hand.service'), 'utf8') === byHand ? 'file as it was' : 'file changed'}`, 'refused, with the line, file as it was', 'the file', /%h\/bin/.test(why) && /%h\/bin/.test(shownErr) && readFileSync(file('hunt-ci-hand.service'), 'utf8') === byHand);
    await page.click('.jc [data-close]', 800);
    // the backup of that edit, put back by hand
    const last = readdirSync(join(data, 'jobs-backup')).filter(f => f.startsWith('systemd.hunt-ci-hand.timer.')).sort().at(-1);
    copyFileSync(join(data, 'jobs-backup', last), file('hunt-ci-hand.timer'));
    user('daemon-reload');
    const old = `${readFileSync(file('hunt-ci-hand.timer'), 'utf8') === byHandTimer ? 'the file as it was' : 'another file'}, ${prop('hunt-ci-hand.timer', 'LoadState')}, ${prop('hunt-ci-hand.timer', 'TimersCalendar').match(/OnCalendar=[^;]*[0-9]/)?.[0]}`;
    check('a backup put back', old, 'the file as it was, loaded, OnCalendar=*-*-* 03:07:00', 'systemctl show', old === 'the file as it was, loaded, OnCalendar=*-*-* 03:07:00');
    const { errors } = page;
    check('script errors in the Jobs tab', errors.join(' | ') || 'none', 'none', 'expected', !errors.length);
  } finally {
    ws.close();
    for (const l of made) { user('disable', '--now', `${l}.timer`); user('stop', `${l}.service`); for (const x of ['timer', 'service']) run('rm', ['-f', file(`${l}.${x}`)]); }
    user('daemon-reload');
    run('crontab', ['-r']);
    run('sudo', ['systemctl', 'start', 'cron.service']);
  }
}
