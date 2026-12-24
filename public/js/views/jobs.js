// Jobs tab: launchd agents and daemons and the crontab (sources/jobs.rs).
// A row opens to show `launchctl print` and the tail of its logs. Your own LaunchAgents and
// crontab lines can be created, edited, enabled or disabled, run and deleted from a small form.
(function () {
  const svg = viewIcon;
  const DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
  const pad = n => String(n).padStart(2, '0');
  const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;
  const every = s => s % 86400 === 0 ? (s === 86400 ? 'Every day' : `Every ${s / 86400} days`)
    : s % 3600 === 0 ? (s === 3600 ? 'Every hour' : `Every ${s / 3600} hours`)
    : s % 60 === 0 ? (s === 60 ? 'Every minute' : `Every ${s / 60} minutes`) : `Every ${plural(s, 'second')}`;

  // one StartCalendarInterval dict: launchd treats a missing key as "every"
  function calendar(c) {
    const h = c.Hour, m = c.Minute;
    const time = h != null ? (m != null ? `at ${pad(h)}:${pad(m)}` : `every minute ${pad(h)}:00\u2013${pad(h)}:59`)
      : m != null ? `hourly at :${pad(m)}` : 'every minute';
    const wd = c.Weekday != null && (DAYS[c.Weekday] ?? 'day ' + c.Weekday), inMonth = c.Month != null ? ` in month ${c.Month}` : '';
    const days = wd && c.Day != null ? `On day ${c.Day} or any ${wd}${inMonth || ' of the month'}` // launchd: either matches, both within Month
      : wd ? `Every ${wd}${inMonth}`
      : c.Day != null ? `Day ${c.Day} of ${c.Month != null ? 'month ' + c.Month : 'every month'}`
      : c.Month != null ? `Every day in month ${c.Month}` : '';
    if (days) return `${days} ${time}`;
    return time.startsWith('at ') ? `Daily ${time}` : time[0].toUpperCase() + time.slice(1);
  }

  const CRON_AT = { '@reboot': 'At startup', '@hourly': 'Hourly', '@daily': 'Daily', '@midnight': 'Daily', '@weekly': 'Weekly', '@monthly': 'Monthly', '@yearly': 'Yearly', '@annually': 'Yearly' };
  const num = s => /^\d+$/.test(s);
  function cron(expr) {
    if (CRON_AT[expr]) return CRON_AT[expr];
    const [m, h, dom, mon, dow] = expr.split(/\s+/);
    const rest = [dom, mon, dow].every(x => x === '*');
    if (rest && h === '*' && m === '*') return 'Every minute';
    if (rest && h === '*' && /^\*\/\d+$/.test(m)) {
      const n = +m.slice(2);
      if (n && 60 % n === 0) return every(n * 60);
      if (n) return `Hourly at minutes ${Array.from({ length: Math.ceil(60 / n) }, (_, i) => i * n).join(', ')}`;
    }
    if (rest && h === '*' && num(m)) return `Hourly at :${pad(m)}`;
    if (num(m) && num(h) && dom === '*' && mon === '*') {
      const at = `at ${pad(h)}:${pad(m)}`;
      if (dow === '*') return `Daily ${at}`;
      if (dow === '1-5') return `Weekdays ${at}`;
      if (num(dow)) return `Every ${DAYS[+dow] || 'day ' + dow} ${at}`;
    }
    return `cron ${expr}`;
  }

  // the schedule sources/jobs.rs sends, in plain English
  function schedule(s, scope) {
    if (!s) return 'On demand';
    if (s.cron) return cron(s.cron);
    const parts = [];
    if (s.calendar) {
      const list = [].concat(s.calendar);
      parts.push(list.length > 3 ? `${list.length} times on a calendar` : list.map(calendar).join(', '));
    }
    if (s.interval) parts.push(every(s.interval));
    if (s.keepAlive) parts.push(s.keepAlive === true ? 'Always running' : 'Kept alive when needed');
    if (s.runAtLoad) parts.push(scope === 'daemon' ? 'At boot' : 'At login');
    return parts.join(' · ') || 'On demand';
  }

  // ── Schedules: the composer's kinds as what each scheduler stores ──
  // p: { kind, n, minute, time 'HH:MM', days [0-6], day 1-31, expr }
  const hm = p => String(p.time || '0:0').split(':').map(Number);
  const daysOf = p => [...new Set([].concat(p.days ?? p.weekday ?? []).map(d => +d % 7))].sort((a, b) => a - b);
  // every N hours on the clock (0, N, 2N…) when N divides 24; otherwise a plain interval
  const clockHours = n => n === 1 || (n > 1 && n < 24 && 24 % n === 0);

  // null: that kind doesn't fit the scheduler (Keep alive on cron, a 45-minute step on cron)
  function toSchedule(p, scheduler) {
    const [h, m] = hm(p), n = +p.n, mi = +(p.minute || 0), days = daysOf(p);
    if (['minutes', 'hours'].includes(p.kind) && !(n > 0)) return null;
    if (scheduler === 'cron') {
      // cron steps restart each hour (or day): only even ones keep the gap the form promises
      const step = n < 60 && 60 % n === 0 ? `*/${n} * * * *` : n % 60 === 0 && 24 % (n / 60) === 0 ? `0 */${n / 60} * * *` : null;
      return {
        minutes: step, hours: n === 1 ? `${mi} * * * *` : clockHours(n) ? `${mi} */${n} * * *` : null,
        daily: `${m} ${h} * * *`, weekly: days.length ? `${m} ${h} * * ${days.join(',')}` : null,
        monthly: `${m} ${h} ${+p.day || 1} * *`, boot: '@reboot', cron: (p.expr || '').trim(),
      }[p.kind] ?? null;
    }
    const at = { Hour: h, Minute: m };
    return {
      minutes: { StartInterval: n * 60 },
      hours: n === 1 ? { StartCalendarInterval: { Minute: mi } } : clockHours(n)
        ? { StartCalendarInterval: Array.from({ length: 24 / n }, (_, i) => ({ Hour: i * n, Minute: mi })) } : { StartInterval: n * 3600 },
      daily: { StartCalendarInterval: at },
      weekly: days.length === 1 ? { StartCalendarInterval: { Weekday: days[0], ...at } } : days.length ? { StartCalendarInterval: days.map(d => ({ Weekday: d, ...at })) } : null,
      monthly: { StartCalendarInterval: { Day: +p.day || 1, ...at } },
      login: { RunAtLoad: true }, keepalive: { KeepAlive: true, RunAtLoad: true },
    }[p.kind] ?? null;
  }

  // A row's schedule as composer values. Anything the kinds can't say is 'keep'
  function fromSchedule(j) {
    const s = j.schedule || {}, time = c => `${pad(c.Hour)}:${pad(c.Minute)}`;
    if (j.kind === 'cron') {
      const e = s.cron || '', f = e.split(/\s+/), [m, h, dom, mon, dow] = f, n = x => /^\d+$/.test(x);
      if (e === '@reboot') return { kind: 'boot' };
      if (f.length === 5 && mon === '*') {
        if (n(m) && n(h) && dom === '*' && dow === '*') return { kind: 'daily', time: `${pad(h)}:${pad(m)}` };
        if (n(m) && n(h) && dom === '*' && /^\d(,\d)*$/.test(dow)) return { kind: 'weekly', days: dow.split(',').map(Number), time: `${pad(h)}:${pad(m)}` };
        if (n(m) && n(h) && n(dom) && dow === '*') return { kind: 'monthly', day: +dom, time: `${pad(h)}:${pad(m)}` };
        if (n(m) && h === '*' && dom === '*' && dow === '*') return { kind: 'hours', n: 1, minute: +m };
        if (n(m) && /^\*\/\d+$/.test(h) && dom === '*' && dow === '*' && clockHours(+h.slice(2))) return { kind: 'hours', n: +h.slice(2), minute: +m };
        if (/^\*\/\d+$/.test(m) && h === '*' && dom === '*' && dow === '*' && 60 % +m.slice(2) === 0) return { kind: 'minutes', n: +m.slice(2) };
      }
      return { kind: 'cron', expr: e };
    }
    if (s.keepAlive === true && s.runAtLoad && Object.keys(s).length === 2) return { kind: 'keepalive' };
    const { runAtLoad, ...rest } = s, keys = Object.keys(rest), extra = runAtLoad ? { runAtLoad: true } : {};
    if (!keys.length) return runAtLoad ? { kind: 'login' } : { kind: 'keep' };
    if (keys.length !== 1) return { kind: 'keep' };
    if (rest.interval >= 3600 && rest.interval % 3600 === 0) return { kind: 'hours', n: rest.interval / 3600, ...extra };
    if (rest.interval) return rest.interval % 60 === 0 && rest.interval <= 86400 ? { kind: 'minutes', n: rest.interval / 60, ...extra } : { kind: 'keep' };
    const c = rest.calendar, key = x => Object.keys(x).sort().join();
    if (Array.isArray(c) && c.length) {
      const k = key(c[0]), same = c.every(x => key(x) === k && x.Minute === c[0].Minute);
      if (same && k === 'Hour,Minute,Weekday' && c.every(x => x.Hour === c[0].Hour)) return { kind: 'weekly', days: daysOf({ days: c.map(x => x.Weekday) }), time: time(c[0]), ...extra };
      const n = 24 / c.length;
      if (same && k === 'Hour,Minute' && clockHours(n) && c.every((x, i) => x.Hour === i * n)) return { kind: 'hours', n, minute: c[0].Minute, ...extra };
      return { kind: 'keep' };
    }
    const ck = c ? key(c) : '';
    if (ck === 'Minute') return { kind: 'hours', n: 1, minute: c.Minute, ...extra };
    if (ck === 'Hour,Minute') return { kind: 'daily', time: time(c), ...extra };
    if (ck === 'Hour,Minute,Weekday') return { kind: 'weekly', days: [c.Weekday % 7], time: time(c), ...extra };
    if (ck === 'Day,Hour,Minute') return { kind: 'monthly', day: c.Day, time: time(c), ...extra };
    return { kind: 'keep' };
  }

  // The next `count` runs after `from`, worked out here. Every N minutes counts from now
  // (launchd counts from when the job loads); login, keep alive and raw cron have none
  function nextRuns(p, from = new Date(), count = 3, scheduler = 'launchd') {
    const [h, m] = hm(p), n = +p.n, mi = +(p.minute || 0), days = daysOf(p);
    const step = ms => Array.from({ length: count }, (_, i) => new Date(from.getTime() + (i + 1) * ms));
    let times = [[h, m]], ok = () => true;
    // cron's */N starts again on each hour (or day): runs land on the clock, not N minutes from now
    if (p.kind === 'minutes' && scheduler === 'cron') {
      if (n > 0 && n < 60 && 60 % n === 0) times = Array.from({ length: 24 * 60 / n }, (_, i) => [Math.floor(i * n / 60), (i * n) % 60]);
      else if (n % 60 === 0 && 24 % (n / 60) === 0) times = Array.from({ length: 24 * 60 / n }, (_, i) => [i * n / 60, 0]);
      else return [];
    }
    else if (p.kind === 'minutes') return n > 0 ? step(n * 60000) : [];
    else if (p.kind === 'hours') { if (!(n > 0)) return []; if (!clockHours(n)) return step(n * 3600000); times = Array.from({ length: 24 / n }, (_, i) => [i * n, mi]); }
    else if (p.kind === 'weekly') { if (!days.length) return []; ok = d => days.includes(d.getDay()); }
    else if (p.kind === 'monthly') ok = d => d.getDate() === (+p.day || 1);
    else if (p.kind !== 'daily') return [];
    const out = [];
    // several runs a day: walk the real minutes, so the hour a clock change skips has none and the one it repeats has two
    if (times.length > 1) {
      const due = new Set(times.map(([H, M]) => H * 60 + M));
      for (let t = Math.floor(from / 60000) * 60000 + 60000, end = t + (count + 1) * 86400000; t < end && out.length < count; t += 60000) {
        const d = new Date(t);
        if (due.has(d.getHours() * 60 + d.getMinutes())) out.push(d);
      }
      return out;
    }
    for (let i = 0; i < 800 && out.length < count; i++) {
      const d = new Date(from.getFullYear(), from.getMonth(), from.getDate() + i);
      if (!ok(d)) continue;
      for (const [H, M] of times) {
        const t = new Date(d.getFullYear(), d.getMonth(), d.getDate(), H, M);
        if (t > from && out.length < count) out.push(t);
      }
    }
    return out;
  }

  // the composer's schedule in plain English
  function summary(p) {
    const [h, m] = hm(p), at = `at ${pad(h)}:${pad(m)}`, n = +p.n, days = daysOf(p);
    switch (p.kind) {
      case 'minutes': return n > 0 ? every(n * 60) : 'Pick a number of minutes';
      case 'hours': return !(n > 0) ? 'Pick a number of hours' : !clockHours(n) ? every(n * 3600) : `${n === 1 ? 'Hourly' : `Every ${n} hours`} at :${pad(+(p.minute || 0))}`;
      case 'daily': return `Daily ${at}`;
      case 'weekly': {
        const s = days.join();
        if (!days.length) return 'Pick at least one day';
        return `${s === '0,1,2,3,4,5,6' ? 'Every day' : s === '1,2,3,4,5' ? 'Every weekday' : s === '0,6' ? 'Every weekend day' : days.length === 1 ? `Every ${DAYS[days[0]]}` : `Every ${days.map(d => DAYS[d].slice(0, 3)).join(', ')}`} ${at}`;
      }
      case 'monthly': return `Monthly on day ${+p.day || 1} ${at}${+p.day > 28 ? ' (months without that day are skipped)' : ''}`;
      case 'login': return 'At login';
      case 'keepalive': return 'Always running: started at login, restarted if it stops';
      case 'boot': return 'At startup';
      case 'cron': return cron((p.expr || '').trim() || '* * * * *');
      default: return 'Keeps its current schedule';
    }
  }

  // A launchd label from a command: dev.hunt.<program>-<last word>, e.g. pnpm store prune → dev.hunt.pnpm-prune
  function slug(cmd) {
    const words = String(cmd || '').trim().split(/\s+/).filter(w => w && !/^[A-Za-z_]\w*=/.test(w) && !w.startsWith('-') && !/^\+?\d+$/.test(w) && !/^[;&|]+$/.test(w))
      .map(w => w.replace(/['"]/g, '').replace(/\/+$/, '').split('/').pop()).filter(Boolean);
    const parts = words.length > 1 && words.at(-1) !== words[0] ? [words[0], words.at(-1)] : words.slice(0, 1);
    return 'dev.hunt.' + (parts.join('-').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 40) || 'job');
  }
  const LABEL_RE = /^[A-Za-z0-9._-]+$/;
  function labelError(l, taken = []) {
    if (!l) return 'Give it a label';
    if (!LABEL_RE.test(l)) return 'Letters, digits, dots, dashes and underscores only';
    if (taken.includes(l)) return 'A job with that label exists';
    return '';
  }
  const uniqueLabel = (l, taken) => { let x = l, i = 2; while (taken.includes(x)) x = `${l}-${i++}`; return x; };

  // a path for /bin/sh: ~/x as "$HOME/x" (tilde doesn't expand inside quotes), anything else single-quoted
  const qpath = p => /^~\//.test(p) ? `"$HOME/${p.slice(2).replace(/["$`\\]/g, '\\$&')}"` : quote(p);


  // what a save sends: an edit whose schedule wasn't touched sends none, so the plist keeps its own form
  // (a StartInterval stays a StartInterval)
  function scheduleToSend(v, scheduler, { edit = false, touched = true } = {}) {
    if (v.kind === 'keep' || (edit && !touched)) return null;
    const s = toSchedule(v, scheduler);
    return s && scheduler === 'launchd' && v.runAtLoad && v.kind !== 'login' && v.kind !== 'keepalive' ? { ...s, RunAtLoad: true } : s;
  }

  // ── Templates ──
  // the chips for CLEANERS in sources/jobs.rs, which alone builds the command; the probe sends each one's words
  const CLEANERS = [
    { id: 'pnpm', tool: 'pnpm', name: 'pnpm store', glyph: 'pn' },
    { id: 'npm', tool: 'npm', name: 'npm cache', glyph: 'np' },
    { id: 'yarn', tool: 'yarn', name: 'Yarn cache', glyph: 'y' },
    { id: 'brew', tool: 'brew', name: 'Homebrew', glyph: 'br' },
    { id: 'go', tool: 'go', name: 'Go build cache', glyph: 'go' },
    { id: 'pip', tool: 'pip3', name: 'pip cache', glyph: 'py' },
    { id: 'docker', tool: 'docker', name: 'Docker build cache', glyph: 'dk' },
    // only that one folder's contents, and only when it is there (a missing folder isn't a failure)
    { id: 'xcode', name: 'Xcode DerivedData', glyph: 'xc' },
  ];
  // Storage's last scan, when it has one: bytes each cleaner would reclaim
  function cleanerSizes(items) {
    const out = {};
    for (const i of items || []) { const c = cleanerForStorage(i.id); if (c && i.size) out[c] = (out[c] || 0) + i.size; }
    return out;
  }
  // the cleaners this Mac can run: a tool only when it's installed
  const cleanersFor = probe => CLEANERS.filter(c => c.tool ? probe?.tools?.[c.tool] : probe?.xcode);
  // Storage's cleanup rows that one of these covers
  // Storage asks while it draws: the answer waits for the probe (started here), then needs the tool installed
  let probeFails = 0, probeRetry = 0;
  const autoCleaner = id => {
    const c = cleanerForStorage(id);
    if (!probeCache) {
      // one retry, a minute after a failure; a redraw only once there is something to offer
      if (c && !probing && probeFails < 2 && Date.now() >= probeRetry) probe().then(() => {
        if (probeCache && Object.keys(probeCache.tools || {}).length + (probeCache.xcode ? 1 : 0)) { if (Hunt.tab === 'storage') HuntViews.storage?.render?.(); }
        else if (!probeCache) { probeFails++; probeRetry = Date.now() + 60000; }
      });
      return null;
    } return c && cleanersFor(probeCache).some(x => x.id === c) ? c : null;
  };
  const cleanerForStorage = id => ({ 'cache:pnpm': 'pnpm', 'cache:npm': 'npm', 'cache:yarn': 'yarn', 'cache:brew': 'brew', 'cache:go': 'go', 'cache:pip': 'pip', 'docker:build': 'docker' })[id]
    || (/^derived:/.test(id || '') ? 'xcode' : null);

  const IC = {
    custom: '<path d="M4 17l6-5-6-5M12 19h8"/>', clean: '<path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14"/>', script: '<path d="M14 3H6v18h12V7zM14 3v4h4M9 13l2 2-2 2M13 17h2"/>',
    backup: '<path d="M4 7h16v12H4zM4 7l2-3h12l2 3M9 12h6"/>', folder: '<path d="M3 7h7l2 2h9v10H3z"/>', open: '<path d="M14 4h6v6M20 4l-9 9M18 14v6H4V6h6"/>', git: '<circle cx="6" cy="6" r="2"/><circle cx="6" cy="18" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 8v8M18 10c0 4-6 3-10 6"/>',
  };
  const icon = (k, w = 20) => `<svg viewBox="0 0 24 24" width="${w}" height="${w}" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${IC[k]}</svg>`;
  // each template: its card, its own fields, the command they make and a schedule to start from
  const TEMPLATES = {
    custom: { title: 'Custom command', sub: 'Anything your shell can run', sched: { kind: 'daily', time: '09:00' } },
    clean: { title: 'Clean a cache', sub: 'pnpm, npm, Homebrew, Docker, a folder', sched: { kind: 'weekly', days: [0], time: '10:00' },
      fields: { cleaners: [], dir: '~/Downloads', older: 30 },
      label: v => { const c = v.cleaners || []; return c.length > 1 ? 'dev.hunt.clean-caches' : c[0] === 'folder' ? slug(`clean ${v.dir}`) : `dev.hunt.clean-${c[0] || 'caches'}`; } },
    script: { title: 'Run a script', sub: 'A file of yours, on a schedule', sched: { kind: 'daily', time: '09:00' }, command: '~/' },
    backup: { title: 'Backup a folder', sub: 'rsync, restic or a plain copy', sched: { kind: 'daily', time: '02:00' },
      fields: { tool: '', from: '~/Documents', to: '~/Backups/Documents' },
      build: (v, probe) => v.tool === 'restic' ? `${quote(probe?.tools?.restic || 'restic')} -r ${qpath(v.to)} --password-file "$HOME/.config/restic/password" backup ${qpath(v.from)}`
        : v.tool === 'copy' ? `/usr/bin/ditto ${qpath(v.from)} ${qpath(v.to)}` : `/usr/bin/rsync -a ${qpath(v.from.replace(/\/?$/, '/'))} ${qpath(v.to.replace(/\/?$/, '/'))}`,
      label: v => slug(`backup ${v.from}`) },
    open: { title: 'Open a URL or app', sub: 'Standup notes every morning', sched: { kind: 'weekly', days: [1, 2, 3, 4, 5], time: '09:00' },
      fields: { target: 'https://' },
      build: v => /^[a-z][\w+.-]*:/i.test(v.target) ? `/usr/bin/open ${quote(v.target)}` : `/usr/bin/open -a ${quote(v.target)}`,
      label: v => 'dev.hunt.open-' + (String(v.target).replace(/^[a-z]+:\/\//i, '').replace(/[^a-z0-9]+/gi, '-').replace(/^-+|-+$/g, '').toLowerCase().slice(0, 30) || 'url') },
    git: { title: 'Git pull a repo', sub: 'Start each morning up to date', sched: { kind: 'weekly', days: [1, 2, 3, 4, 5], time: '08:30' },
      fields: { repo: '~/' },
      build: (v, probe) => `${quote(probe?.tools?.git || '/usr/bin/git')} -C ${qpath(v.repo)} pull --ff-only`,
      label: v => slug(`git ${v.repo}`).replace('dev.hunt.git-', 'dev.hunt.pull-') },
  };

  // ── Previews: what gets written ──
  function plistXML(d) {
    const x = (v, n) => {
      const i = '\t'.repeat(n);
      if (Array.isArray(v)) return `${i}<array>\n${v.map(e => x(e, n + 1)).join('')}${i}</array>\n`;
      if (v && typeof v === 'object') return `${i}<dict>\n${Object.entries(v).map(([k, e]) => `${i}\t<key>${escape(k)}</key>\n${x(e, n + 1)}`).join('')}${i}</dict>\n`;
      if (typeof v === 'boolean') return `${i}<${v}/>\n`;
      if (typeof v === 'number') return `${i}<integer>${v}</integer>\n`;
      return `${i}<string>${escape(v)}</string>\n`;
    };
    return `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0">\n${x(d, 0)}</plist>`;
  }
  // the plist sources/jobs.rs writes for these values (home expands ~ in paths)
  function plistOf(v, home = '~') {
    const ex = p => p.startsWith('~/') ? home + p.slice(1) : p;
    const t = +v.timeout || 0;
    const d = { Label: v.label, ProgramArguments: t ? ['/usr/bin/perl', '-e', 'alarm shift; exec @ARGV', String(t), '/bin/sh', '-c', v.command] : ['/bin/sh', '-c', v.command], ...(v.schedule || {}) };
    if (v.cwd) d.WorkingDirectory = ex(v.cwd);
    if (v.env && Object.keys(v.env).length) d.EnvironmentVariables = v.env;
    if (v.log) d.StandardOutPath = d.StandardErrorPath = ex(v.log);
    return d;
  }
  const cronLine = (expr, cmd) => `${expr} ${String(cmd).replace(/%/g, '\\%')}`;

  // What the command box shows and whether it can change: a Hunt-made [/bin/sh, -c, X] job (or one
  // with Hunt's timeout in front) edits X; any other argv is shown shell-quoted and left alone
  const { shq: quote, rowMenu, hidden } = typeof HuntRow !== 'undefined' ? HuntRow : require('../rowmenu.js');
  function commandOf(j) {
    if (!j || j.kind === 'cron') return { text: j?.program || '', editable: true };
    const a = j.args || [];
    if (!j.hasProgram && a.length === 3 && a[0] === '/bin/sh' && a[1] === '-c') return { text: a[2], editable: true };
    if (!j.hasProgram && a.length === 7 && a[0] === '/usr/bin/perl' && a[1] === '-e' && a[2] === 'alarm shift; exec @ARGV' && a[4] === '/bin/sh' && a[5] === '-c') return { text: a[6], editable: true, timeout: +a[3] };
    return { text: a.length ? a.map(quote).join(' ') : j.program || '', editable: false };
  }

  const editable = j => j.kind === 'cron' || (j.kind === 'launchd' && j.scope === 'user' && !j.pendingHandoff);
  const PRESETS = [['minutes', 'Minutes'], ['hours', 'Hours'], ['daily', 'Daily'], ['weekly', 'Weekly'], ['monthly', 'Monthly'], ['login', 'At login'], ['keepalive', 'Keep alive'], ['boot', 'At boot'], ['cron', 'Cron']];
  const ONLY = { login: 'launchd', keepalive: 'launchd', boot: 'cron', cron: 'cron' };
  // the Schedule kinds a scheduler offers
  const presetsFor = scheduler => PRESETS.map(p => p[0]).filter(k => !ONLY[k] || ONLY[k] === scheduler);

  // what a template's fields do to the form: a clean's command comes from the server (clean: true),
  // any other template's from its build unless you typed your own (command undefined: leave it)
  function tplPlan(tpl, v, { cmdTouched = false, probe } = {}) {
    if (tpl === 'clean') return { clean: true, folder: (v.cleaners || []).includes('folder') };
    const t = TEMPLATES[tpl];
    return { clean: false, folder: false, command: t?.build && !cmdTouched ? t.build(v, probe) : undefined };
  }

  // ── Steps: Template, What, When, Review. An edit has no Template step ──
  const STEPS = ['pick', 'what', 'when', 'review'];
  const STEP_NAMES = { pick: 'Template', what: 'What', when: 'When', review: 'Review' };
  const inRange = (x, lo, hi) => x !== '' && x != null && +x >= lo && +x <= hi && Number.isInteger(+x);
  // why a step can't move on yet, '' when it can. s: { tpl, picked, v (form values), command, editable, scheduler, edit, taken, buildErr }
  function stepError(step, s) {
    const v = s.v || {};
    if (step === 'pick') return s.edit || s.picked ? '' : 'Pick a template';
    if (step === 'what') {
      if (s.tpl === 'clean') {
        const c = v.cleaners || [];
        if (!c.length) return 'Pick at least one thing to clean';
        if (c.includes('folder') && !String(v.dir || '').trim()) return 'Pick the folder to clean';
        if (c.includes('folder') && !inRange(v.older, 1, 3650)) return 'Days: 1 to 3650';
        return s.buildErr || ''; // the server's refusal: a guarded folder, an unknown cleaner
      }
      return s.editable !== false && !String(s.command || '').trim() ? 'Type a command' : '';
    }
    if (step === 'when') {
      if (v.kind === 'keep') return '';
      if (['minutes', 'hours'].includes(v.kind) && !inRange(v.n, 1, 1440)) return 'Every: 1 to 1440';
      if (v.kind === 'hours' && !inRange(v.minute, 0, 59)) return 'Minute: 0 to 59';
      if (v.kind === 'monthly' && !inRange(v.day, 1, 31)) return 'Day: 1 to 31';
      if (s.scheduler === 'cron' && v.kind === 'cron' && !String(v.expr || '').trim()) return 'Type a cron expression';
      if (!toSchedule(v, s.scheduler)) return v.kind === 'weekly' ? 'Pick at least one day'
        : s.scheduler === 'cron' && ['minutes', 'hours'].includes(v.kind) ? 'Cron repeats every N minutes only when N divides 60, or every 1, 2, 3, 4, 6, 8 or 12 hours'
        : `That schedule doesn’t fit ${s.scheduler}`;
      return '';
    }
    if (step === 'review') {
      if (s.scheduler === 'launchd' && !inRange(v.timeout || 0, 0, 86400)) return 'Timeout: 0 to 86400 seconds';
      return !s.edit && s.scheduler === 'launchd' ? labelError(String(v.label || '').trim(), s.taken || []) : '';
    }
    return '';
  }
  // the first step that isn't ready, or null when everything is
  const firstBad = (steps, s) => steps.find(k => stepError(k, s)) || null;

  const SCHED_HINT = { launchd: 'Catches up on runs missed while the Mac slept; cron skips them.', cron: 'Skips runs missed while the Mac slept; launchd catches them up.' };
  // why a scheduler can't take this schedule ('' when it can): "cron can't run At login"
  // why a scheduler can't take this schedule: an unsupported preset, or a complete value it can't store
  // (cron and a 45-minute step). null when it can, or while the schedule is still incomplete
  const schedWhy = (v, sch) => {
    const p = PRESETS.find(x => x[0] === v.kind);
    if (!p) return null;
    if (!presetsFor(sch).includes(v.kind)) return `${sch} can't run ${p[1]}`;
    const incomplete = (['minutes', 'hours'].includes(v.kind) && !(+v.n > 0)) || (v.kind === 'weekly' && !daysOf(v).length) || (v.kind === 'cron' && !String(v.expr || '').trim());
    if (incomplete || toSchedule(v, sch)) return null;
    return ['minutes', 'hours'].includes(v.kind) ? `${sch} can't repeat every ${+v.n} ${v.kind}` : `That schedule doesn't fit ${sch}`;
  };

  // ── The composer's markup; esc comes from dashboard.js, a plain one for tests ──
  const escape = s => typeof esc === 'function' ? esc(s) : String(s).replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
  const defaults = { n: 15, minute: 0, time: '09:00', days: [1], day: 1, expr: '0 * * * *' };

  function cardsHTML() {
    return `<div class="jc-cards">${Object.entries(TEMPLATES).map(([k, t], i) => `<button type="button" class="jc-card" data-tpl="${k}" style="--i:${i}">
      <span class="jc-card-ic">${icon(k)}</span><b>${t.title}</b><span>${t.sub}</span></button>`).join('')}</div>`;
  }

  function tplHTML(tpl, v, probe, o = {}) {
    const esc = escape, chip = (name, val, label, on) => `<label class="jc-pill"><input type="radio" name="${name}" value="${esc(val)}"${on ? ' checked' : ''}><span>${esc(label)}</span></label>`;
    const path = (name, label, folder = true) => `<label>${label}<span class="jc-inrow"><input name="${name}" class="code" value="${esc(v[name] || '')}" autocomplete="off" spellcheck="false" list="jcPaths"><button type="button" class="jc-browse" data-pick="${name}" data-folder="${folder}">Browse…</button></span></label>`;
    if (tpl === 'clean') {
      const list = cleanersFor(probe), on = v.cleaners || [], sz = o.sizes || {};
      const tick = '<svg class="jc-tick" viewBox="0 0 12 12" width="11" height="11" aria-hidden="true"><path d="M2.5 6.5l2.2 2.2 4.8-5"/></svg>';
      const cl = (id, name, glyph, title) => `<label class="jc-cl" title="${esc(title)}"><input type="checkbox" name="cleaners" value="${id}"${on.includes(id) ? ' checked' : ''}><span><i class="jc-glyph" aria-hidden="true">${glyph}</i><b>${esc(name)}</b>${sz[id] ? `<em>${fmtBytes(sz[id])}</em>` : ''}${tick}</span></label>`;
      return `<fieldset class="jc-tpl"><legend>What to clean</legend><div class="jc-tpl-h"><span class="job-hint">Pick any. Each runs in turn; one failing doesn’t stop the rest.</span><button type="button" class="linkish" data-allcl>Select all</button></div>
        <div class="jc-cls">${list.map(c => cl(c.id, c.name, c.glyph, probe?.cleaners?.[c.id] || c.name)).join('')}${cl('folder', 'Custom folder…', icon('folder', 14), 'Files in a folder you pick, not touched for N days')}</div>
        ${list.length ? '' : '<div class="job-hint">None of pnpm, npm, yarn, Homebrew, Go, pip or Docker is installed: a folder can still be cleaned.</div>'}
        <div class="jc-folder" ${on.includes('folder') ? '' : 'hidden'}><div class="jc-row">${path('dir', 'Folder')}<label class="jc-narrow" title="Counted from when each file was added or last changed in this folder">Not touched here for<span class="jc-inrow"><input name="older" type="number" min="1" max="3650" value="${+v.older || 30}"> days</span></label></div>
        <div class="jc-dry" aria-live="polite"></div></div></fieldset>`;
    }
    if (tpl === 'backup') {
      const tools = [['rsync', 'rsync'], probe?.tools?.restic && probe.resticPassword && ['restic', 'restic'], ['copy', 'Plain copy']].filter(Boolean);
      return `<fieldset class="jc-tpl"><legend>Backup</legend><div class="jc-pills">${tools.map(([k, l]) => chip('tool', k, l, v.tool === k)).join('')}</div><div class="jc-row">${path('from', 'From')}${path('to', 'To')}</div></fieldset>`;
    }
    if (tpl === 'open') return `<fieldset class="jc-tpl"><legend>Open</legend><label>URL or app name<input name="target" value="${esc(v.target || '')}" placeholder="https://… or Notes" autocomplete="off"></label></fieldset>`;
    if (tpl === 'git') return `<fieldset class="jc-tpl"><legend>Repository</legend>${path('repo', 'Repo folder')}</fieldset>`;
    return '';
  }

  // the schedule picker, shared with Recipes: p a schedule, seg [[kind, label]], kinds the ones showing
  const scheduleHTML = (p, seg, kinds) => { const esc = escape; return `<div class="jc-seg" role="radiogroup" aria-label="Schedule"><span class="jc-seg-ind"></span>${seg.map(([k, l]) => `<button type="button" role="radio" data-k="${k}" aria-checked="${p.kind === k}"${k === 'keep' || kinds.includes(k) ? '' : ' hidden'}>${l}</button>`).join('')}</div>
    <input type="hidden" name="kind" value="${p.kind}">
    <div class="jc-when">
      <label data-kind="minutes hours" class="jc-inline">Every<input name="n" type="number" min="1" max="1440" value="${esc(p.n)}"><span data-kind="minutes">minutes</span><span data-kind="hours">hours</span></label>
      <label data-kind="hours" class="jc-inline">at minute<input name="minute" type="number" min="0" max="59" value="${esc(p.minute)}"></label>
      <div data-kind="weekly" class="jc-days" role="group" aria-label="Days">${[1, 2, 3, 4, 5, 6, 0].map(d => `<label class="jc-chip"><input type="checkbox" name="days" value="${d}"${daysOf(p).includes(d) ? ' checked' : ''}><span>${DAYS[d].slice(0, 3)}</span></label>`).join('')}</div>
      <label data-kind="monthly" class="jc-inline">on day<input name="day" type="number" min="1" max="31" value="${esc(p.day)}"></label>
      <label data-kind="daily weekly monthly" class="jc-inline">at<input name="time" type="time" value="${esc(p.time)}"></label>
      <label data-kind="cron" class="jc-inline jc-grow">Expression<input name="expr" class="code" value="${esc(p.expr || '')}" placeholder="m h dom mon dow"></label>
    </div>
    <div class="jc-sum"><b class="jc-sum-t"></b><div class="jc-next"></div></div>`; };
  // its fields as values, and its picture of them: which fields show, the words, the next runs
  const scheduleVals = f => { const fd = new FormData(f), v = Object.fromEntries(fd); v.days = fd.getAll('days').map(Number); return v; };
  function paintSchedule(f, v, sch, shown, keeps = '') {
    f.querySelectorAll('.jc-seg button').forEach(b => { if (b.dataset.k !== 'keep') b.hidden = !shown.includes(b.dataset.k); b.setAttribute('aria-checked', b.dataset.k === v.kind); });
    f.querySelectorAll('[data-kind]').forEach(x => { x.hidden = !x.dataset.kind.split(' ').includes(v.kind); });
    // a bad number left in a field that no longer shows would hold the form back
    f.querySelectorAll('.jc-when [data-kind][hidden] input').forEach(i => { if (i.validity?.valid === false) i.value = i.defaultValue; });
    f.querySelector('.jc-sum-t').textContent = v.kind === 'keep' ? keeps : summary(v);
    f.querySelector('.jc-next').html = (v.kind === 'keep' ? [] : nextRuns(v, new Date(), 3, sch)).map((d, i) => `<span style="--i:${i}">${fmtRun(d)}</span>`).join('');
    const b = f.querySelector('.jc-seg [aria-checked="true"]:not([hidden])'), ind = f.querySelector('.jc-seg-ind');
    ind.style.opacity = b ? 1 : 0;
    if (b) { ind.style.width = b.offsetWidth + 'px'; ind.style.transform = `translateX(${b.offsetLeft}px)`; }
  }
  // ← → along the kinds; answers the one to go to
  function scheduleKey(e, f) {
    if (!['ArrowLeft', 'ArrowRight'].includes(e.key)) return null;
    e.preventDefault();
    const bs = [...f.querySelectorAll('.jc-seg button:not([hidden])')], i = bs.findIndex(b => b.dataset.k === f.kind.value);
    const b = bs[(i + (e.key === 'ArrowRight' ? 1 : bs.length - 1)) % bs.length];
    b.focus();
    return b.dataset.k;
  }

  // path fields: completion as you type ~/ or / (a command completes its last word) and the Browse… buttons
  function wirePaths(f, list) {
    const complete = debounce(async input => {
      const v = input.value, w = input.name === 'command' ? v.match(/(\S*)$/)[1] : v;
      if (!/^(~\/|\/)/.test(w)) { list.html = ''; return; }
      const r = await sourceAction('jobs', 'complete', { prefix: w }, () => {});
      if (input.value !== v) return;
      list.html = (r?.items || []).map(x => `<option value="${escape(v.slice(0, v.length - w.length) + x)}">`).join('');
    }, 120);
    f.addEventListener('input', e => { if (e.target.getAttribute('list') === list.id) complete(e.target); });
    f.addEventListener('click', async e => {
      const b = e.target.closest('[data-pick]');
      if (!b) return;
      const r = await sourceAction('jobs', 'pick', { folder: b.dataset.folder === 'true' });
      const input = r?.path && f.elements[b.dataset.pick];
      if (!input) return;
      input.value = b.dataset.pick === 'command' ? qpath(r.path) : r.path.replace(/\/$/, '');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
  }

  // j: the job to edit (null: a new one); o: { schedulers, probe, taken, tpl, values }
  function formHTML(j, schedulers, o = {}) {
    const esc = escape, edit = !!j;
    const p = Object.assign({}, defaults, j ? fromSchedule(j) : TEMPLATES[o.tpl || 'custom'].sched);
    const cmd = commandOf(j), sched = j ? j.kind : (o.scheduler || schedulers[0]);
    const kinds = presetsFor(sched);
    const seg = (p.kind === 'keep' ? [['keep', 'Current']] : []).concat(PRESETS);
    const steps = edit ? STEPS.slice(1) : STEPS, at = edit ? 'review' : 'pick';
    return `<form class="modal jc job-form" tabindex="-1" novalidate role="dialog" aria-label="${edit ? 'Edit job' : 'New job'}" data-step="${at}">
      <div class="modal-header"><div class="modal-title">${edit ? `Edit <span class="code">${esc(j.kind === 'cron' ? 'cron line' : j.label)}</span>` : 'New job'}</div>
        <span class="jc-keys" aria-hidden="true"><kbd>⌘</kbd><kbd>↵</kbd> ${edit ? 'save' : 'create'}</span><button type="button" class="modal-close" data-close aria-label="Close">&times;</button></div>
      <ol class="jc-steps" aria-label="Steps">${steps.map((k, i) => `<li><button type="button" data-go="${k}"${k === at ? ' aria-current="step"' : ''}><span class="jc-dot">${i + 1}</span>${STEP_NAMES[k]}</button></li>`).join('')}</ol>
      <div class="jc-body">
      ${edit ? '' : `<section class="jc-step" data-s="pick"><p class="jc-lead">Start from a template. Everything stays editable.</p>${cardsHTML()}</section>`}
      <section class="jc-step" data-s="what">
        <div class="jc-tplbox"></div>
        <label class="jc-cmd">Command<span class="jc-inrow"><input name="command" class="code" required autocomplete="off" spellcheck="false" list="jcPaths" placeholder="~/bin/backup.sh --quiet" value="${esc(cmd.text)}"${cmd.editable ? '' : ' disabled title="Only a /bin/sh -c job\'s command can be edited here"'}>
          <span class="jc-check" aria-live="polite"></span>${cmd.editable ? '<button type="button" class="jc-browse" data-pick="command" data-folder="false">Browse…</button>' : ''}</span></label>
        <datalist id="jcPaths"></datalist>
      </section>
      <section class="jc-step jc-sec" data-s="when"><span class="jc-h">Schedule</span>
          ${scheduleHTML(p, seg, kinds)}
      </section>
      <section class="jc-step" data-s="review" tabindex="-1" aria-label="Review">
        <div class="jc-card-sum"><div class="jc-cs-row"><span class="jc-cs-k">Name</span><span class="jc-cs-name"><b class="jc-cs-nice"></b><small class="code jc-cs-label"></small></span></div><div class="jc-cs-row"><span class="jc-cs-k">Runs</span><b class="code jc-cs-what"></b></div><div class="jc-cs-row"><span class="jc-cs-k">When</span><b class="jc-cs-when"></b></div></div>
        ${!edit && schedulers.includes('cron') ? `<div class="jc-schedbox"><span class="jc-h2">Scheduler</span><div class="jc-sched" role="radiogroup" aria-label="Scheduler">${['launchd', 'cron'].filter(x => schedulers.includes(x)).map(x => `<label><input type="radio" name="scheduler" value="${x}"${x === sched ? ' checked' : ''}><span>${x}${x === 'launchd' ? '<em>Recommended</em>' : ''}</span></label>`).join('')}</div>
          <span class="job-hint jc-sched-hint"></span><span class="jc-sched-why"></span></div>` : ''}
        <details class="jc-more" data-for="launchd"><summary>More</summary><div class="jc-dbody">
          <label>Label<input name="label" class="code" required pattern="[A-Za-z0-9._\\-]+" placeholder="dev.hunt.backup" value="${esc(j?.kind === 'launchd' ? j.label : o.label || '')}"${edit ? ' disabled' : ''} spellcheck="false" autocomplete="off"><span class="jc-field-err"></span></label>
          <label class="jc-check-row"><input type="checkbox" name="runAtLoad"${p.runAtLoad ? ' checked' : ''}> Also run at login</label>
        </div></details>
        <details class="jc-adv" data-for="launchd"><summary>Advanced</summary><div class="jc-dbody">
          <div class="jc-row"><label>Working folder<input name="cwd" class="code" list="jcPaths" autocomplete="off" spellcheck="false" placeholder="~/" value="${esc(j?.cwd || '')}"></label>
            <label class="jc-narrow">Timeout<span class="jc-inrow"><input name="timeout" type="number" min="0" max="86400" value="${cmd.timeout || 0}"${cmd.editable ? '' : ' disabled'}><span class="jc-unit">s</span></span></label></div>
          <div class="jc-envbox"><span class="jc-h2">Environment</span><div class="jc-env"></div><button type="button" class="linkish jc-addenv" data-addenv>+ Add variable</button></div>
          <div class="jc-logbox"><label class="jc-check-row"><input type="checkbox" name="logOn"${!edit || j?.stdout ? ' checked' : ''}> Write a log</label><input name="log" class="code" aria-label="Log file" autocomplete="off" spellcheck="false" value="${esc(j?.stdout || '')}"></div>
        </div></details>
        <div class="job-hint" data-for="cron">Cron runs with a bare PATH: use full paths. % is sent literally (Hunt writes it as \\%).</div>
        <div class="jc-out" hidden><div class="jc-out-h"><span class="jc-h2">Test run</span><span class="jc-out-st"></span></div><pre></pre></div>
        <div class="jc-prev" hidden><pre></pre></div>
      </section>
      </div>
      <div class="job-form-err" role="alert"></div>
      <div class="modal-footer"><button type="button" class="btn-cancel jc-backbtn" data-back>Back</button><span class="jc-rv"><button type="button" class="jc-ghost jc-pv" data-preview aria-pressed="false">Preview</button><button type="button" class="jc-ghost" data-try>▶ Run once now</button></span><span class="jc-sp"></span>
        <span class="jc-why" aria-live="polite"></span><button type="button" class="btn-cancel" data-close>Cancel</button><button type="button" class="btn-primary jc-nextbtn" data-next>Next</button><button type="button" class="btn-primary jc-go" data-create>${edit ? 'Save' : 'Create'}</button></div>
      <div class="jc-done" aria-hidden="true"><svg viewBox="0 0 52 52"><circle cx="26" cy="26" r="24"/><path d="M15 27l7 7 15-15"/></svg></div>
    </form>`;
  }

  let probeCache = null;
  let probing = null;
  // a failed probe isn't kept: the next open asks again
  const probe = () => probeCache ? Promise.resolve(probeCache) : (probing ||= sourceAction('jobs', 'probe', {}, () => {}).then(r => { probing = null; if (r) probeCache = r; return r || { tools: {} }; }));
  let opening = false;
  const debounce = (f, ms) => { let t; return (...a) => { clearTimeout(t); t = setTimeout(() => f(...a), ms); }; };
  const reduced = () => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
  const fmtRun = d => d.toLocaleString(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });

  // the composer: a template, then one form for command, schedule and options. o: { tpl, cleaner }
  async function form(j, o = {}) {
    if (opening || document.querySelector('.jc-ov')) return;
    opening = true;
    const schedulers = Hunt.sourceData.jobs?.schedulers || ['launchd'];
    const taken = data().filter(x => x.kind === 'launchd').map(x => x.label);
    const pr = await probe().finally(() => { opening = false; });
    const cmd = commandOf(j);
    const el = document.createElement('div');
    el.className = 'modal-overlay jc-ov';
    el.style.display = 'flex';
    el.html = formHTML(j, schedulers, { taken });
    const f = el.querySelector('form'), body = f.querySelector('.jc-body'), err = f.querySelector('.job-form-err');
    const st = { tpl: j ? null : 'custom', vals: {}, cmdTouched: !!j, labelTouched: !!j };
    const steps = j ? STEPS.slice(1) : STEPS;
    const sizes = cleanerSizes(window.HuntViews?.storage?.cleanItems?.());
    const scheduler = () => j ? j.kind : f.scheduler?.value || 'launchd';

    // a step or template change grows or shrinks the sheet instead of jumping
    const morph = fn => {
      const h0 = body.offsetHeight;
      fn();
      if (reduced()) return;
      const h1 = body.scrollHeight;
      if (Math.abs(h1 - h0) < 2) return;
      body.style.height = h0 + 'px';
      void body.offsetHeight;
      body.style.height = h1 + 'px';
      body.addEventListener('transitionend', () => { body.style.height = ''; }, { once: true });
    };

    // ── schedule ──
    const vals = () => {
      const v = scheduleVals(f);
      v.cleaners = new FormData(f).getAll('cleaners');
      return v;
    };
    const setKind = k => {
      f.kind.value = k;
      if (k === 'hours' && +f.n.value > 23) f.n.value = 1;
      sync();
    };
    let schedTouched = false, dirty = false, busy = false, trying = false;
    f.querySelector('.jc-seg').onclick = e => { const b = e.target.closest('button'); if (b) { schedTouched = dirty = true; morph(() => setKind(b.dataset.k)); } };
    f.querySelector('.jc-seg').onkeydown = e => { const k = scheduleKey(e, f); if (k) { schedTouched = dirty = true; setKind(k); } };

    // ── env rows ──
    const envBox = f.querySelector('.jc-env');
    const addEnv = (k = '', v = '') => {
      const r = document.createElement('div');
      r.className = 'jc-envrow';
      r.html = `<input class="code" data-ek placeholder="NAME" value="${escape(k)}" spellcheck="false"><input class="code" data-ev placeholder="value" value="${escape(v)}" spellcheck="false"><button type="button" class="jc-x" aria-label="Remove">&times;</button>`;
      r.querySelector('.jc-x').onclick = () => { r.remove(); sync(); };
      envBox.appendChild(r);
    };
    f.querySelector('[data-addenv]').onclick = () => { addEnv(); envBox.lastChild.querySelector('input').focus(); };
    const envOf = () => Object.fromEntries([...envBox.children].map(r => [r.querySelector('[data-ek]').value.trim(), r.querySelector('[data-ev]').value]).filter(([k]) => k));
    if (j) Object.entries(j.env || {}).forEach(([k, v]) => addEnv(k, v));
    else if (pr.path) addEnv('PATH', pr.path); // launchd's PATH lacks Homebrew: most "command not found" starts here
    const env0 = JSON.stringify(envOf());

    // ── template ──
    const tplBox = f.querySelector('.jc-tplbox');
    const tplVals = (v = vals()) => Object.fromEntries(Object.keys(TEMPLATES[st.tpl]?.fields || {}).map(k => [k, v[k] ?? st.vals[k]]));
    // a clean's check, one call: the command the server would write (for the preview and Review) and,
    // with a folder, what that pass would remove now. A refusal shows inline and holds Next
    let checkN = 0;
    const checkClean = debounce(async () => {
      const n = ++checkN, clean = payload().clean, box = f.querySelector('.jc-dry'), folder = !!clean && 'dir' in clean;
      if (!clean) return;
      if (folder) { box.className = 'jc-dry busy'; box.textContent = 'Looking…'; }
      let e;
      const r = await sourceAction('jobs', 'dryrun', { clean }, m => { e = m; });
      if (n !== checkN || !isClean() || !el.isConnected) return; // newer picks were asked for
      st.buildErr = r ? '' : e || 'Hunt can’t build that clean';
      f.command.value = r?.command || '';
      if (folder) {
        box.className = `jc-dry ${r ? (r.count ? 'has' : 'none') : 'bad'}`;
        box.html = !r ? escape(st.buildErr) : !r.count ? `Nothing in there has gone untouched here for ${clean.days} days right now.`
          : `<b>${r.count.toLocaleString()} item${r.count === 1 ? '' : 's'} · ${fmtBytes(r.bytes)}</b> would go if it ran now${r.timedOut ? ' (timed out: counted so far only)' : r.partial ? ' (some folders couldn’t be read)' : ''}.<ul>${r.sample.map(s => `<li class="code">${escape(s)}</li>`).join('')}</ul>`;
      }
      sync();
    }, 250);
    const allLabel = () => { const b = f.querySelector('[data-allcl]'), bs = [...f.querySelectorAll('[name=cleaners]')]; if (b) b.textContent = bs.length && bs.every(x => x.checked) ? 'Select none' : 'Select all'; };
    const isClean = () => st.tpl === 'clean';
    const rebuild = () => {
      const p = tplPlan(st.tpl, tplVals(), { cmdTouched: st.cmdTouched, probe: pr });
      f.command.readOnly = p.clean;
      f.querySelector('.jc-cmd').hidden = p.clean;
      // a clean is built and guarded by Hunt: the command follows the picks
      if (p.clean) { f.querySelector('.jc-folder')?.toggleAttribute('hidden', !p.folder); allLabel(); checkClean(); }
      else if (p.command !== undefined) f.command.value = p.command;
    };
    const pickTpl = (k, extra = {}) => morph(() => {
      st.tpl = k; st.cmdTouched = false; st.labelTouched = false;
      const t = TEMPLATES[k];
      st.vals = Object.assign({}, t.fields || {}, extra);
      st.picked = true;
      if (k === 'clean') st.vals.cleaners = extra.cleaner ? [extra.cleaner] : [cleanersFor(pr)[0]?.id || 'folder'];
      if (k === 'backup') st.vals.tool = 'rsync';
      tplBox.html = tplHTML(k, st.vals, pr, { sizes });
      f.command.readOnly = false;
      f.querySelector('.jc-cmd').hidden = false;
      f.command.value = t.command || '';
      const s = Object.assign({}, defaults, t.sched);
      f.n.value = s.n; f.time.value = s.time; f.day.value = s.day;
      f.querySelectorAll('[name=days]').forEach(c => { c.checked = s.days.includes(+c.value); });
      setKind(s.kind);
      rebuild();
      autoLabel();
      which();
      sync();
      go('what', 1);
    });
    f.querySelector('[data-s="pick"]')?.addEventListener('click', e => { const c = e.target.closest('[data-tpl]'); if (c) { dirty = true; pickTpl(c.dataset.tpl); } });

    // ── steps ──
    const state = (v = vals()) => ({ tpl: st.tpl, picked: st.picked, buildErr: isClean() ? st.buildErr : '', v: { ...v, ...tplVals(v) }, command: f.command.value, editable: cmd.editable, scheduler: scheduler(), edit: !!j, taken });
    const why = f.querySelector('.jc-why'), nextBtn = f.querySelector('[data-next]');
    // the first focusable thing on a step
    const focusStep = k => {
      const sec = f.querySelector(`[data-s="${k}"]`);
      const el = k === 'pick' ? sec.querySelector(`[data-tpl="${st.tpl}"]`) || sec.querySelector('.jc-card')
        : k === 'when' ? sec.querySelector('.jc-seg [aria-checked="true"]')
        : k === 'review' ? sec
        : [...sec.querySelectorAll('input:not([type=hidden]):not([disabled]), button')].find(x => x.offsetParent);
      (el || f).focus({ preventScroll: true });
    };
    // dir: 1 slides in from the right, -1 from the left
    function go(k, dir) {
      const from = f.dataset.step;
      if (dir == null) dir = steps.indexOf(k) >= steps.indexOf(from) ? 1 : -1;
      morph(() => {
        f.dataset.step = k;
        const sec = f.querySelector(`[data-s="${k}"]`);
        if (k !== from) { sec.classList.remove('in-l', 'in-r'); void sec.offsetWidth; sec.classList.add(dir > 0 ? 'in-r' : 'in-l'); }
        f.querySelectorAll('.jc-steps [data-go]').forEach(b => b.toggleAttribute('aria-current', b.dataset.go === k));
        f.querySelector('[data-back]').hidden = steps.indexOf(k) === 0;
        err.textContent = '';
        sync();
        if (k === 'when') requestAnimationFrame(sync);
      });
      focusStep(k);
    }
    // forward only past steps that are ready; back always
    const tryGo = k => {
      const i = steps.indexOf(k), bad = steps.slice(0, i).find(x => stepError(x, state()));
      go(bad || k);
    };
    const next = () => { const k = f.dataset.step; if (k === 'review' || stepError(k, state())) return; go(steps[steps.indexOf(k) + 1], 1); };
    nextBtn.onclick = next;
    f.querySelector('[data-back]').onclick = () => { const i = steps.indexOf(f.dataset.step); if (i > 0) go(steps[i - 1], -1); };
    f.querySelector('.jc-steps').onclick = e => { const b = e.target.closest('[data-go]'); if (b) tryGo(b.dataset.go); };

    // ── checks: the program exists, the folder clean's dry run ──
    const check = f.querySelector('.jc-check');
    const which = debounce(async () => {
      const c = f.command.value.trim();
      if (!c) { check.html = ''; return; }
      const r = await sourceAction('jobs', 'which', { command: c }, () => {});
      if (!r || f.command.value.trim() !== c) return;
      check.className = `jc-check ${r.found ? 'ok' : 'warn'}`;
      check.textContent = r.found ? '✓' : '⚠';
      check.title = r.found ? `Runs ${r.path}` : `${r.name || 'The program'} isn't on this Mac's PATH`;
    }, 250);

    wirePaths(f, f.querySelector('#jcPaths'));

    // ── label ──
    const labelErr = f.querySelector('.jc-field-err');
    const autoLabel = () => {
      if (j || st.labelTouched) return;
      const t = TEMPLATES[st.tpl];
      f.label.value = uniqueLabel(t?.label ? t.label(tplVals()) : slug(f.command.value), taken);
    };
    const logDefault = () => `~/Library/Logs/Hunt/${f.label.value || 'job'}.log`;
    let logTouched = !!j;

    // ── previews ──
    const prev = f.querySelector('.jc-prev'), pvBtn = f.querySelector('[data-preview]');
    function payload() {
      const v = vals(), sch = scheduler();
      // an edit leaves the schedule exactly as written unless you changed it
      const schedule = scheduleToSend(v, sch, { edit: !!j, touched: schedTouched });
      const adv = { cwd: (v.cwd || '').trim(), env: envOf(), log: v.logOn ? (v.log || '').trim() : '', timeout: +v.timeout || 0 };
      // a clean goes as what was picked: sources/jobs.rs builds and guards the command
      const tv = tplVals(), folder = isClean() && tv.cleaners.includes('folder');
      const clean = isClean() ? { cleaners: tv.cleaners.filter(c => c !== 'folder'), ...(folder ? { dir: tv.dir, days: +tv.older } : {}) } : null;
      return { v, sch, schedule, adv, clean, command: f.command.value.trim() };
    }
    function paintPreview() {
      if (prev.hidden) return;
      const { v, sch, schedule, adv, command } = payload();
      prev.querySelector('pre').textContent = sch === 'cron'
        ? (schedule ? cronLine(schedule, command) : '# pick a schedule cron can run')
        : plistXML(plistOf({ label: j ? j.label : v.label, command, schedule: schedule || {}, ...adv }, pr.home));
    }
    pvBtn.onclick = () => morph(() => { prev.hidden = !prev.hidden; pvBtn.setAttribute('aria-pressed', !prev.hidden); paintPreview(); });

    // the friendly name the list will show, from the server's own rules
    let nameN = 0, lastLabel = null;
    let nameT;
    const nameOf = l => {
      const n = ++nameN;
      clearTimeout(nameT);
      nameT = setTimeout(async () => {
        const r = l ? await sourceAction('jobs', 'name', { label: l }, () => {}) : null;
        if (n === nameN && el.isConnected && scheduler() === 'launchd' && f.label.value.trim() === l) f.querySelector('.jc-cs-nice').textContent = r?.name || '';
      }, 150);
    };

    function sync() {
      const sch = scheduler(), kind = f.kind.value;
      f.querySelectorAll('[data-for]').forEach(x => { x.hidden = sch !== x.dataset.for; });
      const shown = presetsFor(sch);
      if (kind !== 'keep' && !shown.includes(kind)) return setKind('daily');
      f.label.required = !j && sch === 'launchd';
      const v = vals(), tv = tplVals(v);
      paintSchedule(f, v, sch, shown, j ? `Keeps: ${schedule(j.schedule, j.scope)}` : '');
      f.runAtLoad.disabled = kind === 'keep' || kind === 'login' || kind === 'keepalive';
      if (!j && !logTouched) f.log.value = logDefault();
      f.log.disabled = !f.logOn.checked;
      const le = !j && sch === 'launchd' ? labelError(f.label.value.trim(), taken) : '';
      labelErr.textContent = st.labelTouched || f.label.value ? le : '';
      f.label.toggleAttribute('aria-invalid', !!le);
      paintPreview();
      // the step's gate and the review card
      const s = state(v), k = f.dataset.step, why0 = k === 'review' ? '' : stepError(k, s);
      why.textContent = why0;
      nextBtn.disabled = !!why0;
      f.querySelector('.jc-cs-label').textContent = sch === 'cron' ? 'crontab line' : j ? j.label : f.label.value || '—';
      if (sch === 'cron' || j) { nameN++; clearTimeout(nameT); lastLabel = null; f.querySelector('.jc-cs-nice').textContent = j && sch !== 'cron' ? j.name || '' : ''; }
      else if (f.label.value.trim() !== lastLabel) nameOf(lastLabel = f.label.value.trim());
      const hint = f.querySelector('.jc-sched-hint');
      if (hint) {
        hint.textContent = SCHED_HINT[sch];
        const whys = [...f.querySelectorAll('[name=scheduler]')].map(r => { const w = schedWhy(v, r.value); r.disabled = !!w && !r.checked; r.parentElement.title = w || ''; return w; });
        f.querySelector('.jc-sched-why').textContent = whys.filter(Boolean).join('. ');
      }
      const cw = f.querySelector('.jc-cs-what');
      if (isClean()) { cw.textContent = [...cleanersFor(pr).filter(c => tv.cleaners.includes(c.id)).map(c => c.name), ...(tv.cleaners.includes('folder') ? [`${tv.dir} (older than ${+tv.older} days)`] : [])].join(', ') || '—'; cw.title = f.command.value; }
      else { cw.textContent = f.command.value || '—'; cw.title = ''; }
      f.querySelector('.jc-cs-when').textContent = f.querySelector('.jc-sum-t').textContent;
    }

    f.addEventListener('input', e => {
      const n = e.target.name;
      dirty = true;
      if (e.target.closest('.jc-sec') || n === 'runAtLoad') schedTouched = true;
      if (n === 'command') { st.cmdTouched = true; autoLabel(); which(); }
      else if (n === 'label') st.labelTouched = true;
      else if (n === 'log') logTouched = true;
      else if (TEMPLATES[st.tpl]?.fields && n in TEMPLATES[st.tpl].fields && n !== 'cleaners') { rebuild(); autoLabel(); which(); }
      sync();
    });
    f.addEventListener('change', e => {
      dirty = true;
      if (e.target.closest('.jc-sec') || e.target.name === 'runAtLoad') schedTouched = true;
      if (e.target.name === 'cleaners' || e.target.name === 'tool') { st.cmdTouched = false; morph(() => { rebuild(); autoLabel(); which(); sync(); }); }
      else if (e.target.name === 'scheduler') morph(sync);
      else sync();
    });

    f.addEventListener('click', e => {
      if (!e.target.closest('[data-allcl]')) return;
      const bs = [...f.querySelectorAll('[name=cleaners]')], all = bs.every(b => b.checked);
      bs.forEach(b => { b.checked = !all; });
      bs[0]?.dispatchEvent(new Event('change', { bubbles: true }));
    });

    // ── run once now: the same /bin/sh -c the job runs, its output inline ──
    const out = f.querySelector('.jc-out'), tryBtn = f.querySelector('[data-try]');
    const stopTry = () => { if (trying) sourceAction('jobs', 'tryStop', { run: trying }, () => {}); };
    tryBtn.onclick = async () => {
      if (trying) return stopTry();
      const { adv, clean, command, sch } = payload();
      if (!clean && !command) { err.textContent = 'Type a command first'; return; }
      if (clean && !await confirmDialog('Run this clean now?', 'It deletes what the preview lists, right away.', 'Run it')) return;
      morph(() => { out.hidden = false; });
      out.className = 'jc-out busy';
      out.querySelector('.jc-out-st').textContent = sch === 'cron' ? 'Running (no folder, env or log: cron gives none)…' : 'Running…';
      out.querySelector('pre').textContent = '';
      const run = trying = Math.random().toString(36).slice(2); tryBtn.textContent = '■ Stop';
      let e;
      const r = await sourceAction('jobs', 'try', { ...(clean ? {} : { command }), clean, advanced: sch === 'cron' ? {} : adv, run }, m => { e = m; });
      trying = false; tryBtn.textContent = '▶ Run once now';
      if (!el.isConnected) return;
      out.className = `jc-out ${r && r.code === 0 ? 'ok' : 'bad'}`;
      out.querySelector('.jc-out-st').textContent = r ? (r.code === 0 ? '✓ exit 0' : r.code === -1 ? '⚠ stopped' : `⚠ exit ${r.code}`) : '⚠ didn’t run';
      out.querySelector('pre').textContent = r ? ((r.stdout || '') + (r.stderr || '')).trim() || '(no output)' : e;
    };

    // ── close, keys, submit ──
    // never mid-save; a test run still going is stopped with it
    const close = () => { if (busy) return; stopTry(); el.classList.add('leave'); setTimeout(() => el.remove(), reduced() ? 0 : 160); };
    el.querySelectorAll('[data-close]').forEach(b => { b.onclick = close; });
    // a stray click outside only closes a sheet with nothing typed in it
    el.addEventListener('mousedown', e => { if (e.target === el && !dirty) close(); });
    el.onkeydown = e => {
      if (e.key === 'Escape') { e.preventDefault(); close(); }
      // ⌘↵ never from Template; from What only once a template was picked (or on an edit)
      else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        const k = f.dataset.step;
        if (k !== 'pick' && (j || st.picked || k === 'when' || k === 'review')) create();
      }
      // Enter in a text field moves on, or creates from Review; buttons and toggles keep their own Enter
      else if (e.key === 'Enter' && !e.shiftKey && !e.altKey && f.dataset.step !== 'pick' && e.target.tagName === 'INPUT' && !['checkbox', 'radio'].includes(e.target.type) && !e.target.hasAttribute('list')) { e.preventDefault(); f.dataset.step === 'review' ? create() : next(); }
    };
    f.onsubmit = e => e.preventDefault();
    f.querySelector('[data-create]').onclick = () => create();
    async function create() {
      if (busy || f.classList.contains('done')) return;
      err.textContent = '';
      if (!j && !f.label.value.trim() && scheduler() === 'launchd') f.label.value = uniqueLabel(TEMPLATES[st.tpl]?.label ? TEMPLATES[st.tpl].label(tplVals()) : slug(f.command.value), taken);
      // every step checked, whichever one is showing: the first that isn't ready opens with its reason
      const bad = firstBad(steps, state());
      if (bad) {
        if (bad === 'review' && scheduler() === 'launchd') { st.labelTouched = true; f.querySelector('.jc-more').open = true; }
        if (f.dataset.step !== bad) go(bad);
        err.textContent = stepError(bad, state());
        if (bad === 'review') {
          // the field stepError blamed: timeout is checked first, then the label
          const s = state(), toBad = s.scheduler === 'launchd' && !inRange(s.v.timeout || 0, 0, 86400);
          if (toBad) f.querySelector('.jc-adv').open = true;
          (toBad ? f.timeout : f.label).focus();
        }
        return;
      }
      const { v, sch, schedule: sched, adv, clean, command } = payload();
      const body = { schedule: sched };
      if (cmd.editable && !clean && (!j || command !== cmd.text)) body.command = command; // unchanged: the server keeps it as written
      if (sch === 'launchd') {
        if (!j) body.advanced = { ...adv, timeout: adv.timeout || undefined };
        else {
          // only what changed: an untouched log keeps separate stdout and stderr files
          const a = {};
          if (adv.cwd !== (j.cwd || '')) a.cwd = adv.cwd;
          if (JSON.stringify(adv.env) !== env0) a.env = adv.env;
          if (adv.log !== (j.stdout || '')) a.log = adv.log;
          if (cmd.editable && adv.timeout !== (cmd.timeout || 0)) a.timeout = adv.timeout;
          if (Object.keys(a).length) body.advanced = a;
        }
      }
      if (clean) body.clean = clean;
      if (j) body.id = j.id; else Object.assign(body, { scheduler: sch, label: v.label.trim() });
      const btn = f.querySelector('[data-create]');
      btn.disabled = busy = true;
      const ok = await sourceAction('jobs', j ? 'save' : 'create', body, m => { err.textContent = m; f.classList.remove('shake'); void f.offsetWidth; f.classList.add('shake'); });
      btn.disabled = false;
      if (!ok) { busy = false; return; }
      // a job you just made or saved shows, even if one like it was hidden
      if (sch === 'cron') Object.keys(hidden.map('jobs')).filter(k => k.startsWith('cron:') && k.endsWith(` ${command}`)).forEach(k => hidden.set('jobs', k, null));
      else hidden.set('jobs', j ? hideKey(j) : body.label, null);
      flash = sch === 'cron' ? command : (j ? j.label : body.label);
      f.classList.add('done');
      setTimeout(() => { busy = false; close(); showToast(ok.message || (j ? 'Job saved' : 'Job created')); }, reduced() ? 0 : 650);
    }

    document.body.appendChild(el);
    sync();
    requestAnimationFrame(sync);
    if (j) { which(); f.querySelector('[data-create]').focus(); }
    else if (o.tpl) pickTpl(o.tpl, o.cleaner ? { cleaner: o.cleaner } : {});
    else focusStep('pick');
  }

  // ask first where it can't be taken back lightly; true to go ahead
  // one wording for a row's button and the selection bar
  const WORDING = {
    delete: { verb: 'Delete', body: () => 'A backup is kept in Hunt\'s data folder.' },
    disable: { verb: 'Disable', body: (j, n) => n > 1 ? 'They won\'t run until you enable them.'
      : j.kind === 'cron' ? 'The line is commented out until you enable it.' : 'It stops and won\'t run until you enable it.' },
  };
  async function confirmAct(action, jobs, note = '') {
    const w = WORDING[action], j = jobs[0], n = jobs.length;
    if (!w) return true;
    return !!await confirmDialog(`${w.verb} ${n > 1 ? plural(n, 'job') : j.kind === 'cron' ? 'this cron line' : j.name || j.label}?`, w.body(j, n) + note, w.verb);
  }
  async function doAct(j, action) {
    const id = j.id, name = j.kind === 'cron' ? `cron: ${j.program}` : j.name || j.label;
    const r = action === 'enable' || action === 'disable'
      ? await sourceAction('jobs', 'toggle', { id, enable: action === 'enable' })
      : await sourceAction('jobs', action, { id });
    if (r) showToast(`${{ delete: 'Deleted', enable: 'Enabled', disable: 'Disabled', run: 'Started' }[action]} ${name}`);
  }
  async function reveal(id) { await sourceAction('jobs', 'reveal', { id }); } // a failure toasts from sourceAction
  async function act(id, action) {
    const j = data().find(x => x.id === id);
    if (j && await confirmAct(action, [j])) await doAct(j, action);
  }

  const FILTERS = [['all', 'All'], ['user', 'Mine'], ['app', 'App'], ['system-agent', 'System agents'], ['daemon', 'Daemons'], ['cron', 'Cron']];
  const SCOPE = { user: 'User', app: 'App', 'system-agent': 'System agent', daemon: 'Daemon' };
  const data = () => Hunt.sourceData.jobs?.jobs || [];
  const group = j => j.kind === 'cron' ? 'cron' : j.app ? 'app' : j.scope;
  let filter = 'all', open = null, showSystem = false, flash = null;
  const details = new Map();
  try { filter = localStorage.getItem('hunt:jobs-filter') || 'all'; showSystem = localStorage.getItem('hunt:jobs-system') === '1'; } catch {}
  // your own jobs (Mine and Cron) unless app and system ones are asked for
  const SYSTEM = ['app', 'system-agent', 'daemon'];
  const scoped = (all, sys) => sys ? all : all.filter(j => !SYSTEM.includes(group(j)));
  const filtersFor = sys => sys ? FILTERS : FILTERS.filter(f => !SYSTEM.includes(f[0]));

  // a non-zero exit while not running; negative is a signal (launchd stopping it), not a failure
  const failed = j => !j.pid && j.lastExit > 0;

  function status(j) {
    if (j.pendingHandoff) return '<span class="chip chip-idle" title="Log out and reopen Hunt after signing in to finish the rename">rename pending</span>';
    if (j.pid) return `<span class="chip chip-live" title="PID ${j.pid}">running</span>`;
    if (failed(j)) return `<span class="chip chip-dup" title="It last exited with status ${j.lastExit}">exit ${esc(String(j.lastExit))}</span>`;
    if (j.lastExit < 0) return `<span class="code" title="Last stopped by signal ${-j.lastExit}">stopped</span>`;
    if (j.loaded === false && j.kind === 'cron') return '<span class="chip chip-idle" title="Commented out by Hunt">disabled</span>';
    if (j.loaded === false) return '<span class="chip chip-idle" title="Not in launchctl list">not loaded</span>';
    if (j.loaded == null) return '<span class="code" title="Daemons run as root: only their plist can be read">—</span>';
    return '<span class="code">loaded</span>';
  }

  function detailHTML(j) {
    const d = details.get(j.id);
    const fact = (k, v) => v ? `<div><span>${k}</span><code title="${esc(v)}">${esc(v)}</code></div>` : '';
    const pre = (title, text) => `<div class="job-pre"><span>${title}</span><pre>${esc(text || '')}</pre></div>`;
    const log = (k, title) => j.kind === 'launchd' ? pre(title, j[k] ? (d ? d.error || d[k] || '(empty)' : 'Loading…') : 'No log configured') : '';
    const acts = `<div class="bulk-actions">${actionsOf(j).map(x => actBtn(x, 'bulk-btn')).join('')}</div>`;
    return `<tr class="app-detail job-detail"><td colspan="6">${acts}
      <div class="app-facts">${fact('Plist', j.path)}${fact('Program', j.program)}${fact('Stdout', j.stdout)}${fact('Stderr', j.stderr)}</div>
      ${j.kind === 'launchd' ? pre('launchctl print', d ? d.error || d.print : 'Loading…') : ''}${log('stdout', 'Output (tail)')}${log('stderr', 'Errors (tail)')}
    </td></tr>`;
  }

  // what a job offers, for both its ⋯ menu and its open detail: [label, onclick, class, data-v].
  // The id rides in data-id, never inside the script.
  function actionsOf(j) {
    const a = (act, l, cls = '') => [l, `HuntViews.jobs.act(this.dataset.id,'${act}')`, cls];
    return [
      editable(j) && ['Edit', 'HuntViews.jobs.edit(this.dataset.id)'],
      editable(j) && (j.loaded === false ? a('enable', 'Enable') : a('disable', 'Disable')),
      editable(j) && j.kind === 'launchd' && j.loaded && a('run', 'Run now'),
      j.kind === 'launchd' && j.stdout && ['View log', 'HuntViews.jobs.viewLog(this.dataset.id)'],
      j.kind === 'launchd' && j.path && ['Show plist in Finder', 'HuntViews.jobs.reveal(this.dataset.id)'],
      ['Copy label', `copyText(this.dataset.v, 'Label')`, '', j.label],
      j.program && ['Copy command', `copyText(this.dataset.v, 'Command')`, '', commandOf(j).text],
      editable(j) && a('delete', 'Delete', 'danger'),
    ].filter(Boolean).map(x => Object.assign(x, { id: j.id }));
  }
  const actBtn = (x, base = '') => { const [l, on, cls = '', v] = x;
    return `<button class="${base} ${cls}" onclick="${escape(on)}" data-id="${escape(x.id)}"${v != null ? ` data-v="${escape(v)}"` : ''}>${l}</button>`; };

  // the row's ⋯, the same markup as every other tab's
  function menuHTML(j, n) {
    const items = actionsOf(j).map(x => (x[2] === 'danger' ? '<div class="actions-divider"></div>' : '') + actBtn(x)).join('');
    return `<td class="actions-cell" style="text-align:right;">${rowMenu(`job-${n}`, items + hidden.item('jobs', ...hideEntry(j)))}</td>`;
  }

  // what create answers with and the row flashes for: the command for cron, else the label
  const made = j => j.kind === 'cron' ? j.program : j.label;
  // Hide's key, stable across reloads: a cron line's id is its position, so the line itself (schedule and command)
  // user jobs keep the bare label (keys hidden before scopes stay hidden); others carry the scope, so
  // hiding a daemon doesn't hide a user agent of the same label
  const hideKey = j => j.kind === 'cron' ? `cron:${j.schedule?.cron} ${j.program}` : j.scope === 'user' ? j.label : `${j.scope}:${j.label}`;
  // [key, label] Hide stores: the row ⋯ and the bulk bar both use it
  const hideEntry = j => [hideKey(j), j.name || j.label];
  // Hide keys before scopes were the bare label, and hid every job with it. Once: a bare key that a
  // non-user job carries becomes that job's scoped key; the bare key stays only while a user job has it
  // a marker in the same store (its own entry, so no "N hidden" list shows it): it runs once, and a later Show sticks
  function migrateHides(jobs) {
    const previous = hidden.map('jobs');
    const legacy = Object.keys(previous).filter(k => k.startsWith(HuntMigration.previousJobPrefix));
    if (legacy.length) {
      const labels = new Set(jobs.filter(j => j.scope === 'user' && j.kind === 'launchd').map(j => j.label));
      for (const key of legacy) {
        const dest = key.replace(HuntMigration.previousJobPrefix, 'dev.hunt.');
        if (!labels.has(key) && labels.has(dest)) {
          if (!Object.hasOwn(previous, dest)) previous[dest] = previous[key];
          delete previous[key];
          hidden.rewrite('jobs', previous);
        }
      }
    }
    if (hidden.has('jobs:meta', 'scopes')) return;
    hidden.rewrite('jobs:meta', { scopes: '1' });
    const m = hidden.map('jobs');
    for (const k of Object.keys(m)) {
      const same = jobs.filter(j => j.kind === 'launchd' && j.label === k);
      const others = same.filter(j => j.scope !== 'user');
      if (!others.length) continue;
      others.forEach(j => { m[hideKey(j)] = m[k]; });
      if (!same.some(j => j.scope === 'user')) delete m[k];
    }
    hidden.rewrite('jobs', m);
  }

  function rowHTML(j, n) {
    const hi = flash && made(j) === flash, main = j.name || j.label;
    return `<tr class="job-row${open === j.id ? ' is-open' : ''}${hi ? ' job-flash' : ''}" data-key="${esc(j.id)}" role="button" tabindex="0" aria-expanded="${open === j.id}">
      <td class="col-name"><span class="job-main"><span class="trunc" title="${esc(main)}">${esc(main)}</span>${j.origin ? `<span class="chip job-origin">${esc(j.origin)}</span>` : ''}</span>${main !== j.label ? `<span class="trunc job-sub" title="${esc(j.label)}">${esc(j.label)}</span>` : ''}</td>
      <td><span class="chip chip-mux">${j.kind === 'cron' ? 'cron' : SCOPE[group(j)]}</span></td>
      <td>${esc(schedule(j.schedule, j.scope))}</td>
      <td>${status(j)}</td>
      <td class="col-path"><span class="code trunc" title="${esc(j.program)}">${esc(j.program || '—')}</span></td>
      ${menuHTML(j, n)}
    </tr>${open === j.id ? detailHTML(j) : ''}`;
  }

  function render() {
    if (Hunt.tab !== 'jobs') return;
    const raw = Hunt.sourceData.jobs?.jobs;
    if (raw) migrateHides(raw);
    const inScope = raw && scoped(raw, showSystem), all = raw && hidden.drop('jobs', inScope, hideKey);
    if (!showSystem && SYSTEM.includes(filter)) filter = 'all';
    const q = searchInput.value.trim().toLowerCase();
    const list = (all || []).filter(j => (filter === 'all' || group(j) === filter)
      && (!q || [j.name, j.origin, j.label, j.program, j.path, schedule(j.schedule, j.scope)].join(' ').toLowerCase().includes(q)));
    const running = (all || []).filter(j => j.pid).length, broken = (all || []).filter(failed).length;
    document.getElementById('viewStats').html = all ? `
      <div class="stat"><span class="stat-value">${all.length}</span><span class="stat-label">jobs</span></div>
      ${running ? `<div class="stat"><span class="status-dot running"></span><span class="stat-value">${running}</span><span class="stat-label">running</span></div>` : ''}
      ${broken ? `<div class="stat stat-bad"><span class="status-dot bad"></span><span class="stat-value">${broken}</span><span class="stat-label">failed</span></div>` : ''}` : '';
    document.getElementById('viewTools').html = all ? '<button class="btn-cancel jobs-recipes" onclick="HuntRecipes.open()">' + svg('<path d="M12 3l2.3 5.7L20 11l-5.7 2.3L12 19l-2.3-5.7L4 11l5.7-2.3z"/>', 14) + 'Recipes</button><button class="btn-primary madd-icon" title="New job" aria-label="New job" onclick="HuntViews.jobs.create()">' + svg('<path d="M12 5v14M5 12h14"/>', 14) + '</button>' : '';
    setViewResult(list.length, (all || []).length);
    const seg = `<div class="subbar"><div class="subtabs" role="tablist">${filtersFor(showSystem).map(([k, l]) => `<button role="tab" class="txt" aria-selected="${filter === k}" onclick="HuntViews.jobs.setFilter('${k}')">${l}${k === 'all' ? '' : `<span class="seg-n">${(all || []).filter(j => group(j) === k).length}</span>`}</button>`).join('')}</div>
      ${hidden.control('jobs', '', (inScope || []).map(hideKey))}<label class="jobs-sys"><input type="checkbox" onchange="HuntViews.jobs.setSystem(this.checked)"${showSystem ? ' checked' : ''}> Show app &amp; system jobs</label></div>`;
    // a job just made or saved lights up once, then the highlight goes
    if (flash && list.some(j => made(j) === flash)) { const f = flash; setTimeout(() => { if (flash === f) { flash = null; } }, 2400); }
    document.getElementById('jobsView').html = seg + (list.length ? `
      <div class="scroll"><table class="jobs-table">
        <thead><tr><th>Job</th><th>Kind</th><th>Schedule</th><th>Status</th><th>Runs</th><th></th></tr></thead>
        <tbody>${list.map(rowHTML).join('')}</tbody>
      </table></div>`
      : !all ? skeleton() : q ? emptyMatch('jobs')
      : !all.length && inScope.length ? hidden.empty('jobs', inScope.length)
      : emptyHero({ title: 'No scheduled jobs here', text: 'launchd agents and daemons and your crontab show up here, with when they run and their logs.', act: ['Browse recipes', 'HuntRecipes.open()'] }));
    window.HuntRecipes?.refresh();
  }

  async function toggle(id) {
    open = open === id ? null : id;
    details.delete(id); // a reopened row reads it fresh
    render();
    if (!open || data().find(j => j.id === id)?.kind !== 'launchd') return; // cron has nothing more to fetch
    let error;
    const r = await sourceAction('jobs', 'detail', { id }, e => { error = e; });
    details.set(id, r || { error: `Couldn't read it: ${error}` });
    render();
  }

  // rows open on a plain click; ⌘/⇧-clicks and clicks while selecting belong to js/selection.js
  const host = typeof document !== 'undefined' && document.getElementById?.('jobsView');
  const opener = e => {
    const row = e.target.closest?.('tr.job-row');
    if (!row || e.target.closest('button, a, input')) return;
    if (e.type === 'keydown') { if (e.key !== 'Enter' && e.key !== ' ') return; e.preventDefault(); }
    else if (e.metaKey || e.shiftKey || document.body.classList.contains('selecting')) return;
    toggle(row.dataset.key);
  };
  host?.addEventListener?.('click', opener);
  host?.addEventListener?.('keydown', opener);

  // ── selection (js/selection.js) ──
  function pick(key) {
    const j = data().find(x => x.id === key);
    return j && !hidden.has('jobs', hideKey(j)) && { kind: 'job', name: j.label, raw: j, facts: { kind: j.kind === 'cron' ? 'cron' : SCOPE[group(j)], schedule: schedule(j.schedule, j.scope), program: j.program, plist: j.path } };
  }
  // the same enable / disable / delete a row offers, for your own jobs only, one confirm and one request
  // (crontab ids are line positions: the server rewrites all of them in one go)
  // shown: the keys on screen (js/selection.js). Every action takes those only: a pick the search or the
  // system toggle hides is left as it is, and stays selected
  function bulk(items, shown) {
    const vis = shown ? items.filter(i => shown.has(i.raw.id)) : items, visIds = new Set(vis.map(i => i.raw.id));
    const off = items.filter(i => !visIds.has(i.raw.id)).map(i => i.raw.id);
    // app jobs join enable / disable / delete only when nothing but app jobs is picked
    const sel = vis.map(i => i.raw).filter(editable), own = sel.filter(j => !j.app);
    const mine = own.length ? own : sel, skipped = sel.length - mine.length;
    const note = skipped ? ` Applies to ${mine.length} of your jobs · ${plural(skipped, 'app job')} skipped.` : '';
    const keep = ids => { if (ids.length) { window.HuntSelection?.set(ids); return false; } };
    // Hide is view-only (localStorage), so it takes any job, app and system ones too
    const hide = vis.length && { label: 'Hide', title: 'Hide from this list. Nothing changes in launchd or cron', run: () => {
      hidden.hideAll('jobs', Object.fromEntries(vis.map(i => hideEntry(i.raw))));
      showToast(`Hid ${plural(vis.length, 'job')}${off.length ? ` · ${off.length} not on screen left as is` : ''}`);
      return keep(off);
    } };
    const run = (op, verb) => async () => {
      if (!await confirmAct(op, mine, note)) return false;
      const r = await sourceAction('jobs', 'bulk', { op, ids: mine.map(j => j.id) });
      if (!r) return false;
      const failed = r.failed || [];
      showToast(`${verb}d ${r.done}${failed.length ? `, ${failed.length} failed: ${failed[0].error}` : ''}`, failed.length ? 'warn' : undefined);
      // the ones that failed stay selected, to retry or look at, and so do the ones not on screen
      return keep([...failed.map(f => f.id), ...off]);
    };
    const ops = mine.length ? [
      mine.some(j => j.loaded === false) && { label: 'Enable', run: run('enable', 'Enable') },
      mine.some(j => j.loaded !== false) && { label: 'Disable', run: run('disable', 'Disable') },
      { label: 'Delete', danger: true, run: run('delete', 'Delete') },
    ].filter(Boolean) : [];
    const acts = [...ops.slice(0, -1), hide, ...ops.slice(-1)].filter(Boolean);
    // say who the actions skip; nothing when it's every pick
    acts.note = [off.length && acts.length && `Only the ${vis.length} on screen`,
      ops.length && mine.length < vis.length && `${ops.map(a => a.label).join(', ')}: ${mine.length} of your jobs`].filter(Boolean).join(' · ');
    return acts;
  }

  const api = { render, pick, rowHTML, menuHTML, actionsOf, scoped, filtersFor, reveal, setSystem(on) { showSystem = !!on; try { localStorage.setItem('hunt:jobs-system', on ? '1' : '0'); } catch {} render(); }, bulk, toggle, schedule, toSchedule, fromSchedule, nextRuns, summary, slug, labelError, uniqueLabel, plistXML, plistOf, cronLine, cleanersFor, cleanerForStorage, autoCleaner, scheduleToSend, TEMPLATES, stepError, firstBad, cleanerSizes, tplPlan, STEPS, commandOf, presetsFor, schedWhy, formHTML, PRESETS, SCHED_HINT, scheduleHTML, scheduleVals, paintSchedule, scheduleKey, wirePaths, debounce, probe, data, editable, status, show(j) { // whatever was hiding it
    flash = made(j); filter = 'all'; hidden.set('jobs', hideKey(j), null); document.getElementById('clearBtn')?.click(); render();
  }, confirmAct, doAct, fmtRun, defaults, act, viewLog: id => sourceAction('jobs', 'log', { id }), create: o => form(null, o || {}), edit: id => {
    const j = data().find(x => x.id === id);
    if (j) j.recipe && !j.recipe.edited && window.HuntRecipes?.has(j.recipe.id) ? HuntRecipes.open({ job: j }) : form(j);
  }, leave() { details.clear(); open = null; }, setFilter(f) { filter = f; try { localStorage.setItem('hunt:jobs-filter', f); } catch {} render(); } };
  if (typeof HuntViews !== 'undefined') HuntViews.jobs = api;
  if (typeof module !== 'undefined') module.exports = api;
})();
