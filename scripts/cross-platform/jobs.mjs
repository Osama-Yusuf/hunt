// Linux: what Hunt says about systemd and cron against their own tools, and jobs made, changed and deleted from it.
// Changes the crontab and ~/.config/systemd/user, so it only runs on GitHub's machines.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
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
    // list-timers leaves "activates" empty for a timer that isn't running: ask the unit itself
    const timers = JSON.parse(run('systemctl', ['list-timers', '--all', '-o', 'json']) || '[]').filter(t => t.unit).map(t => `${t.unit} ${run('systemctl', ['show', '-p', 'Unit', '--value', t.unit])}`).sort();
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
    const errors = await page.errors();
    check('script errors in the Jobs tab', errors.join(' | ') || 'none', 'none', 'expected', !errors.length);
  } finally {
    ws.close();
    for (const l of made) { user('disable', '--now', `${l}.timer`); user('stop', `${l}.service`); for (const x of ['timer', 'service']) run('rm', ['-f', file(`${l}.${x}`)]); }
    user('daemon-reload');
    run('crontab', ['-r']);
  }
}
