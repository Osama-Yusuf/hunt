// Recipes: ready-made jobs, browsed in the shared gallery (js/gallery.js) from the Jobs tab.
// This file has the words, the fields and the schedule to start from. src-tauri/src/sources/jobs/recipes.rs
// builds and checks every command: the page sends an id and its parameters, and shows what comes back.
(function (g) {
  const J = () => g.HuntViews.jobs;
  const line = d => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${d}</svg>`;
  const mark = d => `<svg viewBox="0 0 24 24" fill="currentColor"><path d="${d}"/></svg>`;
  const brand = k => typeof RUNTIME_ICONS === 'undefined' ? '' : mark(RUNTIME_ICONS[k]);
  const IC = {
    folder: line('<path d="M3 8V5h6l2 2h10v2M3 8h18l-1.6 11H4.6z"/><path d="M9.5 13.5l2.5 2.5 2.5-2.5M12 11v5"/>'),
    shot: line('<path d="M4 8V5h3M17 5h3v3M20 16v3h-3M7 19H4v-3"/><circle cx="12" cy="12" r="3.2"/>'),
    week: line('<rect x="4" y="5" width="16" height="15" rx="2.5"/><path d="M4 10h16M8 3v4M16 3v4M9 15l2 2 4-4"/>'),
    hammer: line('<path d="M13.5 8.5L5 17a2 2 0 0 0 3 3l8.5-8.5M11 6l3-3 7 7-2.5 2.5-2-2-2 .5-3-3z"/>'),
    phone: line('<rect x="7" y="3" width="10" height="18" rx="2.5"/><path d="M11 17.8h2"/>'),
    mug: line('<path d="M6 9h10v11H6zM16 11h2.5a1.5 1.5 0 0 1 1.5 1.5v3a1.5 1.5 0 0 1-1.5 1.5H16M9.5 12.5v4M12.5 12.5v4"/><path d="M6 9a2.6 2.6 0 0 1 1.6-4.6A3.6 3.6 0 0 1 14 5a2.3 2.3 0 0 1 2 4"/>'),
    list: line('<path d="M7 3h7l4 4v14H7z"/><path d="M14 3v4h4M10 12h5M10 16h5"/>'),
    copy: line('<rect x="8" y="8" width="12" height="12" rx="2.5"/><path d="M16 5V4H4v12h1"/>'),
    zip: line('<path d="M4 8h16v11H4zM3 4h18v4H3z"/><path d="M10 12h4"/>'),
    globe: line('<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c4.8 5 4.8 13 0 18M12 3c-4.8 5-4.8 13 0 18"/>'),
    cert: line('<rect x="5" y="11" width="14" height="9" rx="2.2"/><path d="M8 11V8a4 4 0 0 1 8 0v3M12 14.5v2"/>'),
    cup: line('<path d="M5 9h12v6a5 5 0 0 1-5 5h-2a5 5 0 0 1-5-5zM17 10.5h1.5a2.5 2.5 0 0 1 0 5H17M9 3v2.5M13 3v2.5"/>'),
    pnpm: mark('M0 0v7.5h7.5V0zm8.25 0v7.5h7.498V0zm8.25 0v7.5H24V0zM8.25 8.25v7.5h7.498v-7.5zm8.25 0v7.5H24v-7.5zM0 16.5V24h7.5v-7.5zm8.25 0V24h7.498v-7.5zm8.25 0V24H24v-7.5z'),
    npm: mark('M1.763 0C.786 0 0 .786 0 1.763v20.474C0 23.214.786 24 1.763 24h20.474c.977 0 1.763-.786 1.763-1.763V1.763C24 .786 23.214 0 22.237 0zM5.13 5.323l13.837.019-.009 13.836h-3.464l.01-10.382h-3.456L12.04 19.17H5.113z'),
    uv: mark('m0 .1058.0504 11.9496.0403 9.5597c.0055 1.3199 1.08 2.3854 2.4 2.3798l9.5596-.0403 5.9749-.0252.6075-.0026c1.316-.0056 2.3799-1.0963 2.3799-2.4123h1.0946v2.3894L24 23.9042 23.8992.005 12.9056.0513l.0463 9.5245v5.9637h-1.9583L11.04 9.584 10.9936.0594Z'),
    git: mark('M13.09 23.549a1.54 1.54 0 0 1-2.18 0L.451 13.089a1.54 1.54 0 0 1 0-2.179l7.191-7.19 2.733 2.733a1.85 1.85 0 0 0 .964 2.326v6.66a1.849 1.849 0 1 0 1.54 0V8.957l2.508 2.508a1.85 1.85 0 1 0 1.09-1.09l-2.634-2.634a1.85 1.85 0 0 0-2.378-2.377L8.73 2.63 10.91.451a1.54 1.54 0 0 1 2.179 0l10.459 10.46a1.54 1.54 0 0 1 0 2.179z'),
  };
  const CATEGORIES = [
    { id: 'tidy', name: 'Tidy up', blurb: 'Old files go to the Trash, so you can take them back.', icon: IC.folder },
    { id: 'dev', name: 'Developer caches', blurb: 'Each tool prunes its own. What you need is downloaded again.', icon: IC.hammer },
    { id: 'safe', name: 'Back up', blurb: 'Copies of what you would hate to lose.', icon: IC.copy },
    { id: 'every', name: 'Every day', blurb: 'Small chores, done before you sit down.', icon: IC.cup },
    { id: 'watch', name: 'Keep watch', blurb: 'A notification when something needs you.', icon: IC.globe },
  ];

  // ── Fields ──
  const dir = (name, label, value, hint = '') => ({ type: 'dir', name, label, value, hint });
  const days = (value, label = 'Left alone for', hint = '') => ({ type: 'num', name: 'days', label, value, unit: 'days', max: 3650, hint });
  const what = (label, ...options) => ({ type: 'pick', name: 'what', label, options, value: options[0][0] });
  const weekly = (time, d = 0) => ({ kind: 'weekly', days: [d], time });
  const tail = p => String(p).replace(/\/+$/, '').split('/').pop();
  const host = u => String(u).replace(/^[a-z]+:\/\//i, '').split(/[/?#]/)[0];

  // sched: where the schedule starts. dry: [button, words above what it answers]. label: what tells two of the same apart
  const RECIPES = [
    { id: 'folder', category: 'tidy', name: 'Clean a folder', blurb: 'Files nobody touched for a while move to the Trash. Any folder, your schedule.', icon: IC.folder, tint: '#e8743b', tags: ['Downloads', 'Any cache', 'Trash'],
      fields: [dir('dir', 'Folder', '~/Downloads'), days(30, 'Left alone for', 'Counted from when a file arrived or last changed.')], sched: weekly('10:00'), dry: ['Preview', 'go'], label: v => `clean ${tail(v.dir)}`,
      about: 'A subfolder goes only when everything in it is that old. Git repositories stay, and so do hidden files directly in the folder.' },
    { id: 'screenshots', category: 'tidy', name: 'Clear old screenshots', blurb: 'Screenshots and recordings leave the Desktop once they are old.', icon: IC.shot, tint: '#3f8efc', tags: ['Desktop', 'Trash'],
      fields: [dir('dir', 'Folder', '~/Desktop'), days(14)], sched: { kind: 'daily', time: '12:30' }, dry: ['Preview', 'go'], label: v => `screenshots ${tail(v.dir)}` },
    { id: 'weekly', category: 'tidy', name: 'Weekly cache clean', blurb: 'npm, pnpm, Yarn, Bun, pip, uv and CocoaPods in one switch. Already built into Hunt.', icon: IC.week, tint: '#14b8a6', tags: ['Settings'] },
    { id: 'docker', category: 'dev', name: 'Prune Docker', blurb: 'Build cache and leftovers go. Volumes and running containers stay.', icon: () => brand('docker'), tint: '#2496ed', tags: ['docker'],
      fields: [what('Prune', ['build', 'Build cache'], ['all', 'Also stopped containers and dangling images']), days(14, 'Older than', 'A container counts from the day it stopped.')], sched: weekly('09:00', 1), dry: ['Preview', 'raw'],
      about: 'Files kept inside a stopped container go with it. Volumes stay.' },
    { id: 'xcode', category: 'dev', name: 'Clear DerivedData', blurb: 'Builds of projects you stopped opening move to the Trash.', icon: IC.hammer, tint: '#147efb', tags: ['Xcode', 'Trash'],
      fields: [days(30)], sched: weekly('09:30', 1), dry: ['Preview', 'go'] },
    { id: 'simulators', category: 'dev', name: 'Remove dead simulators', blurb: 'Deletes simulators whose iOS version is no longer installed.', icon: IC.phone, tint: '#8e9aab', tags: ['Xcode'],
      sched: { kind: 'monthly', day: 1, time: '09:30' }, dry: ['Preview', 'raw'], about: 'What was inside those simulators goes too, and does not pass through the Trash.' },
    { id: 'brew-clean', category: 'dev', name: 'Clean up Homebrew', blurb: 'Old versions and downloads go.', icon: IC.mug, tint: '#fbb040', tags: ['brew'],
      fields: [days(30, 'Older than')], sched: weekly('11:00'), dry: ['Preview', 'raw'] },
    { id: 'pnpm', category: 'dev', name: 'Prune the pnpm store', blurb: 'Packages no project uses any more go.', icon: IC.pnpm, tint: '#f69220', tags: ['node'], sched: { kind: 'monthly', day: 1, time: '10:00' }, dry: ['Show its size', 'raw'],
      about: 'On pnpm’s global virtual store, a project not opened in a while may need pnpm install again.' },
    { id: 'npm', category: 'dev', name: 'Tidy the npm cache', blurb: 'Checks the cache and drops what is broken or unused.', icon: IC.npm, tint: '#cb3837', tags: ['node'],
      fields: [what('How much', ['tidy', 'Only what is unused'], ['all', 'Everything'])], sched: { kind: 'monthly', day: 1, time: '10:15' }, dry: ['Show its size', 'raw'] },
    { id: 'uv', category: 'dev', name: 'Prune the uv cache', blurb: 'Python packages and builds nothing points to go.', icon: IC.uv, tint: '#de5fe9', tags: ['python'], sched: { kind: 'monthly', day: 1, time: '10:30' }, dry: ['Show its size', 'raw'] },
    { id: 'go', category: 'dev', name: 'Clear the Go cache', blurb: 'The build cache, and modules if you like.', icon: () => brand('go'), tint: '#00add8', tags: ['golang'],
      fields: [what('Clear', ['build', 'Build cache'], ['all', 'Also downloaded modules'])], sched: { kind: 'monthly', day: 1, time: '10:45' }, dry: ['Show its size', 'raw'] },
    { id: 'cargo', category: 'dev', name: 'Clean idle Rust builds', blurb: 'cargo clean, for projects you have not built in a while.', icon: () => brand('rust'), tint: '#ce5b2c', tags: ['cargo', 'target'],
      fields: [dir('dir', 'Projects folder', '~/Projects', 'Looks up to five folders deep.'), days(30, 'Not built for')], sched: weekly('11:30'), dry: ['Preview', 'raw'], label: v => `cargo ${tail(v.dir)}` },
    { id: 'backup', category: 'safe', name: 'Back up a folder', blurb: 'A plain copy on a drive, in iCloud or beside it. Only changes are copied.', icon: IC.copy, tint: '#22a06b', tags: ['rsync', 'iCloud', 'External drive'],
      fields: [dir('from', 'Copy', '~/Documents'), dir('to', 'To', '~/Backups/Documents', 'A folder, or a drive under /Volumes.')], sched: { kind: 'daily', time: '20:00' }, dry: ['Preview', 'raw'], label: v => `backup ${tail(v.from)}`,
      about: 'Files you delete stay in the copy. A file you change is replaced there: for older versions, use dated archives.' },
    { id: 'zip', category: 'safe', name: 'Dated archives', blurb: 'One archive a day, and only the newest few are kept.', icon: IC.zip, tint: '#8b7355', tags: ['tar', 'Versions'],
      fields: [dir('from', 'Archive', '~/Documents'), dir('to', 'Save in', '~/Backups'), { type: 'num', name: 'keep', label: 'Keep the newest', value: 7, unit: 'archives', max: 365 }], sched: { kind: 'daily', time: '20:30' }, dry: ['Show its size', 'raw'], label: v => `archive ${tail(v.from)}` },
    { id: 'brewfile', category: 'safe', name: 'Save your Homebrew list', blurb: 'A Brewfile of everything installed, ready for a new Mac.', icon: IC.list, tint: '#fbb040', tags: ['brew', 'Brewfile'],
      fields: [dir('to', 'Save in', '~/Backups')], sched: weekly('10:30'), dry: ['Show the list', 'raw'] },
    { id: 'brew-update', category: 'every', name: 'Keep Homebrew current', blurb: 'Updates, upgrades and cleans up while you have breakfast.', icon: IC.mug, tint: '#fbb040', tags: ['brew', 'Updates'],
      fields: [what('Upgrade', ['tools', 'Command line tools'], ['all', 'Apps too'])], sched: { kind: 'daily', time: '08:00' }, dry: ['Show what is outdated', 'raw'] },
    { id: 'git-fetch', category: 'every', name: 'Fetch every repository', blurb: 'Your projects know about new commits before you do. Nothing is merged.', icon: IC.git, tint: '#f03c2e', tags: ['git'],
      fields: [dir('dir', 'Projects folder', '~/Projects', 'Looks up to five folders deep.')], sched: { kind: 'weekly', days: [1, 2, 3, 4, 5], time: '08:30' }, dry: ['Find repositories', 'raw'], label: v => `fetch ${tail(v.dir)}` },
    { id: 'awake', category: 'every', name: 'Stay awake', blurb: 'No sleep during the hours you choose, then back to normal.', icon: IC.cup, tint: '#b7791f', tags: ['caffeinate'],
      fields: [{ type: 'num', name: 'hours', label: 'For', value: 8, unit: 'hours', max: 24 }, what('Keep awake', ['system', 'The Mac, the screen may sleep'], ['screen', 'The screen too'])], sched: { kind: 'weekly', days: [1, 2, 3, 4, 5], time: '09:00' }, about: 'It starts at the time below. Closing the lid still sleeps a MacBook.' },
    { id: 'site', category: 'watch', name: 'Is my site up?', blurb: 'Tells you when it goes down, and when it is back.', icon: IC.globe, tint: '#22a06b', tags: ['Uptime', 'http'],
      fields: [{ type: 'text', name: 'url', label: 'Address', value: '', placeholder: 'https://example.com', wide: true }], sched: { kind: 'minutes', n: 5 }, dry: ['Check now', 'raw'], notify: true, label: v => `site ${host(v.url)}`,
      about: 'An error page counts as down. A Mac that is offline does not.' },
    { id: 'cert', category: 'watch', name: 'Certificate expiry', blurb: 'A daily look, and a warning while there is still time.', icon: IC.cert, tint: '#5b6fd6', tags: ['TLS', 'https'],
      fields: [{ type: 'text', name: 'host', label: 'Site', value: '', placeholder: 'example.com' }, { type: 'num', name: 'days', label: 'Warn me', value: 14, unit: 'days before', max: 365 }], sched: { kind: 'daily', time: '09:15' }, dry: ['Check now', 'raw'], notify: true, label: v => `certificate ${host(v.host)}` },
  ];
  const NEEDS = { pnpm: 'brew install pnpm', npm: 'brew install node', uv: 'brew install uv', go: 'brew install go', cargo: 'brew install rust', git: 'xcode-select --install' };
  const byId = id => RECIPES.find(r => r.id === id);
  const slug = s => String(s).toLowerCase().normalize('NFD').replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 40).replace(/-$/, '');
  // the job's launchd label. A second one like it gets a number
  const labelFor = (r, v, taken = []) => J().uniqueLabel(`dev.hunt.${slug(r.label ? r.label(v) : r.name) || r.id}`, taken);
  // keep alive would run a chore again the moment it ends
  const kindsFor = sch => J().presetsFor(sch).filter(k => k !== 'keepalive');

  // ── Markup ──
  // p_ keeps a recipe's days apart from the schedule's
  function fieldHTML(f, v) {
    const name = `p_${f.name}`, val = v[f.name] ?? f.value, hint = f.hint ? `<small>${esc(f.hint)}</small>` : '';
    if (f.type === 'pick') return `<fieldset class="gal-field wide rc-pick"><legend>${esc(f.label)}</legend><div class="jc-pills">${f.options.map(([k, l]) => `<label class="jc-pill"><input type="radio" name="${name}" value="${k}"${k === val ? ' checked' : ''}><span>${esc(l)}</span></label>`).join('')}</div></fieldset>`;
    if (f.type === 'num') return `<label class="gal-field">${esc(f.label)}<span class="rc-unit"><input name="${name}" type="number" min="1" max="${f.max}" value="${esc(val)}" required><i>${esc(f.unit)}</i></span>${hint}</label>`;
    if (f.type === 'dir') return `<label class="gal-field">${esc(f.label)}<span class="rc-dir"><input name="${name}" class="code" value="${esc(val)}" list="rcPaths" autocomplete="off" spellcheck="false" required><button type="button" class="jc-browse" data-pick="${name}" data-folder="true">Browse…</button></span>${hint}</label>`;
    return `<label class="gal-field${f.wide ? ' wide' : ''}">${esc(f.label)}<input name="${name}" value="${esc(val)}" placeholder="${esc(f.placeholder || '')}" autocomplete="off" autocapitalize="off" spellcheck="false" required>${hint}</label>`;
  }
  // the form for one recipe; job: the one being changed, or null for a new one
  function formHTML(r, job, schedulers = ['launchd']) {
    const v = job?.recipe.params || {}, sch = job ? job.kind : schedulers[0], p = { ...J().defaults, ...(job ? J().fromSchedule(job) : r.sched) };
    // a schedule set by hand that no button here stands for
    if (job && !kindsFor(sch).includes(p.kind)) p.kind = 'keep';
    const seg = (p.kind === 'keep' ? [['keep', 'Current']] : []).concat(J().PRESETS.filter(x => x[0] !== 'keepalive'));
    return `${r.about ? `<p class="rc-about">${esc(r.about)}</p>` : ''}
      ${r.fields ? `<div class="gal-fields">${r.fields.map(f => fieldHTML(f, v)).join('')}</div>` : ''}
      <section class="gal-sec rc-when"><h4>When</h4>${J().scheduleHTML(p, seg, kindsFor(sch))}
        ${!job && schedulers.includes('cron') ? `<div class="rc-sched"><div class="jc-sched" role="radiogroup" aria-label="Scheduler">${schedulers.map(x => `<label><input type="radio" name="scheduler" value="${x}"${x === sch ? ' checked' : ''}><span>${x}</span></label>`).join('')}</div><span class="job-hint"></span></div>` : ''}</section>
      <div class="gal-warn rc-note" hidden></div>
      <section class="gal-sec rc-out" hidden aria-live="polite"><h4></h4><pre class="gal-code"></pre></section>
      <section class="gal-sec"><h4>What it runs</h4><pre class="gal-code rc-cmd"></pre>
        <details class="rc-file"><summary></summary><pre class="gal-code"></pre></details></section>`;
  }
  // the jobs this recipe already made
  function madeHTML(jobs, on) {
    if (!jobs.length) return '';
    return `<h4>On your schedule</h4><ul>${jobs.map(j => `<li data-job="${esc(j.id)}"${on?.id === j.id ? ' class="on"' : ''}><div><b>${esc(titleOf(j))}</b><span>${esc(J().schedule(j.schedule, j.scope))}</span></div>${J().status(j)}
        ${j.recipe.edited ? '<span class="chip chip-idle" title="Its command was changed by hand">edited</span>' : ''}
        ${j.kind === 'launchd' && j.loaded ? '<button type="button" class="gal-act" data-do="run">Run now</button>' : ''}
        ${on?.id === j.id ? '' : '<button type="button" class="gal-act" data-do="edit">Edit</button>'}<button type="button" class="gal-act danger" data-do="delete">Remove</button></li>`).join('')}</ul>
      ${on ? '<button type="button" class="linkish" data-do="new">Set up another</button>' : ''}`;
  }
  const words = s => { s = String(s).replace(/^dev\.hunt\./, '').replace(/[-_.]+/g, ' '); return s.charAt(0).toUpperCase() + s.slice(1); };
  const titleOf = j => j.kind === 'cron' ? words(j.recipe.label) : j.name || words(j.label);

  // what a dry run answered, in words. go: a list of what would move to the Trash
  function outcome(kind, r) {
    const list = kind === 'go' && r.code === 0, text = ((r.stdout || '') + (list ? '' : r.stderr || '')).trim(), unread = list ? (r.stderr || '').trim() : '';
    if (r.code !== 0) return { bad: true, title: r.code === -1 ? 'It took too long and was stopped' : 'That didn’t work', text: text || `It ended with status ${r.code}` };
    if (kind !== 'go') return { title: 'Right now', text: text || 'Nothing to show. There is nothing to do right now.' };
    const all = text ? text.split('\n') : [], more = all.length - 12;
    return all.length ? { title: `${all.length} item${all.length === 1 ? '' : 's'} would go to the Trash`, text: all.slice(0, 12).join('\n') + (more > 0 ? `\nand ${more} more` : '') + (unread && `\n\nCouldn’t look inside, so these stay:\n${unread}`) }
      : { title: 'Nothing would move', text: unread ? `Couldn’t look inside, so these stay:\n${unread}` : 'Everything in there is newer than that.' };
  }

  const READING = 'One moment, Hunt is still reading the new job';

  // ── The gallery ──
  let gal = null, missing = [], target = null, page = null;
  const jobs = id => J().data().filter(j => j.recipe?.id === id);
  const taken = () => J().data().flatMap(j => [j.kind === 'launchd' && j.label, j.recipe?.label]).filter(Boolean);
  const items = () => RECIPES.map(r => ({ ...r, icon: typeof r.icon === 'function' ? r.icon() : r.icon,
    installed: r.id === 'weekly' ? typeof currentSettings !== 'undefined' && currentSettings?.weeklyClean === true : jobs(r.id).length > 0,
    badge: r.id === 'weekly' ? 'In Settings' : missing.includes(r.id) ? 'Not on this Mac' : '' }));

  // o: { pick: a recipe's id, job: the job to change }
  function open(o = {}) {
    target = o.job?.id || null;
    gal = g.HuntGallery.open({ title: 'Recipes', items: items(), categories: CATEGORIES, featured: ['folder', 'brew-update', 'site'], pick: o.job ? o.job.recipe.id : o.pick, onPick });
    sourceAction('jobs', 'recipes', {}, () => {}).then(r => { if (r) { missing = r.missing; gal.update({ items: items() }); } });
  }
  // Jobs calls this whenever its list changed
  function refresh() {
    if (!gal) return;
    if (!document.querySelector('.gal-ov')) { gal = null; return; } // closed: let go of it
    gal.update({ items: items() }); page?.refresh();
  }

  function onPick(item) {
    const r = byId(item.id);
    if (r.id === 'weekly') return {
      html: `<p class="rc-about">Hunt already does this one. Turn it on in Settings, under Storage, and once a week each tool cleans its own download cache. Your files, apps’ data and builds are never touched.</p>
        <div><button type="button" class="btn-primary">Open Settings</button></div>`,
      mount(f) { f.querySelector('button').onclick = () => openSettings().then(() => showPane('disk')); },
    };
    const start = jobs(r.id).find(j => j.id === target) || jobs(r.id).find(j => !j.recipe.edited) || null;
    target = null;
    let ctl;
    return {
      html: '<section class="gal-sec rc-made" hidden></section><div class="rc-body"></div><datalist id="rcPaths"></datalist>',
      primary: { label: start ? 'Save' : 'Create job', cancel: false, run: (f, progress) => ctl.save(progress) },
      actions: [r.dry && { label: r.dry[0], run: () => ctl.dry() }, r.notify && { label: 'Test notification', run: () => ctl.notify() }].filter(Boolean),
      mount(f, ui) { ctl = page = wire(r, start, f, ui); return () => { ctl.stop(); if (page === ctl) page = null; }; },
    };
  }

  function wire(r, job, f, ui) {
    const body = f.querySelector('.rc-body'), made = f.querySelector('.rc-made'), $ = s => body.querySelector(s);
    let touched = false, check = null, cronWhy = '', n = 0, running = false, dead = false, home = '~';
    const field = x => f.elements[`p_${x.name}`];
    const sch = () => job ? job.kind : f.elements.scheduler?.value || 'launchd';
    const params = () => Object.fromEntries((r.fields || []).map(x => [x.name, x.type === 'num' ? +field(x).value : field(x).value.trim()]));
    const label = () => job ? (job.kind === 'cron' ? job.recipe.label : job.label) : labelFor(r, params(), taken());
    const schedule = () => J().scheduleToSend(J().scheduleVals(f), sch(), { edit: !!job, touched });

    function load(j) {
      job = j; touched = false; cronWhy = '';
      body.innerHTML = formHTML(r, job, Hunt.sourceData.jobs?.schedulers);
      ui.label(job ? 'Save' : 'Create job');
      list(); ask();
    }
    const list = () => { const on = jobs(r.id); made.hidden = !on.length; made.html = madeHTML(on, job); };

    // everything the fields decide, without the server
    function paint() {
      const s = sch(), v = J().scheduleVals(f), kinds = kindsFor(s);
      if (v.kind !== 'keep' && !kinds.includes(v.kind)) { f.elements.kind.value = v.kind = 'daily'; }
      J().paintSchedule(f, v, s, kinds, job ? `Keeps: ${J().schedule(job.schedule, job.scope)}` : '');
      const why = v.kind === 'keep' ? '' : J().stepError('when', { v, scheduler: s });
      const empty = (r.fields || []).find(x => x.type !== 'pick' && !field(x).value.trim());
      const cron = !job && (cronWhy || J().schedWhy(v, 'cron')), radio = f.querySelector('[name=scheduler][value=cron]');
      if (radio) {
        radio.disabled = !!cron && !radio.checked;
        $('.rc-sched .job-hint').textContent = radio.disabled ? cron : J().SCHED_HINT[s];
      }
      const note = $('.rc-note'), gone = check?.missing || [], how = gone.map(t => NEEDS[t]).filter(Boolean)[0];
      const say = gone.length ? `This recipe needs ${gone.join(' and ')}, and this Mac doesn’t have ${gone.length > 1 ? 'them' : 'it'}.${how ? ` In a terminal: ${how}` : ''}` : check?.note || '';
      note.hidden = !say; note.textContent = say; note.classList.toggle('info', !gone.length);
      $('.rc-cmd').textContent = check?.command || (check?.error ? '' : ' ');
      $('.rc-cmd').parentElement.hidden = !!(empty || check?.error);
      file(s, v);
      ui.ready(empty ? `Fill in: ${empty.label.toLowerCase()}` : why || (check?.error ?? (gone.length ? `Needs ${gone.join(' and ')}` : check ? '' : ' ')));
    }
    function file(s, v) {
      const box = $('.rc-file'), sum = box.querySelector('summary'), sched = J().toSchedule(v, s);
      sum.textContent = s === 'cron' ? 'The line added to your crontab' : `The file: ~/Library/LaunchAgents/${label()}.plist`;
      // an edit's untouched schedule stays as it is on disk
      const when = sched || {}, env = { ...job?.env, PATH: check?.path || '' }, log = job ? job.stdout : `~/Library/Logs/Hunt/${label()}.log`;
      box.hidden = v.kind === 'keep' && s !== 'cron';
      box.querySelector('pre').textContent = !check?.command ? '' : s === 'cron' ? J().cronLine(v.kind === 'keep' ? job.schedule.cron : sched || '', check.command)
        : J().plistXML(J().plistOf({ label: label(), command: check.command, schedule: when, env, log }, home));
    }
    const fetchCheck = J().debounce(async at => {
      let error;
      const c = await sourceAction('jobs', 'recipeCheck', { id: r.id, params: params(), scheduler: sch(), label: label() }, m => { error = m; });
      if (dead || at !== n) return;
      check = c || { error };
      cronWhy = c?.cron || '';
      paint();
    }, 180);
    // the button waits for the server's word on what is typed now
    function ask() { check = null; paint(); fetchCheck(++n); }

    f.oninput = e => {
      if (e.target.closest('.jc-when')) { touched = true; return paint(); }
      if (e.target.name === 'scheduler' || e.target.name.startsWith('p_')) { stop(); $('.rc-out').hidden = true; if (e.target.name === 'scheduler') touched = true; ask(); }
    };
    const kind = k => { touched = true; f.elements.kind.value = k; if (k === 'hours' && +f.elements.n.value > 23) f.elements.n.value = 1; paint(); };
    body.onkeydown = e => { if (e.target.closest('.jc-seg')) { const k = J().scheduleKey(e, f); if (k) kind(k); } };
    f.onclick = async e => {
      const k = e.target.closest('.jc-seg button'), b = e.target.closest('[data-do]');
      if (k) return kind(k.dataset.k);
      if (e.target.closest('[data-stop]')) return stop();
      if (!b) return;
      if (b.dataset.do === 'new') return load(null);
      const j = J().data().find(x => x.id === b.closest('[data-job]')?.dataset.job);
      if (!j) return;
      // a command changed by hand belongs to the plain form
      if (b.dataset.do === 'edit') { if (!j.recipe.edited) return load(j); g.HuntGallery.close(); return J().edit(j.id); }
      if (!await J().confirmAct(b.dataset.do, [j])) return;
      b.disabled = true;
      await J().doAct(j, b.dataset.do);
      b.disabled = false;
    };

    // ── dry run: read only, stopped when you leave ──
    function stop() { if (running) { sourceAction('jobs', 'tryStop', { run: running }, () => {}); running = ''; } }
    async function dry() {
      if (!check || check.error || check.missing?.length) throw new Error(check?.error || 'Fill in the fields first');
      const out = $('.rc-out'), say = (t, x, cls = '') => { out.hidden = false; out.className = `gal-sec rc-out ${cls}`; out.querySelector('h4').innerHTML = `${esc(t)}${cls === 'busy' ? ' <button type="button" class="linkish" data-stop>Stop</button>' : ''}`; out.querySelector('pre').textContent = x; };
      const at = n;
      say('Looking…', ' ', 'busy');
      out.scrollIntoView({ block: 'center' });
      const run = running = Math.random().toString(36).slice(2);
      let error;
      const res = await sourceAction('jobs', 'recipeTry', { id: r.id, params: params(), run }, m => { error = m; });
      const stopped = running !== run;
      if (!stopped) running = '';
      if (dead || at !== n || !out.isConnected) return;
      if (stopped) { out.hidden = true; return; }
      const o = res ? outcome(r.dry[1], res) : { bad: true, title: 'That didn’t work', text: error };
      say(o.title, o.text, o.bad ? 'bad' : '');
      out.scrollIntoView({ block: 'center' });
    }
    async function notify() {
      const res = await sourceAction('jobs', 'recipeTry', { id: 'notify', params: {} }, m => { throw new Error(m); });
      if (res?.code !== 0) throw new Error(res?.stderr?.trim() || 'Couldn’t send it');
      ui.note('Sent. Nothing showed up? Allow Script Editor in System Settings, Notifications');
    }

    async function save(progress) {
      const was = job, name = label(), s = sch(), v = J().scheduleVals(f);
      progress(was ? 'Saving the job' : s === 'cron' ? 'Adding it to your crontab' : 'Writing the job and loading it');
      let error;
      const recipe = { id: r.id, params: params() };
      const res = await sourceAction('jobs', was ? 'save' : 'create', was ? { id: was.id, recipe, schedule: schedule() } : { scheduler: s, label: name, recipe, schedule: schedule() }, m => { error = m; });
      if (!res) throw new Error(error);
      if (res.message) showToast(res.message, 'warn');
      const next = J().nextRuns(v, new Date(), 1, s)[0], mine = () => jobs(r.id).find(j => j.kind === s && j.recipe.label === name);
      return {
        title: was ? 'Saved' : 'It’s on your schedule',
        text: `${v.kind === 'keep' ? J().schedule(was.schedule, was.scope) : J().summary(v)}.${next ? ` Next run: ${J().fmtRun(next)}.` : ''}`,
        actions: [s === 'launchd' && { label: 'Run it now', run: async () => { const j = mine(); if (!j) throw new Error(READING); await J().doAct(j, 'run'); } },
          { label: 'Show in Jobs', run: () => { const j = mine(); if (!j) throw new Error(READING); g.HuntGallery.close(); J().show(j); } }].filter(Boolean),
      };
    }

    J().wirePaths(f, f.querySelector('#rcPaths'));
    J().probe().then(p => { if (p?.home) { home = p.home; if (!dead && check) file(sch(), J().scheduleVals(f)); } });
    load(job);
    return { save, dry, notify, stop() { dead = true; stop(); },
      // the list behind it changed: a job removed elsewhere can't be saved over
      refresh() { if (job) { const now = J().data().find(j => j.id === job.id) || jobs(r.id).find(j => j.kind === 'cron' && j.recipe.label === job.recipe.label); if (!now) return load(null); job = now; } list(); } };
  }

  const api = { open, refresh, has: id => !!byId(id) && id !== 'weekly' };
  if (typeof module !== 'undefined') module.exports = { RECIPES, CATEGORIES, formHTML, madeHTML, labelFor, outcome, items };
  else g.HuntRecipes = api;
})(typeof window !== 'undefined' ? window : globalThis);
