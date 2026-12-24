const test = require('node:test');
const assert = require('node:assert/strict');
// dashboard.js's esc, which the row menus use
globalThis.esc = s => String(s).replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
const { loadDashboardView } = require('./helpers/dashboard');
const jobsView = loadDashboardView(require.resolve('../public/js/views/jobs.js'));
const { schedule, menuHTML, scoped, filtersFor } = jobsView;

test('launchd schedules read as plain English', () => {
  assert.equal(schedule({ calendar: { Hour: 3, Minute: 0 } }), 'Daily at 03:00');
  assert.equal(schedule({ calendar: { Weekday: 1, Hour: 9, Minute: 30 } }), 'Every Monday at 09:30');
  assert.equal(schedule({ calendar: { Minute: 15 } }), 'Hourly at :15');
  assert.equal(schedule({ calendar: { Hour: 3 } }), 'Every minute 03:00\u201303:59');
  assert.equal(schedule({ calendar: {} }), 'Every minute');
  assert.equal(schedule({ calendar: { Day: 1, Weekday: 1, Hour: 8, Minute: 0 } }), 'On day 1 or any Monday of the month at 08:00');
  assert.equal(schedule({ calendar: { Weekday: 1, Month: 6, Hour: 8, Minute: 0 } }), 'Every Monday in month 6 at 08:00');
  assert.equal(schedule({ calendar: { Day: 1, Weekday: 1, Month: 6, Hour: 8, Minute: 0 } }), 'On day 1 or any Monday in month 6 at 08:00');
  assert.equal(schedule({ calendar: { Weekday: 0 } }), 'Every Sunday every minute');
  assert.equal(schedule({ calendar: { Day: 1, Hour: 0, Minute: 5 } }), 'Day 1 of every month at 00:05');
  assert.equal(schedule({ interval: 900 }), 'Every 15 minutes');
  assert.equal(schedule({ interval: 3600 }), 'Every hour');
  assert.equal(schedule({ interval: 45 }), 'Every 45 seconds');
  assert.equal(schedule({ runAtLoad: true, keepAlive: true }), 'Always running · At login');
  assert.equal(schedule({ runAtLoad: true }, 'daemon'), 'At boot');
  assert.equal(schedule({}), 'On demand');
});

test('cron lines read as plain English', () => {
  assert.equal(schedule({ cron: '@daily' }), 'Daily');
  assert.equal(schedule({ cron: '*/7 * * * *' }), 'Hourly at minutes 0, 7, 14, 21, 28, 35, 42, 49, 56');
  assert.equal(schedule({ cron: '*/5 * * * *' }), 'Every 5 minutes');
  assert.equal(schedule({ cron: '30 9 * * 1-5' }), 'Weekdays at 09:30');
  assert.equal(schedule({ cron: '0 18 * * 5' }), 'Every Friday at 18:00');
  assert.equal(schedule({ cron: '0 0 1,15 * *' }), 'cron 0 0 1,15 * *');
});

const { toSchedule, fromSchedule } = jobsView;

test('form presets map to plist keys and cron expressions', () => {
  const cases = [
    [{ kind: 'minutes', n: '15' }, { StartInterval: 900 }, '*/15 * * * *'],
    [{ kind: 'hours', n: '1', minute: '5' }, { StartCalendarInterval: { Minute: 5 } }, '5 * * * *'],
    [{ kind: 'daily', time: '03:30' }, { StartCalendarInterval: { Hour: 3, Minute: 30 } }, '30 3 * * *'],
    [{ kind: 'weekly', weekday: '1', time: '09:00' }, { StartCalendarInterval: { Weekday: 1, Hour: 9, Minute: 0 } }, '0 9 * * 1'],
    [{ kind: 'login' }, { RunAtLoad: true }, null],
    [{ kind: 'boot' }, null, '@reboot'],
    [{ kind: 'cron', expr: ' 0 4 * * 1-5 ' }, null, '0 4 * * 1-5'],
  ];
  for (const [p, plist, cron] of cases) {
    assert.deepEqual(toSchedule(p, 'launchd'), plist, p.kind);
    assert.equal(toSchedule(p, 'cron'), cron, p.kind);
  }
});

test('a row prefills the form, round-tripping through toSchedule', () => {
  assert.deepEqual(fromSchedule({ kind: 'launchd', schedule: { interval: 900 } }), { kind: 'minutes', n: 15 });
  assert.deepEqual(fromSchedule({ kind: 'launchd', schedule: { calendar: { Weekday: 1, Hour: 9, Minute: 0 } } }), { kind: 'weekly', days: [1], time: '09:00' });
  assert.deepEqual(toSchedule(fromSchedule({ kind: 'launchd', schedule: { calendar: { Hour: 3, Minute: 5 } } }), 'launchd'), { StartCalendarInterval: { Hour: 3, Minute: 5 } });
  assert.deepEqual(fromSchedule({ kind: 'launchd', schedule: { runAtLoad: true } }), { kind: 'login' });
  assert.deepEqual(fromSchedule({ kind: 'cron', schedule: { cron: '@daily' } }), { kind: 'cron', expr: '@daily' });
  assert.equal(fromSchedule({ kind: 'launchd', schedule: { interval: 45 } }).kind, 'keep');
  assert.equal(fromSchedule({ kind: 'launchd', schedule: { runAtLoad: true, keepAlive: true } }).kind, 'keepalive');
  assert.equal(fromSchedule({ kind: 'launchd', schedule: { keepAlive: { SuccessfulExit: false } } }).kind, 'keep');
});

test('cron Every N only takes even steps', () => {
  assert.equal(toSchedule({ kind: 'minutes', n: '45' }, 'cron'), null);
  assert.equal(toSchedule({ kind: 'minutes', n: '120' }, 'cron'), '0 */2 * * *');
  assert.equal(toSchedule({ kind: 'minutes', n: '300' }, 'cron'), null);
  assert.deepEqual(toSchedule({ kind: 'minutes', n: '45' }, 'launchd'), { StartInterval: 2700 });
});

const { commandOf } = jobsView;
test('the command box edits only what Hunt wrote', () => {
  assert.deepEqual(commandOf({ kind: 'launchd', args: ['/bin/sh', '-c', 'echo "a b" | tee x'] }), { text: 'echo "a b" | tee x', editable: true });
  assert.deepEqual(commandOf({ kind: 'launchd', args: ['/usr/bin/rsync', '-a', '/my dir', "it's"] }), { text: "/usr/bin/rsync -a '/my dir' 'it'\\''s'", editable: false });
  assert.equal(commandOf({ kind: 'launchd', hasProgram: true, args: ['/bin/sh', '-c', 'x'] }).editable, false);
  assert.deepEqual(commandOf({ kind: 'cron', program: 'date +%F' }), { text: 'date +%F', editable: true });
});

const { presetsFor } = jobsView;
test('each scheduler offers its own presets', () => {
  assert.deepEqual(presetsFor('cron'), ['minutes', 'hours', 'daily', 'weekly', 'monthly', 'boot', 'cron']);
  assert.deepEqual(presetsFor('launchd'), ['minutes', 'hours', 'daily', 'weekly', 'monthly', 'login', 'keepalive']);
  assert.deepEqual(fromSchedule({ kind: 'launchd', schedule: { interval: 90000 } }), { kind: 'hours', n: 25 });
  assert.deepEqual(fromSchedule({ kind: 'launchd', schedule: { interval: 7200 } }), { kind: 'hours', n: 2 });
});

const { formHTML } = jobsView;
test('the label pattern renders as a valid regex', () => {
  const html = formHTML(null, ['launchd', 'cron']);
  const pat = html.match(/pattern="([^"]+)"/)[1];
  assert.equal(pat, '[A-Za-z0-9._\\-]+');
  const re = new RegExp(`^(?:${pat})$`, 'v');
  assert.ok(re.test('com.me-x_1') && !re.test('a b') && !re.test('a/b'));
  assert.match(html, /name="scheduler" value="launchd" checked/);
  assert.match(html, / novalidate /);
  assert.doesNotMatch(formHTML(null, ['launchd']), /name="scheduler"/, 'no scheduler choice without crontab');
});

test('job row menus: your jobs can change, system ones only copy and reveal', () => {
  const labels = h => [...h.matchAll(/<button[^>]*>([^<]+)<\/button>/g)].map(m => m[1]).filter(l => l !== '⋯');
  const user = { id: 'u', kind: 'launchd', scope: 'user', label: 'com.me.x', loaded: true, path: '/Users/me/Library/LaunchAgents/com.me.x.plist', program: '/bin/sh', args: ['/bin/sh', '-c', 'echo hi'] };
  assert.deepEqual(labels(menuHTML(user, 0)), ['Edit', 'Disable', 'Run now', 'Show plist in Finder', 'Copy label', 'Copy command', 'Delete', 'Hide']);
  const sys = { id: 's', kind: 'launchd', scope: 'daemon', label: 'com.apple.y', path: '/System/Library/LaunchDaemons/com.apple.y.plist', program: '/usr/libexec/y', args: [] };
  assert.deepEqual(labels(menuHTML(sys, 1)), ['Show plist in Finder', 'Copy label', 'Copy command', 'Hide']);
  assert.match(menuHTML({ ...user, loaded: false }, 2), />Enable</);
  for (const loaded of [true, false]) {
    const pending = { ...user, loaded, pendingHandoff: true };
    assert.deepEqual(labels(menuHTML(pending, 0)), ['Show plist in Finder', 'Copy label', 'Copy command', 'Hide']);
    assert.match(jobsView.rowHTML(pending, 0), />rename pending</);
  }
});

test('jobs default to your own; the system toggle brings the rest back', () => {
  const all = [{ kind: 'launchd', scope: 'user' }, { kind: 'cron' }, { kind: 'launchd', scope: 'user', app: true }, { kind: 'launchd', scope: 'system-agent' }, { kind: 'launchd', scope: 'daemon' }];
  assert.equal(scoped(all, false).length, 2, 'Mine and Cron only: app jobs hide by default');
  assert.equal(scoped(all, true).length, 5);
  assert.deepEqual(filtersFor(false).map(f => f[1]), ['All', 'Mine', 'Cron']);
  assert.deepEqual(filtersFor(true).map(f => f[0]), ['all', 'user', 'app', 'system-agent', 'daemon', 'cron']);
});

test('an app job reads App and stays editable like a user job', () => {
  const app = { id: 'a', kind: 'launchd', scope: 'user', app: true, label: 'com.google.keystone', loaded: true, path: '/Users/me/Library/LaunchAgents/k.plist', program: '/x', args: [] };
  assert.match(menuHTML(app, 0), />Edit</);
});

test("a job id with a quote can't break out of its onclick", () => {
  const h = menuHTML({ id: "x'y", kind: 'cron', label: 'l', program: 'p' }, 0);
  assert.match(h, /onclick="HuntViews\.jobs\.edit\(this\.dataset\.id\)" data-id="x&#39;y"/);
});

test('bulk leaves app jobs out unless only app jobs are picked', () => {
  const { bulk } = jobsView;
  const mine = { id: 'm', kind: 'launchd', scope: 'user', loaded: false }, app = { id: 'a', kind: 'launchd', scope: 'user', app: true, loaded: true };
  const labels = items => bulk(items.map(raw => ({ raw }))).map(a => a.label);
  assert.ok(!labels([mine, app]).includes('Disable'), 'the app job is not swept in');
  assert.ok(labels([app]).includes('Disable'));
});

test('an app job reads App in its chip and in the selection facts', () => {
  const { rowHTML, pick } = jobsView;
  const app = { id: 'g', kind: 'launchd', scope: 'user', app: true, label: 'com.google.x', program: '/x', schedule: {} };
  global.Hunt = { sourceData: { jobs: { jobs: [app] } } };
  try {
    assert.match(rowHTML(app, 0), /<span class="chip chip-mux">App<\/span>/);
    assert.equal(pick('g').facts.kind, 'App');
  } finally { delete global.Hunt; }
});

const J = jobsView;
const at = (y, mo, d, h = 0, mi = 0) => new Date(y, mo - 1, d, h, mi);
const stamp = d => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;

test('next runs: daily, weekly days, every N hours, monthly on day 31', () => {
  const from = at(2026, 1, 30, 10, 0); // a Friday
  assert.deepEqual(J.nextRuns({ kind: 'daily', time: '09:00' }, from).map(stamp), ['2026-01-31 09:00', '2026-02-01 09:00', '2026-02-02 09:00']);
  assert.deepEqual(J.nextRuns({ kind: 'daily', time: '10:30' }, from).map(stamp)[0], '2026-01-30 10:30', 'later today counts');
  assert.deepEqual(J.nextRuns({ kind: 'weekly', days: [1, 3], time: '08:00' }, from).map(stamp), ['2026-02-02 08:00', '2026-02-04 08:00', '2026-02-09 08:00']);
  assert.deepEqual(J.nextRuns({ kind: 'weekly', days: [], time: '08:00' }, from), []);
  assert.deepEqual(J.nextRuns({ kind: 'hours', n: 6, minute: 15 }, from).map(stamp), ['2026-01-30 12:15', '2026-01-30 18:15', '2026-01-31 00:15']);
  assert.deepEqual(J.nextRuns({ kind: 'hours', n: 1, minute: 0 }, from).map(stamp), ['2026-01-30 11:00', '2026-01-30 12:00', '2026-01-30 13:00']);
  assert.deepEqual(J.nextRuns({ kind: 'hours', n: 5 }, from).map(stamp), ['2026-01-30 15:00', '2026-01-30 20:00', '2026-01-31 01:00'], '5 does not divide 24: an interval');
  assert.deepEqual(J.nextRuns({ kind: 'monthly', day: 31, time: '03:00' }, from).map(stamp), ['2026-01-31 03:00', '2026-03-31 03:00', '2026-05-31 03:00'], 'months without a 31st are skipped');
  assert.deepEqual(J.nextRuns({ kind: 'monthly', day: 29, time: '03:00' }, at(2027, 1, 30)).map(stamp)[0], '2027-03-29 03:00', 'no Feb 29 in 2027');
  assert.deepEqual(J.nextRuns({ kind: 'minutes', n: 15 }, from).map(stamp), ['2026-01-30 10:15', '2026-01-30 10:30', '2026-01-30 10:45']);
  assert.deepEqual(J.nextRuns({ kind: 'login' }, from), []);
  assert.deepEqual(J.nextRuns({ kind: 'minutes', n: 15 }, at(2026, 1, 30, 10, 7), 3, 'cron').map(stamp), ['2026-01-30 10:15', '2026-01-30 10:30', '2026-01-30 10:45'], 'cron */15 is on the clock');
  assert.deepEqual(J.nextRuns({ kind: 'minutes', n: 120 }, from, 2, 'cron').map(stamp), ['2026-01-30 12:00', '2026-01-30 14:00']);
  assert.deepEqual(J.nextRuns({ kind: 'minutes', n: 45 }, from, 3, 'cron'), []);
});

test('next runs across a clock change are the ones the clock really shows', () => {
  const zone = process.env.TZ, iso = d => d.toISOString().slice(0, 16);
  try {
    process.env.TZ = 'America/New_York';
    const half = { kind: 'hours', n: 1, minute: 30 };
    // 8 March 2026: 02:00 to 03:00 never happens
    assert.deepEqual(J.nextRuns(half, new Date('2026-03-08T06:00Z')).map(iso), ['2026-03-08T06:30', '2026-03-08T07:30', '2026-03-08T08:30'], '01:30, 03:30, 04:30');
    // 1 November 2026: 01:00 to 02:00 happens twice
    assert.deepEqual(J.nextRuns({ kind: 'minutes', n: 30 }, new Date('2026-11-01T05:10Z'), 3, 'cron').map(iso), ['2026-11-01T05:30', '2026-11-01T06:00', '2026-11-01T06:30'], '01:30, then 01:00 and 01:30 again');
    assert.deepEqual(J.nextRuns({ kind: 'daily', time: '09:00' }, new Date('2026-03-07T15:00Z'), 1).map(iso), ['2026-03-08T13:00']);
    process.env.TZ = 'Asia/Kolkata';
    assert.deepEqual(J.nextRuns({ kind: 'hours', n: 12, minute: 0 }, new Date('2026-03-08T00:00Z'), 2).map(iso), ['2026-03-08T06:30', '2026-03-08T18:30']);
  } finally { if (zone === undefined) delete process.env.TZ; else process.env.TZ = zone; }
});

test('schedules read back in plain words', () => {
  assert.equal(J.summary({ kind: 'weekly', days: [1, 2, 3, 4, 5], time: '09:00' }), 'Every weekday at 09:00');
  assert.equal(J.summary({ kind: 'weekly', days: [1, 3], time: '09:00' }), 'Every Mon, Wed at 09:00');
  assert.equal(J.summary({ kind: 'weekly', days: [0], time: '10:00' }), 'Every Sunday at 10:00');
  assert.equal(J.summary({ kind: 'hours', n: 2, minute: 5 }), 'Every 2 hours at :05');
  assert.match(J.summary({ kind: 'monthly', day: 31, time: '03:00' }), /^Monthly on day 31 at 03:00 \(months without/);
});

test('the new kinds map to plist keys and cron, and come back', () => {
  const cases = [
    [{ kind: 'hours', n: '6', minute: '15' }, { StartCalendarInterval: [0, 6, 12, 18].map(h => ({ Hour: h, Minute: 15 })) }, '15 */6 * * *'],
    [{ kind: 'hours', n: '1', minute: '0' }, { StartCalendarInterval: { Minute: 0 } }, '0 * * * *'],
    [{ kind: 'hours', n: '5' }, { StartInterval: 18000 }, null],
    [{ kind: 'weekly', days: ['1', '3'], time: '09:00' }, { StartCalendarInterval: [{ Weekday: 1, Hour: 9, Minute: 0 }, { Weekday: 3, Hour: 9, Minute: 0 }] }, '0 9 * * 1,3'],
    [{ kind: 'weekly', days: [], time: '09:00' }, null, null],
    [{ kind: 'monthly', day: '31', time: '03:05' }, { StartCalendarInterval: { Day: 31, Hour: 3, Minute: 5 } }, '5 3 31 * *'],
    [{ kind: 'keepalive' }, { KeepAlive: true, RunAtLoad: true }, null],
  ];
  for (const [p, plist, cron] of cases) {
    assert.deepEqual(J.toSchedule(p, 'launchd'), plist, p.kind + p.n);
    assert.equal(J.toSchedule(p, 'cron'), cron, p.kind + p.n);
  }
  const back = s => J.fromSchedule({ kind: 'launchd', schedule: s });
  assert.deepEqual(back({ calendar: [1, 3].map(d => ({ Weekday: d, Hour: 9, Minute: 0 })) }), { kind: 'weekly', days: [1, 3], time: '09:00' });
  assert.deepEqual(back({ calendar: [0, 6, 12, 18].map(h => ({ Hour: h, Minute: 15 })) }), { kind: 'hours', n: 6, minute: 15 });
  assert.deepEqual(back({ calendar: { Day: 31, Hour: 3, Minute: 5 } }), { kind: 'monthly', day: 31, time: '03:05' });
  assert.deepEqual(back({ calendar: { Weekday: 7, Hour: 9, Minute: 0 } }), { kind: 'weekly', days: [0], time: '09:00' }, 'launchd 7 is Sunday');
  assert.deepEqual(back({ calendar: { Hour: 3, Minute: 0 }, runAtLoad: true }), { kind: 'daily', time: '03:00', runAtLoad: true });
  const cronBack = e => J.fromSchedule({ kind: 'cron', schedule: { cron: e } });
  assert.deepEqual(cronBack('0 9 * * 1,3'), { kind: 'weekly', days: [1, 3], time: '09:00' });
  assert.deepEqual(cronBack('5 3 31 * *'), { kind: 'monthly', day: 31, time: '03:05' });
  assert.deepEqual(cronBack('15 */6 * * *'), { kind: 'hours', n: 6, minute: 15 });
  assert.deepEqual(cronBack('0 0 1,15 * *'), { kind: 'cron', expr: '0 0 1,15 * *' });
});

test('a label comes from the command and is checked inline', () => {
  assert.equal(J.slug('pnpm store prune'), 'dev.hunt.pnpm-prune');
  assert.equal(J.slug('/opt/homebrew/bin/brew cleanup -s'), 'dev.hunt.brew-cleanup');
  assert.equal(J.slug('npm cache clean --force'), 'dev.hunt.npm-clean');
  assert.equal(J.slug("/usr/bin/find '/Users/me/Downloads' -mindepth 1 -mtime +30 -delete"), 'dev.hunt.find-downloads');
  assert.equal(J.slug('PATH=/x:$PATH ~/bin/Sync Notes.sh'), 'dev.hunt.sync-notes-sh');
  assert.equal(J.slug(''), 'dev.hunt.job');
  assert.equal(J.slug('echo'), 'dev.hunt.echo');
  assert.equal(J.labelError('', []), 'Give it a label');
  assert.match(J.labelError('a b', []), /Letters/);
  assert.equal(J.labelError('dev.hunt.x', ['dev.hunt.x']), 'A job with that label exists');
  assert.equal(J.labelError('dev.hunt.x', []), '');
  assert.equal(J.uniqueLabel('a', ['a', 'a-2']), 'a-3');
});

test('cleaners show only when their tool is installed; storage rows map to them', () => {
  const probe = { tools: { pnpm: '/opt/homebrew/bin/pnpm', docker: '/usr/local/bin/docker' }, xcode: false };
  assert.deepEqual(J.cleanersFor(probe).map(c => c.id), ['pnpm', 'docker']);
  assert.deepEqual(J.cleanersFor({ tools: {}, xcode: true }).map(c => c.id), ['xcode']);
  assert.equal(J.cleanerForStorage('cache:pnpm'), 'pnpm');
  assert.equal(J.cleanerForStorage('derived:MyApp-abc'), 'xcode');
  assert.equal(J.cleanerForStorage('cache:cargo'), null);
  assert.equal(J.TEMPLATES.clean.sched.kind, 'weekly', 'cleaning defaults to weekly');
  assert.equal(J.TEMPLATES.backup.build({ tool: 'rsync', from: '~/Documents', to: '/Volumes/B/Docs' }, probe), '/usr/bin/rsync -a "$HOME/Documents/" /Volumes/B/Docs/');
});

test('the preview is the plist or crontab line that gets written', () => {
  const d = J.plistOf({ label: 'dev.hunt.x', command: 'echo "a" & b', schedule: { StartCalendarInterval: { Hour: 9, Minute: 0 } }, log: '~/Library/Logs/Hunt/x.log', env: { PATH: '/usr/bin' }, timeout: 30 }, '/Users/me');
  assert.deepEqual(d.ProgramArguments, ['/usr/bin/perl', '-e', 'alarm shift; exec @ARGV', '30', '/bin/sh', '-c', 'echo "a" & b']);
  assert.equal(d.StandardOutPath, '/Users/me/Library/Logs/Hunt/x.log');
  const xml = J.plistXML(d);
  assert.match(xml, /<key>Hour<\/key>\n\t\t<integer>9<\/integer>/);
  assert.match(xml, /<string>echo &#34;a&#34; &#38; b<\/string>/);
  assert.equal(J.cronLine('0 9 * * *', 'date +%F'), '0 9 * * * date +\\%F');
  assert.deepEqual(J.commandOf({ kind: 'launchd', args: d.ProgramArguments }), { text: 'echo "a" & b', editable: true, timeout: 30 });
});

test('review fixes: every kind is rendered, restic needs a password file, cleaners need their tool', () => {
  const h = J.formHTML(null, ['launchd', 'cron']);
  for (const k of ['cron', 'boot', 'login', 'keepalive']) assert.match(h, new RegExp(`data-k="${k}"`), k);
  assert.match(J.TEMPLATES.backup.build({ tool: 'restic', from: '~/a', to: '~/b' }, { tools: { restic: '/opt/homebrew/bin/restic' } }), /--password-file "\$HOME\/.config\/restic\/password"/);
});

test('an edit that leaves the schedule alone keeps StartInterval', () => {
  const job = { kind: 'launchd', schedule: { interval: 7200 } };
  const v = J.fromSchedule(job);
  assert.equal(J.scheduleToSend(v, 'launchd', { edit: true, touched: false }), null, 'nothing sent: the plist keeps StartInterval 7200');
  assert.deepEqual(J.scheduleToSend({ ...v, kind: 'minutes', n: 120 }, 'launchd', { edit: true, touched: true }), { StartInterval: 7200 });
  assert.deepEqual(J.scheduleToSend({ kind: 'daily', time: '09:00', runAtLoad: 'on' }, 'launchd'), { StartCalendarInterval: { Hour: 9, Minute: 0 }, RunAtLoad: true });
});

test('clean labels and Storage size hints (the command itself is built server side)', () => {
  assert.equal(J.TEMPLATES.clean.label({ cleaners: ['pnpm', 'folder'] }), 'dev.hunt.clean-caches');
  assert.equal(J.TEMPLATES.clean.label({ cleaners: ['brew'] }), 'dev.hunt.clean-brew');
  assert.deepEqual(J.cleanerSizes([{ id: 'cache:pnpm', size: 5 }, { id: 'derived:A', size: 2 }, { id: 'derived:B', size: 3 }, { id: 'cache:cargo', size: 9 }]), { pnpm: 5, xcode: 5 });
});

test('each step gates Next with a reason, and Create checks them all', () => {
  const base = { tpl: 'custom', command: 'echo hi', editable: true, scheduler: 'launchd', edit: false, taken: ['dev.hunt.x'],
    v: { kind: 'daily', time: '09:00', n: 15, minute: 0, day: 1, days: [1], label: 'dev.hunt.y', timeout: 0 } };
  const s = o => ({ ...base, ...o, v: { ...base.v, ...(o.v || {}) } });
  assert.equal(J.stepError('what', base), '');
  assert.equal(J.stepError('pick', base), 'Pick a template', 'a new job leaves Template only once one is picked');
  assert.equal(J.stepError('pick', s({ picked: true })), '');
  assert.equal(J.stepError('pick', s({ edit: true })), '');
  assert.equal(J.stepError('what', s({ tpl: 'clean', v: { cleaners: ['npm'] }, buildErr: 'Hunt won’t schedule a clean of that folder' })), 'Hunt won’t schedule a clean of that folder', 'the server refusal holds Next');
  assert.equal(J.stepError('what', s({ command: ' ' })), 'Type a command');
  assert.equal(J.stepError('what', s({ tpl: 'clean', v: { cleaners: [] } })), 'Pick at least one thing to clean');
  assert.equal(J.stepError('what', s({ tpl: 'clean', v: { cleaners: ['folder'], dir: '', older: 30 } })), 'Pick the folder to clean');
  assert.equal(J.stepError('what', s({ tpl: 'clean', v: { cleaners: ['folder'], dir: '~/x', older: 0 } })), 'Days: 1 to 3650');
  assert.equal(J.stepError('what', s({ tpl: 'clean', v: { cleaners: ['npm', 'folder'], dir: '~/x', older: 7 } })), '');
  assert.equal(J.stepError('when', s({ v: { kind: 'weekly', days: [] } })), 'Pick at least one day');
  assert.equal(J.stepError('when', s({ v: { kind: 'minutes', n: '' } })), 'Every: 1 to 1440');
  assert.match(J.stepError('when', s({ scheduler: 'cron', v: { kind: 'minutes', n: 7 } })), /divides 60/);
  assert.equal(J.stepError('review', s({ v: { label: 'dev.hunt.x' } })), 'A job with that label exists');
  assert.equal(J.stepError('review', s({ v: { timeout: 99999 } })), 'Timeout: 0 to 86400 seconds');
  assert.equal(J.stepError('review', s({ scheduler: 'cron', v: { label: '' } })), '', 'cron has no label');
  assert.equal(J.firstBad(['what', 'when', 'review'], s({ v: { kind: 'weekly', days: [], label: 'bad label' } })), 'when');
  assert.equal(J.firstBad(['what', 'when', 'review'], base), null);
});

test('a new job opens at Template, an edit straight at Review with its steps', () => {
  const n = J.formHTML(null, ['launchd']);
  assert.match(n, /data-step="pick"/);
  assert.deepEqual([...n.matchAll(/data-go="(\w+)"/g)].map(m => m[1]), ['pick', 'what', 'when', 'review']);
  const e = J.formHTML({ kind: 'launchd', scope: 'user', label: 'dev.hunt.x', args: ['/bin/sh', '-c', 'echo'], schedule: { calendar: { Hour: 9, Minute: 0 } } }, ['launchd']);
  assert.match(e, /data-step="review"/);
  assert.deepEqual([...e.matchAll(/data-go="(\w+)"/g)].map(m => m[1]), ['what', 'when', 'review']);
  assert.match(e, /data-go="review" aria-current="step"/);
  assert.doesNotMatch(e, /data-tpl=/, 'no template cards on an edit');
});

test('picking each template plans its command without throwing', () => {
  const probe = { tools: { git: '/usr/bin/git' } };
  for (const [k, t] of Object.entries(J.TEMPLATES)) {
    const v = { ...(t.fields || {}), ...(k === 'backup' ? { tool: 'rsync' } : {}) };
    const p = J.tplPlan(k, v, { probe });
    assert.equal(p.clean, k === 'clean', k);
    if (k !== 'clean' && t.build) assert.equal(typeof p.command, 'string', k);
  }
  assert.equal(J.tplPlan('git', { repo: '~/x' }, { cmdTouched: true }).command, undefined, 'a typed command stays');
  assert.deepEqual(J.tplPlan('clean', { cleaners: ['npm', 'folder'] }), { clean: true, folder: true });
});

test('schedWhy: a reason for an unsupported preset or an unstorable complete value, null while incomplete', () => {
  const { schedWhy } = jobsView;
  assert.equal(schedWhy({ kind: 'login' }, 'cron'), "cron can't run At login");
  assert.equal(schedWhy({ kind: 'minutes', n: 45 }, 'cron'), "cron can't repeat every 45 minutes", 'a complete value cron can\'t store');
  assert.equal(schedWhy({ kind: 'minutes', n: 15 }, 'cron'), null);
  assert.equal(schedWhy({ kind: 'minutes', n: '' }, 'cron'), null, 'incomplete: blank n');
  assert.equal(schedWhy({ kind: 'weekly', days: [] }, 'launchd'), null, 'incomplete: no days');
  assert.equal(schedWhy({ kind: 'cron', expr: '' }, 'cron'), null, 'incomplete: empty expr');
  assert.equal(schedWhy({ kind: 'keep' }, 'cron'), null);
  assert.equal(schedWhy({ kind: 'daily', time: '09:00' }, 'cron'), null);
  assert.equal(schedWhy({ kind: 'boot' }, 'launchd'), "launchd can't run At boot");
});

test('Hide is view-only: it drops rows from the list, survives a reload, and Show brings them back', () => {
  const store = new Map();
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)) };
  let redraws = 0;
  globalThis.Hunt = { tab: 'jobs' };
  globalThis.HuntViews = { jobs: { render: () => redraws++ } };
  try {
    const { hidden } = require('../public/js/rowmenu.js');
    const rows = [{ label: 'a' }, { label: 'b' }, { label: 'c' }];
    hidden.set('jobs', 'b', 'Job B');
    hidden.set('jobs', 'c', 'Job <c>');
    assert.deepEqual(hidden.drop('jobs', rows, r => r.label).map(r => r.label), ['a']);
    assert.equal(hidden.drop('containers:images', rows, r => r.label).length, 3, 'per tab');
    assert.equal(redraws, 2, 'the open tab redraws');
    assert.ok(JSON.parse(store.get('hunt:hidden')).jobs.b, 'persisted');
    const ctl = hidden.control('jobs');
    assert.match(ctl, /<summary[^>]*>2 hidden<\/summary>/);
    assert.match(ctl, /Job &#60;c&#62;/, 'labels are escaped');
    assert.match(hidden.item('jobs', "x'y", 'l'), /data-k="x&#39;y"/);
    hidden.set('jobs', 'b', null);
    assert.deepEqual(hidden.drop('jobs', rows, r => r.label).map(r => r.label), ['a', 'b']);
    // scopes inside one tab: count, list and Show all only touch their own
    hidden.set('k8s', 'ctx/ns1/pods/deployment/web', 'web'); hidden.set('k8s', 'ctx/ns2/pods/deployment/api', 'api');
    assert.equal(hidden.count('k8s', 'ctx/ns1/pods/'), 1);
    assert.match(hidden.control('k8s', 'ctx/ns1/pods/'), />1 hidden</);
    hidden.showAll('k8s', 'ctx/ns1/pods/');
    assert.deepEqual(Object.keys(hidden.map('k8s')), ['ctx/ns2/pods/deployment/api']);
    redraws = 0;
    hidden.set('jobs', 'a', 'A');
    const writes = store.set; let n = 0; store.set = (k, v) => { n++; return writes.call(store, k, v); };
    redraws = 0;
    hidden.showAll('jobs');
    assert.deepEqual([n, redraws], [1, 1], 'Show all: one write, one render');
    assert.equal(hidden.control('jobs'), '', 'nothing hidden, no control');
    assert.match(hidden.empty('jobs', 3), /All 3 are hidden/);
    // own keys only: "constructor" and friends aren't hidden by Object.prototype
    assert.equal(hidden.drop('containers:containers', [{ n: 'constructor' }, { n: 'toString' }], x => x.n).length, 2);
    assert.equal(hidden.has('jobs', '__proto__'), false);
    // the count is hidden rows present now; the rest are listed apart, still showable
    hidden.set('jobs', 'here', 'Here'); hidden.set('jobs', 'gone', 'Gone');
    const c = hidden.control('jobs', '', ['here', 'other']);
    assert.match(c, />1 hidden</);
    assert.match(c, /Not present<\/div>.*Gone/s);
  } finally { delete globalThis.localStorage; delete globalThis.Hunt; delete globalThis.HuntViews; }
});

test('a pod is hidden by its owner, never by guessing at its name', () => {
  const { k8sWho } = require('../public/js/rowmenu.js');
  assert.equal(k8sWho({ name: 'web-proxy-5d8f9c7b6-x2k4q', owner: 'ReplicaSet/web-proxy-5d8f9c7b6', hash: '5d8f9c7b6' }), 'deployment/web-proxy');
  assert.equal(k8sWho({ name: 'web-proxy-5d8f9c7b6-x2k4q', owner: 'ReplicaSet/web-proxy-5d8f9c7b6' }), 'replicaset/web-proxy-5d8f9c7b6', 'no hash label: the RS as is');
  assert.equal(k8sWho({ name: 'api-gateway-x2k4q', owner: 'DaemonSet/api-gateway' }), 'daemonset/api-gateway');
  assert.equal(k8sWho({ name: 'api-gateway-x2k4q' }), 'pod/api-gateway-x2k4q', 'unowned: the name, nothing stripped');
  assert.equal(k8sWho({ name: 'hello-world' }), 'pod/hello-world');
  assert.equal(k8sWho({ name: 'kube-apiserver-minikube', owner: 'Node/minikube' }), 'pod/kube-apiserver-minikube', 'static/mirror pod');
  assert.equal(k8sWho({ name: 'db-0', owner: 'StatefulSet/db' }), 'statefulset/db');
});

test('hiding a selected job drops it: select 3, hide 1, bulk acts on 2', async () => {
  const store = new Map();
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)) };
  const jobs = ['a', 'b', 'c'].map(x => ({ id: x, kind: 'launchd', scope: 'user', label: `com.me.${x}`, loaded: true, path: `/Users/me/Library/LaunchAgents/com.me.${x}.plist`, program: '/bin/sh', args: ['/bin/sh', '-c', 'x'] }));
  globalThis.Hunt = { tab: 'other', sourceData: { jobs: { jobs } } };
  let asked;
  globalThis.confirmDialog = async () => true;
  globalThis.sourceAction = async (s, a, body) => { asked = body; return { done: body.ids.length }; };
  globalThis.showToast = () => {};
  try {
    const { pick, bulk } = jobsView;
    const { hidden } = require('../public/js/rowmenu.js');
    hidden.showAll('jobs');
    const sel = ['a', 'b', 'c'];
    assert.equal(sel.map(pick).filter(Boolean).length, 3);
    hidden.set('jobs', 'com.me.b', 'b');
    const items = sel.map(pick).filter(Boolean); // js/selection.js: a key pick() refuses leaves the selection
    assert.deepEqual(items.map(i => i.raw.id), ['a', 'c']);
    await bulk(items).find(a => a.label === 'Disable').run();
    assert.deepEqual(asked.ids, ['a', 'c']);
  } finally { for (const k of ['localStorage', 'Hunt', 'confirmDialog', 'sourceAction', 'showToast']) delete globalThis[k]; }
});

test('bulk Hide hides any picked job, app ones too, and never calls the server', async () => {
  const store = {};
  globalThis.localStorage = { getItem: k => store[k] ?? null, setItem: (k, v) => { store[k] = v; }, removeItem: k => { delete store[k]; } };
  globalThis.Hunt = { tab: 'other', sourceData: { jobs: { jobs: [
    { id: 'a', kind: 'launchd', scope: 'user', label: 'com.me.a', name: 'A', loaded: true, program: '/bin/a', path: '/Users/x/Library/LaunchAgents/com.me.a.plist' },
    { id: 's', kind: 'launchd', scope: 'user', label: 'com.app.s', name: 'S', app: true, loaded: true, program: '/bin/s', path: '/Users/x/Library/LaunchAgents/com.app.s.plist' },
  ] } } };
  let called = false, toast;
  globalThis.sourceAction = async () => { called = true; };
  globalThis.showToast = m => { toast = m; };
  const { pick, bulk } = jobsView;
  const { hidden } = require('../public/js/rowmenu.js');
  try {
    hidden.showAll('jobs');
    assert.deepEqual(bulk([pick('s')]).map(a => a.label), ['Disable', 'Hide', 'Delete'], 'app-only pick: app jobs join');
    const mixed = bulk(['a', 's'].map(pick));
    assert.deepEqual(mixed.map(a => a.label), ['Disable', 'Hide', 'Delete']);
    assert.equal(mixed.note, 'Disable, Delete: 1 of your jobs', 'the app job is skipped by those, not by Hide');
    await mixed.find(a => a.label === 'Hide').run();
    assert.equal(called, false);
    assert.equal(toast, 'Hid 2 jobs');
    assert.ok(hidden.has('jobs', 'com.me.a') && hidden.has('jobs', 'com.app.s'));
    assert.equal(pick('a'), false);
    // only rows on screen (js/selection.js shown()): the search leaves 's' visible, 'a' filtered out
    hidden.showAll('jobs');
    let kept;
    globalThis.window = { HuntSelection: { set: ids => { kept = ids; } } };
    const part = bulk(['a', 's'].map(pick), new Set(['s']));
    assert.equal(part.note, 'Only the 1 on screen');
    assert.equal(await part.find(a => a.label === 'Hide').run(), false, 'selection not cleared');
    assert.deepEqual(kept, ['a'], 'the skipped one stays selected');
    assert.equal(toast, 'Hid 1 job · 1 not on screen left as is');
    assert.ok(hidden.has('jobs', 'com.app.s') && !hidden.has('jobs', 'com.me.a'));
    // none on screen: nothing offered
    hidden.showAll('jobs');
    assert.equal(bulk(['a', 's'].map(pick), new Set()).length, 0);
    // destructive actions take the on-screen picks only, and keep the rest selected
    let asked; globalThis.confirmDialog = async () => true;
    globalThis.sourceAction = async (src, a, body) => { asked = body; return { done: body.ids.length }; };
    kept = null;
    const del = bulk(['a', 's'].map(pick), new Set(['a']));
    assert.equal(del.note, 'Only the 1 on screen');
    assert.equal(await del.find(a => a.label === 'Delete').run(), false);
    assert.deepEqual(asked.ids, ['a']);
    assert.deepEqual(kept, ['s']);
  } finally {
    hidden.showAll('jobs');
    for (const k of ['localStorage', 'Hunt', 'sourceAction', 'showToast', 'window', 'confirmDialog']) delete globalThis[k];
  }
});

test('Hide keys: a daemon is scoped, so a user job of the same label stays; user keys unchanged', () => {
  globalThis.Hunt = { tab: 'other', sourceData: { jobs: { jobs: [
    { id: 'u', kind: 'launchd', scope: 'user', label: 'com.x.same' },
    { id: 'd', kind: 'launchd', scope: 'daemon', label: 'com.x.same' },
  ] } } };
  const store = {};
  globalThis.localStorage = { getItem: k => store[k] ?? null, setItem: (k, v) => { store[k] = v; } };
  const { pick, menuHTML } = jobsView;
  const { hidden } = require('../public/js/rowmenu.js');
  try {
    hidden.showAll('jobs');
    assert.match(menuHTML(Hunt.sourceData.jobs.jobs[1], 0), /data-k="daemon:com.x.same"/);
    hidden.set('jobs', 'daemon:com.x.same', 'd');
    assert.equal(pick('d'), false);
    assert.ok(pick('u'), 'same label, user scope: still shown');
    hidden.set('jobs', 'com.x.same', 'u'); // a key saved before scopes
    assert.equal(pick('u'), false);
  } finally { hidden.showAll('jobs'); for (const k of ['localStorage', 'Hunt']) delete globalThis[k]; }
});

test('old bare Hide keys move to scoped keys once: nothing reappears, no collision after', () => {
  const jobs = [
    { id: 'u', kind: 'launchd', scope: 'user', label: 'com.x.both' },
    { id: 'd', kind: 'launchd', scope: 'daemon', label: 'com.x.both' },
    { id: 'a', kind: 'launchd', scope: 'agent', label: 'com.x.sys' },
    { id: 'n', kind: 'launchd', scope: 'daemon', label: 'com.x.new' },
  ];
  globalThis.Hunt = { tab: 'jobs', sourceData: { jobs: { jobs } } };
  const store = {};
  globalThis.localStorage = { getItem: k => store[k] ?? null, setItem: (k, v) => { store[k] = v; } };
  const { pick, render } = jobsView;
  const { hidden } = require('../public/js/rowmenu.js');
  globalThis.document = { getElementById: () => null, querySelector: () => null };
  try {
    hidden.showAll('jobs'); hidden.showAll('jobs:meta');
    hidden.rewrite('jobs', { 'com.x.both': 'both', 'com.x.sys': 'sys' }); // saved before scopes
    try { render(); } catch {} // migration runs first; the DOM part may not exist here
    assert.deepEqual(Object.keys(hidden.map('jobs')).sort(), ['agent:com.x.sys', 'com.x.both', 'daemon:com.x.both']);
    for (const id of ['u', 'd', 'a']) assert.equal(pick(id), false, `${id} still hidden`);
    hidden.set('jobs', 'com.x.both', null); // show the user one: the daemon stays hidden
    assert.ok(pick('u')); assert.equal(pick('d'), false);
    hidden.set('jobs', 'daemon:com.x.new', 'n'); try { render(); } catch {}
    assert.ok(pick('u'), 'a new scoped hide touches no user job');
    // once: showing the daemon sticks across renders, and a render writes nothing
    hidden.set('jobs', 'daemon:com.x.both', null); hidden.set('jobs', 'com.x.both', 'both');
    const before = store['hunt:hidden']; try { render(); } catch {}
    assert.equal(store['hunt:hidden'], before, 'no write per render');
    assert.ok(pick('d'), 'the shown daemon stays shown');
  } finally { hidden.showAll('jobs'); hidden.showAll('jobs:meta'); for (const k of ['localStorage', 'Hunt', 'document']) delete globalThis[k]; }
});

test('the selection bar runs the clicked action by label: a shifted list never turns Hide into Delete', () => {
  const src = require('fs').readFileSync(require('path').join(__dirname, '../public/js/selection.js'), 'utf8');
  const click = src.slice(src.indexOf("dock.addEventListener('click'"), src.indexOf('// ── composer'));
  // resolve the way the handler does, on a list that shifted between draw and click
  const label = click.match(/const label = (.+);/)[1], find = click.match(/const act = (actions\.find\([^)]*\))/)[1];
  assert.doesNotMatch(click, /actions\[\+a\]\.run|const act = actions\[/);
  const resolve = new Function('actions', 'a', 'shifted', `const label = ${label}; actions = shifted; return ${find};`);
  let ran = null;
  const A = l => ({ label: l, run: () => { ran = l; } });
  const before = [A('Disable'), A('Hide'), A('Delete')];
  assert.equal(resolve(before, 1, [A('Hide'), A('Delete')]).label, 'Hide');
  assert.equal(resolve(before, 1, [A('Disable'), A('Delete')]), undefined, 'Hide gone: nothing runs');
  resolve(before, 1, [A('Delete')])?.run();
  assert.equal(ran, null, 'Delete never runs');
});
