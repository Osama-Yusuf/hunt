//! The dashboard is one set of files, written for the Mac. On the way out of the server this takes
//! out what Linux and Windows don't have yet and changes the Mac's words and keys. The files
//! themselves, and what a Mac serves, stay as they are.
//!
//! A tab that becomes ready loses its lines here. The test at the end fails when a rule stops
//! matching the files, or when the Mac's words show up in a page people see here.
use std::path::Path;

type Drops = &'static [(&'static str, &'static [&'static str])];
type Swaps = &'static [(&'static str, &'static [(&'static str, &'static str)])];

/// Lines left out of a file: every line that holds the text
const DROP: Drops = &[
    ("public/index.html", &[
        r#"<button data-pane="disk">"#, r#"<button data-pane="alerts">"#, r#"src="/js/alerts.js""#, r#"<button data-pane="editor">"#, r#"<button data-pane="agents">"#,
        r#"src="/js/views/app-market.js""#, r#"src="/js/views/clusters.js""#, "document.documentElement.classList.add('app')", // room for the Mac's window buttons
        "0.05% CPU", // measured on a Mac
        "Ask Hunt about this Mac", "Turn a discovered pattern", "Ask an agent about the selection",
        // the panes of Storage that aren't here
        r#"src="/js/views/uninstall.js""#, r#"src="/js/views/dupes.js""#, r#"src="/js/views/bin.js""#, r#"src="/js/views/compress.js""#, r#"src="/js/views/large.js""#,
    ]),
    ("js/onboarding.js", &["if (free) paintFree(free"]), // it would start a scan
    ("js/shortcuts.js", &["cmd: 'ask'"]),
    ("js/settings.js", &["  loadAgentModels();"]),
    ("js/views/containers.js", &["act: ['Browse apps', 'AppMarket.open()'],"]),
    ("js/views/vitals.js", &["net: { label: 'Network'"]),
    // nothing here can sign an action yet: that key lives in a Mac's Secure Enclave
    ("js/views/machines.js", &["['actions', 'Actions',", "['control', ICON.hand,"]),
    ("js/views/coding.js", &[r#"'<div class="actions-divider"></div>',"#]), // what's above it is hidden
];

/// Sessions on Windows are tmux's inside WSL, so without a distribution there is no such tab
const NO_SESSIONS: Drops = &[("public/index.html", &[r#"data-tab="sessions""#, "Click a <b>session</b>"]), ("js/tabprefs.js", &["{ id: 'sessions'"])];

/// With one, agents may run inside it, where Hunt doesn't look yet
const WSL: Swaps = &[
    ("js/views/coding.js", &[("ports and whether it needs you.'", "ports and whether it needs you. Agents inside WSL aren\\'t shown yet.'")]),
    ("js/views/home.js", &[
        ("agents. Nothing needs you.`", "agents. Nothing needs you. Agents inside WSL aren't shown yet.`"),
        ("<label>Agents · servers</label>", r#"<label title="Agents inside WSL aren't counted yet">Agents · servers</label>"#),
    ]),
];

/// Text changed in one file
const SWAP: Swaps = &[
    ("public/index.html", &[
        ("Switch within a tab: grouping, multiplexer, Containers/Images, app kind, agent state", "Switch within a tab: grouping, Containers/Images, agent state"),
        ("(also &#8997;[ &#8997;], or &#8963;1 &ndash; &#8963;<span data-k8s-n>9</span>)", "(also Alt [ Alt ])"),
        ("Hold &#8984; &#8997; &#8963;", "Hold Ctrl or Alt"),
        ("to copy it, right-click to open a terminal there.", "to copy it."),
        ("before, with restart<", "before<"),
        ("The update is downloaded and verified. Hunt restarts in a second.", "Opens its download page"),
    ]),
    // a newer version is something to download yourself
    ("js/settings.js", &[
        ("pill.style.display = ready ?", "pill.style.display = u.available ?"),
        ("`Restart to update to ${u.latest}`", "`Hunt ${u.latest} is out`"),
        ("$('updateBadge').addEventListener('click', installUpdate);", "$('updateBadge').addEventListener('click', () => window.open(update.url, '_blank'));"),
        // the outline follows the arrow keys
        ("showPane(btns[(i + (e.key === 'ArrowDown' ? 1 : btns.length - 1)) % btns.length].dataset.pane);",
         "const next = btns[(i + (e.key === 'ArrowDown' ? 1 : btns.length - 1)) % btns.length]; showPane(next.dataset.pane); next.focus();"),
    ]),
    ("views/history.html", &[]),
    ("views/lock.html", &[("Unlock with Touch ID", "Unlock")]),
    // the buttons HIDE takes out can't have focus, so the arrow keys would stop at them
    ("js/menus.js", &[
        ("[...menu.querySelectorAll('button:not([disabled])')]", "shownIn(menu, 'button:not([disabled])')"),
        ("menu.querySelector('button')?.focus()", "shownIn(menu, 'button')[0]?.focus()"),
    ]),
    ("js/keys.js", &[("{ Meta: 'meta', Alt: 'alt', Control: 'ctrl' }", "{ Control: 'meta', Alt: 'alt' }")]),
    ("js/tabprefs.js", &[("Docker containers and Kubernetes", "Docker and Podman containers, and Kubernetes"), ("Other Macs and servers", "Other computers and servers")]),
    ("js/views/containers.js", &[
        (", act: ['Browse apps', 'AppMarket.open()']", ""),
        ("tools.html = appsBtn + ", "tools.html = "),
        ("Looking for Docker", "Looking for Docker and Podman"),
        // without kubectl that side only offers to make a cluster
        ("kubectl() || Hunt.sourceData.k8s?.kubectl === false && !!Hunt.sourceData.containers?.available", "kubectl()"),
        ("Resource group  ⌃1–${KGROUPS.length}  ", "Resource group  "),
        ("docker compose pull && up -d`", "docker compose up -d --pull always`"),
    ]),
    ("js/views/machines.js", &[
        ("key gets in, and every action asks for Touch ID.", "key gets in, and it can only look."),
        ("Touch ID", "a signature"), // of the actions left out above: never shown
        ("press Return", "press Enter"),
    ]),
    ("js/views/coding.js", &[
        (", ['worktrees', 'Worktrees']", ""),
        ("return !!w?.app;", "return false;"), // no window to jump to on every desktop
        ("return 'no terminal';", "return w.detached ? 'no terminal' : 'terminal unknown';"),
        ("!canJump(a) && !a.where?.background &&", "a.where?.detached &&"),
    ]),
    ("js/history.js", &[(r#" oncontextmenu="event.preventDefault();openTerminal(this.dataset.path)""#, ""), (" · Right-click to open terminal", "")]),
    ("js/views/servers.js", &[
        (r#"'oncontextmenu="event.preventDefault();openTerminal(this.dataset.path)"', 'Click to copy \u00B7 Right-click to open terminal'"#, "'', 'Click to copy'"),
    ]),
    ("js/views/home.js", &[
        ("enableTile(net, 'net', !!network)", "enableTile(net, 'net', false)"),
        ("Click for who's using it", "The interface that reaches the internet"),
    ]),
    ("js/views/vitals.js", &[
        ("${!source && open === 'disk' ? space() : ''}", ""),
        (r"p => /^\/(System|usr|bin|sbin|Library\/Apple)\/|^\/private\/var\/run\/com\.apple\./.test(p || '')", "() => false"),
        ("macOS(g.path) ? 'macOS, running as you' : ", ""),
        ("system: ['macOS']", "system: ['the system or another user']"),
        ("g.path?.startsWith('/') && item('Show in Finder', `${V}.reveal('${g.pid}')`),", ""),
        (" g.path && item('Show in Finder', `${V}.app('reveal','${g.pid}')`),", ""),
        (r"'Traffic on every interface but loopback, so not Hunt talking to your dev servers. From macOS\'s nettop, which runs only while this is open.'", "''"),
    ]),
    ("js/terminal.js", &[
        // Ctrl C belongs to what runs in it, so copying is Ctrl Shift C, as in every terminal here. The page's own Ctrl Shift V pastes.
        ("$('termModal').addEventListener('keydown', e => e.stopPropagation());",
         "$('termModal').addEventListener('keydown', e => { e.stopPropagation(); if (e.metaKey && e.shiftKey && e.code === 'KeyC') { e.preventDefault(); document.execCommand('copy'); } });"),
    ]),
    ("js/onboarding.js", &[("${picked.has('storage') ? `<div class=\"ob-note\">", "${false ? `<div class=\"ob-note\">")]),
    // no bin to collect in, and one scan of all that's asked for
    ("js/views/storage.js", &[
        ("+ (demo ? '' : `<option value=\"${FOLDER}\">Scan a folder…</option>`)", ""),
        ("name: 'Macintosh HD'", "name: 'System drive'"), ("tree.n === 'Macintosh HD' ? 'Macintosh HD' : tree.n", "tree.n"),
        ("['macOS', d.system", "['System', d.system"), ("n: 'macOS'", "n: 'System'"), ("macOS: 'system'", "System: 'system'"),
        ("[vol ? 'Used' : 'Your files', files", "[vol ? roots().find(v => v.path === vol)?.with?.length ? 'Used on the whole disk' : 'Used' : 'Files', files"),
        ("Hidden by macOS", "Not counted"),
        ("Hard links and clones that", "Files with several names that"),
        ("Memory macOS moved to disk", "Memory moved to disk"),
        ("Reading it takes about half a minute; nothing changes.", "It only reads sizes; nothing changes."),
        ("const total = list.reduce((a, i) => a + i.size, 0), sel = list", "const total = list.reduce((a, i) => i.blocked ? a : a + i.size, 0), sel = list"), // what can't go isn't counted
        ("What npm, Homebrew, pip and friends", "What npm, pip, Cargo and friends"),
        // where a program runs, only a tick from after the row said so counts, and only for one clean
        ("unpicked = new Set(), chosen = new Set();", "unpicked = new Set(), chosen = new Set();\n  const running = i => !!i?.after?.includes('is running in this project');\n  const since = list => { for (const i of list) if (running(i) && !running(items?.find(o => o.id === i.id))) { chosen.delete(i.id); picked.delete(i.id); } return list; };"),
        ("items = c?.items || [];", "items = since(c?.items || []);"),
        ("l.map(i => [i.id, i.size, i.blocked])", "l.map(i => [i.id, i.size, i.blocked, i.after])"),
        ("    items = c.items;", "    items = since(c.items);"),
        ("{ id: i.id, step: activeStep }", "{ id: i.id, step: activeStep, byHand: chosen.has(i.id) && running(i) }"),
        ("li.classList.add('done'); li.querySelector('.st-st').innerHTML = I.check;", "li.classList.add('done'); li.querySelector('.st-st').innerHTML = I.check; chosen.delete(i.id);"),
        // nothing comes free before the Trash or the Recycle Bin is emptied
        ("of it (hard links or clones): that stays on disk until they go too\">shared, frees ${fmtBytes(i.size)}</em>", "of it (hard links): that stays on disk until they go too\">${fmtBytes(i.shared)} of it shared</em>"),
        ("${vol ? '' : `<div class=\"actions-divider\"></div><button class=\"danger\" data-st-action=\"bin\" data-path=\"${esc(s.path)}\" data-name=\"${esc(n.n)}\" data-size=\"${n.s}\" data-color=\"${s.fill}\"${demoOff()}>Add to the bin</button>`}", ""),
    ]),
];

const LINUX_DROP: Drops = &[
    ("public/index.html", &[r#"src="/js/views/recipes.js""#]), // written for the Mac's tools and folders
    ("js/views/jobs.js", &["{ id: 'brew'", "{ id: 'xcode'"]),
    // nothing raises another program's window, and nothing tells which is in front
    ("js/views/apps.js", &["btn('show', a.pid", "['Architecture'", "menu bar</span>", "Live.text(menus", "menu: ['No menu bar apps'"]),
    ("js/views/sessions.js", &["HuntViews.sessions.show(this.dataset.key)"]), // nothing raises another program's window on every desktop
];

const LINUX: Swaps = &[
    ("public/index.html", &[("Scheduled jobs: launchd and cron", "Scheduled jobs: systemd and cron")]),
    ("js/tabprefs.js", &[("tmux, Zellij, screen, Herdr, Rex · in Ghostty, iTerm2 and more", "tmux, Zellij, screen and herdr, attached or not"), ("Scheduled jobs: launchd and cron", "Scheduled jobs: systemd and cron")]),
    // each disk has its map
    ("js/views/storage.js", &[
        ("VOL_KIND[volKind(v)] || 'External'", "VOL_KIND[volKind(v)] || (v.with?.length ? `Shares its disk with ${esc(v.with.join(', '))}` : 'Disk')"),
        ("Show what the scan could identify", "In folders only another user or root may read, in another part of this disk, or kept by the file system"),
        ("macOS keeps this one private", "Not read: closed to you, or another disk"),
        ("const s = S(), notes = [];", "const s = S(), notes = [];\n    if (s.scan?.scanned > s.disk?.data * 1.02) notes.push('<div class=\"st-note\"><span>The files add up to more than the disk has in use: it compresses them, or copies share their space.</span></div>');"),
        ("Show in Finder</button>", "Show in file manager</button>"),
        ("'Put Back from the Trash if you change your mind'", "'Restore it from there if you change your mind. The space comes back when you empty it'"),
    ]),
    ("js/views/coding.js", &[("'Claude Code sessions can be resumed later", "'Servers its tools started may keep running. Claude Code sessions can be resumed later")]),
    ("js/views/sessions.js", &[
        ("[['Get tmux', 'brew install tmux'], ['Or Zellij', 'brew install zellij']]", "[]"),
        ("Install a terminal multiplexer and its sessions show up here", "Install tmux, Zellij or screen and its sessions show up here"),
    ]),
    ("js/views/containers.js", &[("hints: [['OrbStack', 'open -a OrbStack'], ['Docker Desktop', 'open -a Docker'], ['Colima', 'colima start']]",
        "hints: [['Docker', 'sudo systemctl start docker'], ['Podman', 'systemctl --user start podman.socket'], ['Let your user use Docker, then sign in again', 'sudo usermod -aG docker $USER']]")]),
    ("js/view-registry.js", &[("Search apps, bundle IDs, processes", "Search apps, app IDs, processes")]),
    ("js/views/apps.js", &[
        ("'Your apps, menu bar apps and background agents'], ['app', 'Apps', 'Apps with a Dock icon'], ['menu', 'Menu bar', 'Menu bar apps and agents without a Dock icon'], ['background', 'Background', 'Background-only processes macOS tracks as apps'], ['system', 'System', \"macOS's own menu bar items and background helpers\"]",
         "'Your apps and what they leave running'], ['app', 'Apps', 'Apps in your menu'], ['background', 'Background', 'Yours, started with the session or kept out of the menu'], ['system', 'System', \"The desktop's own background helpers\"]"),
        ("const [apps, menus, memory]", "const [apps, memory]"),
        ("a.path?.endsWith('.app') && btn('reveal', a.pid, ICON.finder, 'Show in Finder')", "a.path && btn('reveal', a.pid, ICON.finder, 'Show its folder')"),
        ("'Bundle ID')", "'App ID')"), ("Copy bundle ID", "Copy app ID"), ("['Bundle ID', a.bundleId]", "['App ID', a.bundleId]"), ("'bundle id': a.bundleId", "'app id': a.bundleId"),
        ("a.kind === 'menu' ? 'No Dock icon: lives in the menu bar or runs as an agent' : 'Background only'", "'Not in the menu'"),
        (" macOS services for it", " helpers"),
        ("A service macOS runs for this app alone, like WebKit\\'s page, GPU and network processes. Counted in its memory\">macOS service<", "Counted in its memory\">helper<"),
        ("Not part of the app: something it started, like a terminal\\'s shell.", "Something it started: not counted, and not ended with it."),
        ("It can ask to save first, like quitting from the Dock.", "This tells it to stop, and many apps obey without asking to save: unsaved work may be lost."),
        ("    if (await sourceAction('apps', action, { pid, started: a.startedAt }) && ASK[action])", "    if (ASK[action] && action !== 'forceQuit') showToast(`Waiting for ${a.name} to quit`);\n    if (await sourceAction('apps', action, { pid, started: a.startedAt }) && ASK[action])"),
        ("    let n = 0;\n    for (const i of items) if (await sourceAction('apps'", "    if (!force) showToast(`Waiting for ${items.length === 1 ? items[0].name : items.length + ' apps'} to quit`);\n    let n = 0;\n    for (const i of items) if (await sourceAction('apps'"),
        ("'Quits it, then opens it again.'", "'Quits it, then opens it again. Unsaved work may be lost.'"), ("'\\nAnything unsaved is lost.' : ''", "'\\nAnything unsaved is lost.' : '\\nUnsaved work may be lost.'"),
        ("No apps with a Dock icon", "No apps running"), ("Background-only helpers macOS tracks as apps show up here.", "Your apps that run without being in the menu show up here."),
        ("macOS's own menu bar items and background helpers show up here.", "The desktop's own background helpers show up here."),
    ]),
    ("js/views/jobs.js", &[
        ("return parts.join(' · ') || 'On demand';", "if (s.on) parts.push(s.on);\n    return parts.join(' · ') || 'On demand';"),
        ("? `On day ${c.Day} or any ${wd}${inMonth || ' of the month'}`", "? `On day ${c.Day} when it's a ${wd}${inMonth}`"),
        // the files are written in Rust, so the preview asks for them
        ("const cronLine = ", "let unitN = 0;\n  const unitText = (p, show) => { const n = ++unitN; setTimeout(async () => { if (n !== unitN) return; let why; const r = await sourceAction('jobs', 'preview', p, e => { why = e; }); if (n === unitN) show(r?.text || why || ''); }, 150); };\n  const cronLine = "),
        (": plistXML(plistOf({ label: j ? j.label : v.label, command, schedule: schedule || {}, ...adv }, pr.home));",
         ": prev.querySelector('pre').textContent;\n      if (sch === 'cron') unitN++;\n      else unitText({ ...(j ? { id: j.id } : { label: v.label }), command: cmd.editable && command !== cmd.text ? command : null, schedule, advanced: j ? { ...(adv.cwd !== (j.cwd || '') && { cwd: adv.cwd }), ...(JSON.stringify(adv.env) !== env0 && { env: adv.env }), ...(adv.log !== (j.stdout || '') && { log: adv.log }), ...(cmd.editable && adv.timeout !== (cmd.timeout || 0) && { timeout: adv.timeout }) } : adv }, t => { if (!prev.hidden) prev.querySelector('pre').textContent = t; });"),
        ("Object.entries(TEMPLATES).map(([k, t], i)", "Object.entries(TEMPLATES).filter(([k]) => k !== 'open').map(([k, t], i)"), // a service may have no screen to open it on
        ("`/usr/bin/ditto ${qpath(v.from)} ${qpath(v.to)}`", "`/usr/bin/mkdir -p ${qpath(v.to)} && /usr/bin/cp -a ${qpath(v.from.replace(/\\/?$/, '/.'))} ${qpath(v.to)}`"),
        ("pnpm, npm, Homebrew, Docker, a folder", "pnpm, npm, Docker, a folder"), ("None of pnpm, npm, yarn, Homebrew, Go,", "None of pnpm, npm, yarn, Go,"),
        (r#"<button type="button" class="jc-browse" data-pick="${name}" data-folder="${folder}">Browse…</button>"#, ""),
        (r#"${cmd.editable ? '<button type="button" class="jc-browse" data-pick="command" data-folder="false">Browse…</button>' : ''}"#, ""),
        ("Catches up on runs missed while the Mac slept; cron skips them.", "Catches up on runs missed while the computer was off or asleep; cron skips them."),
        ("Skips runs missed while the Mac slept; launchd catches them up.", "Skips runs missed while the computer was off or asleep; systemd catches them up."),
        ("~/Library/Logs/Hunt/", "~/.local/state/hunt/logs/"),
        ("['app', 'App'], ['system-agent', 'System agents'], ['daemon', 'Daemons']", "['system-agent', 'Login session'], ['daemon', 'System']"),
        ("'system-agent': 'System agent', daemon: 'Daemon'", "'system-agent': 'Login session', daemon: 'System'"),
        ("Show app &amp; system jobs", "Show system jobs"),
        ("run: 'Started' }[action]} ${name}`);", "run: 'Started' }[action]} ${name}${r.message ? `. ${r.message}` : ''}`);"),
        (r#"title="Not in launchctl list">not loaded<"#, r#"title="Not active, and not enabled">off<"#), (r#"'<span class="code">loaded</span>'"#, r#"'<span class="code">on</span>'"#),
        ("Daemons run as root: only their plist can be read", "Not known"),
        ("    if (j.loaded === false && j.kind === 'cron') return", "    if (j.idle && j.loaded) return '<span class=\"chip chip-idle\" title=\"No cron is running on this computer, so nothing starts this line\">not running</span>';\n    if (j.loaded === false && j.kind === 'cron') return"),
        ("j[k] ? (d ? d.error", "j[k] || k === 'stdout' ? (d ? d.error"), ("'No log configured'", "'In the output above'"), // without a file it's the journal's
        ("fact('Plist', j.path)", "fact('File', j.path)"), ("pre('launchctl print',", "pre('systemctl status',"), ("Show plist in Finder", "Show its folder"), ("plist: j.path", "file: j.path"),
        ("'<button class=\"btn-cancel jobs-recipes\" onclick=\"HuntRecipes.open()\">' + svg('<path d=\"M12 3l2.3 5.7L20 11l-5.7 2.3L12 19l-2.3-5.7L4 11l5.7-2.3z\"/>', 14) + 'Recipes</button><button class=", "'<button class="),
        // with neither systemd nor cron there is nothing to make one in
        ("getElementById('viewTools').html = all ? ", "getElementById('viewTools').html = all && Hunt.sourceData.jobs.schedulers.length ? "),
        ("create: o => form(null, o || {})", "create: o => Hunt.sourceData.jobs?.schedulers.length === 0 ? showToast('Neither systemd nor cron is running here, so there is nothing to make a job in', 'warn') : form(null, o || {})"),
        ("['Browse recipes', 'HuntRecipes.open()']", "Hunt.sourceData.jobs.schedulers.length && ['New job', 'HuntViews.jobs.create()']"),
        ("launchd agents and daemons and your crontab show up here", "systemd timers and services and your crontab show up here"),
        ("launchd", "systemd"),
    ]),
    ("js/dashboard.js", &[("Output goes to a pipe owned by its parent app,", "Output goes to a pipe or the system journal,")]),
    ("js/views/home.js", &[
        ("The whole Mac, like Activity Monitor's CPU load.", "The whole computer, all cores together."),
        ("The whole Mac: Activity Monitor's app memory + wired + compressed. Cached files aren't counted: macOS frees them on demand.",
         "The whole computer: total less available, as free counts it. Cached files aren't in it: the system frees them on demand."),
        ("Startup disk. Finder may show a little more free: it counts space macOS can purge. Click for what's reading and writing it",
         "The disk your system is on. 1 GB is a billion bytes, as df -H counts it. Click for what's reading and writing it"),
    ]),
    ("js/views/vitals.js", &[
        ("item('Show', `${V}.app('show','${g.pid}')`),", ""), ("'<div class=\"actions-divider\"></div>', item('Quit', `${V}.app(", "item('Quit', `${V}.app("),
        // Quit is a signal here, and many apps obey it without asking to save
        ("      after(await sourceAction('apps', action, { pid, started }));", "      if (action === 'quit' && !await confirmDialog(`Quit ${name}?`, 'Unsaved work may be lost.', 'Quit')) return;\n      if (action === 'quit') showToast(`Waiting for ${name} to quit`);\n      after(await sourceAction('apps', action, { pid, started }));"),
        ("like Activity Monitor. Grouped", "like top. Grouped"),
        (r"Memory like Activity Monitor. macOS processes show resident memory: macOS doesn\'t share their exact footprint.",
         "Memory each process holds alone. Libraries and files it shares with others aren\\'t counted, so top\\'s RES is higher."),
        (r"macOS doesn\'t share other users\' disk use, so its own services aren\'t listed.", r"Linux doesn\'t share other users\' disk use, so system services aren\'t listed."),
    ]),
];

const WINDOWS_DROP: Drops = &[
    ("public/index.html", &[r#"data-g="session""#]),
    ("js/views/vitals.js", &["disk: { label: 'Disk'", "disk: 'Reads and writes"]),
    ("js/views/sessions.js", &["<td>${s.ports.map("]),
    ("js/views/jobs.js", &["['Show plist in Finder'", "['View log'"]),
    ("js/views/apps.js", &["btn('show', a.pid", "btn('reveal', a.pid", "'Bundle ID')", "btn('restart', a.pid", "['Architecture'", "a => a.bundleId &&", "a => a.electron &&", "a => a.kind === 'background' &&",
        "<span class=\"stat-label\">menu bar</span>", "Live.text(menus", "menu: ['No menu bar apps'", "background: ['Nothing", "system: ['No system", "<div class=\"subtabs\""]),
];

const WINDOWS: Swaps = &[
    ("js/onboarding.js", &[(", ['apps', 'apps open']", "")]),
    ("js/views/containers.js", &[("hints: [['OrbStack', 'open -a OrbStack'], ['Docker Desktop', 'open -a Docker'], ['Colima', 'colima start']]",
        "hints: [['Docker Desktop', 'docker desktop start'], ['Podman', 'podman machine start']]")]),
    ("js/tabprefs.js", &[("tmux, Zellij, screen, Herdr, Rex · in Ghostty, iTerm2 and more", "tmux sessions inside WSL"), ("Scheduled jobs: launchd and cron", "What Task Scheduler runs, and when")]),
    // cut answers of Windows' terminal over ssh get typed into tmux, so a machine's sessions are only listed
    ("js/views/machines.js", &[
        (r#"<button class="mrowbtn" data-id="${m.id}" data-mux="${esc(t.mux)}" data-s="${esc(t.name)}" onclick="HuntViews.machines.attach(this.dataset.id, this.dataset.mux, this.dataset.s)">"#,
         r#"<div class="mrowbtn" style="pointer-events:none">"#),
        (r#"<span class="link">Attach ›</span></button>"#, "</div>"),
        ("(shellHint(m))}</div></section>", r#"(shellHint(m))}</div><p class="hcap mnote">Hunt can't attach to a machine's sessions from Windows yet, so it only lists them.</p></section>"#),
    ]),
    ("js/view-registry.js", &[("Search sessions, folders, branches, agents", "Search sessions, folders, agents"), ("Search apps, bundle IDs, processes", "Search apps, processes")]),
    ("js/views/servers.js", &[("python3 -m http.server", "python -m http.server")]), // python.org's installer adds no python3
    ("js/terminal.js", &[("DETACH_KEYS[params.mux] ?", "DETACH_KEYS[params.mux?.split(':')[0]] ?"), ("esc(DETACH_KEYS[params.mux])", "esc(DETACH_KEYS[params.mux.split(':')[0]])")]),
    // Task Scheduler's tasks in the Mac's form: one program instead of a shell's line, no log or variables of its own
    ("js/views/jobs.js", &[
        ("keepalive: 'launchd', boot", "keepalive: 'cron', boot"),
        ("if (s.cron) return cron(s.cron);", "if (s.text) return s.text;"),
        ("<td>${esc(schedule(j.schedule, j.scope))}</td>", "<td>${esc(schedule(j.schedule, j.scope))}${j.nextRun ? `<span class=\"trunc job-sub\">next ${esc(fmtRun(new Date(j.nextRun)))}</span>` : ''}</td>"),
        (" title=\"PID ${j.pid}\"", ""), ("j.pid", "j.running"),
        ("It last exited with status ${j.lastExit}", "How its last run ended"),
        ("exit ${esc(String(j.lastExit))}", "${j.lastExit > 65535 ? 'error 0x' + j.lastExit.toString(16) : 'exit ' + j.lastExit}"),
        ("Not in launchctl list\">not loaded<", "Turned off in Task Scheduler\">disabled<"),
        ("<span class=\"code\">loaded</span>", "<span class=\"code\">ready</span>"),
        ("fact('Plist', j.path)", "fact('Task', j.path)"),
        ("${fact('Stdout', j.stdout)}${fact('Stderr', j.stderr)}", "${fact('Folder', j.cwd)}${fact('Runs as', j.user)}${fact('Last run', j.lastRun && fmtRun(new Date(j.lastRun)))}${fact('Last result', j.lastExit != null && (j.lastExit > 65535 ? '0x' + j.lastExit.toString(16) : String(j.lastExit)) + (d?.result ? ': ' + d.result : ''))}${fact('Next run', j.nextRun && fmtRun(new Date(j.nextRun)))}"),
        ("pre('launchctl print'", "pre('Task definition'"),
        ("${log('stdout', 'Output (tail)')}${log('stderr', 'Errors (tail)')}", ""),
        ("['system-agent', 'System agents'], ['daemon', 'Daemons'], ['cron', 'Cron']", "['system-agent', 'System'], ['daemon', 'Windows']"),
        ("'system-agent': 'System agent', daemon: 'Daemon'", "'system-agent': 'System', daemon: 'Windows'"),
        ("launchd agents and daemons and your crontab show up here, with when they run and their logs.", "Tasks from Task Scheduler show up here, with when they run and how the last run ended."),
        ("['Browse recipes', 'HuntRecipes.open()']", "['New job', 'HuntViews.jobs.create()']"),
        ("Nothing changes in launchd or cron", "Nothing changes in Task Scheduler"),
        ("It stops and won\\'t run until you enable it.", "It won\\'t run until you enable it. A run already going finishes."),
        ("if (!j || j.kind === 'cron') return { text: j?.program || '', editable: true };", "if (!j) return { text: '', editable: true }; return { text: j.program, editable: j.oneCommand, timeout: j.timeout };"),
        ("Only a /bin/sh -c job\\'s command can be edited here", "This task runs something other than one program"),
        ("while the Mac slept", "while the computer slept"),
        ("Start from a template. Everything stays editable.", "Jobs run while you’re signed in. A console program shows its window while it runs."),
        ("Anything your shell can run", "A program and what to pass to it"), ("A file of yours, on a schedule", "A .bat, .cmd or .exe of yours"),
        ("return 'dev.hunt.' + (parts", "return (parts"), ("placeholder=\"dev.hunt.backup\"", "placeholder=\"backup\""),
        (".split('/').pop()).filter(Boolean)", ".split(/[\\\\/]/).pop().replace(/\\.(exe|cmd|bat)$/i, '')).filter(Boolean)"),
        ("~/bin/backup.sh --quiet", "C:\\\\Tools\\\\backup.exe --quiet"),
        ("|| 0, 0, 86400", "|| 0, 0, 31536000"), ("max=\"86400\"", "max=\"31536000\""), ("Timeout: 0 to 86400 seconds", "Timeout: 0 to 31536000 seconds"),
        ("doesn’t fit ${s.scheduler}", "doesn’t fit Task Scheduler"),
        ("launchd", "task"),
    ]),
    // programs with a window: no menu bar, bundles or Dock, and one way to end a process
    ("js/views/apps.js", &[
        ("['all', 'All', 'Your apps, menu bar apps and background agents'], ['app', 'Apps', 'Apps with a Dock icon'], ['menu', 'Menu bar', 'Menu bar apps and agents without a Dock icon'], ['background', 'Background', 'Background-only processes macOS tracks as apps'], ['system', 'System', \"macOS's own menu bar items and background helpers\"]", "['all', 'All', 'Programs with a window']"),
        ("['Bundle ID', a.bundleId], ", ""),
        ("const [apps, menus, memory]", "const [apps, memory]"),
        ("macOS services for it", "that run its pages or console"), (" macOS services for it", " running its pages or console"),
        ("A service macOS runs for this app alone, like WebKit\\'s page, GPU and network processes. Counted in its memory\">macOS service<", "Runs its web pages or its console. Counted in its memory\">helper<"),
        ("It can ask to save first, like quitting from the Dock.", "Asks its windows to close. It can ask to save first."),
        ("<button class=\"danger\" onclick=\"HuntViews.apps.killPid('${p.pid}', true)\" title=\"SIGKILL: stop it now\">Force</button>", ""),
        ("title=\"SIGTERM: ask it to stop\"", "title=\"End it now. Anything unsaved is lost\""),
        ("Part of ${a.name}.", "Part of ${a.name}. Anything unsaved is lost."), ("the app goes with it.", "the app goes with it, and anything unsaved."),
    ]),
    // one drive, its map, and paths as Windows writes them
    ("js/views/storage.js", &[
        ("const tilde = p => typeof tildify === 'function' ? tildify(p) : p;", "const tilde = p => (S().root || '') + p.replaceAll('/', '\\\\');"),
        ("copyText(path, 'Path')", "copyText(tilde(path), 'Path')"),
        ("Show what the scan could identify", "In folders Hunt may not read, in OneDrive, or kept by the file system"),
        ("macOS keeps this one private", "Not read: closed to you, a link, or OneDrive"),
        ("'Moved to the Trash', 'Put Back from the Trash if you change your mind'", "'Moved to the Recycle Bin', 'Restore it from there if you change your mind. The space comes back when you empty it'"),
        ("<button data-st-action=\"reveal\" data-path=\"${esc(s.path)}\"${demoOff()}>Show in Finder</button>", ""),
    ]),
    // which ports a session serves isn't known from outside WSL
    ("js/views/sessions.js", &[("<th>Ports</th>", ""),
        ("[['Get tmux', 'brew install tmux'], ['Or Zellij', 'brew install zellij']]", "d.muxes.length && d.muxes.every(m => m.error || !m.available) ? [] : [['Start one inside WSL', 'tmux new -s dev']]"),
        // why there is nothing, when that is known
        ("title: 'No terminal sessions yet'", "title: d.muxes.some(m => m.error || !m.available) ? 'No terminal sessions found' : 'No terminal sessions yet'"),
        ("'Install a terminal multiplexer and its sessions show up here, attached or not.'",
         "[...d.muxes.filter(m => m.error).map(m => `${m.label} gave an error: ${m.error}`), ...d.muxes.filter(m => !m.available).map(m => `tmux isn't installed in ${m.mux.slice(5)}.`), 'tmux sessions inside WSL show up here, attached or not, while their distribution runs. Hunt never starts one that is stopped.'].join(' ')"),
    ]),
    ("public/index.html", &[("Scheduled jobs: launchd and cron", "Scheduled tasks"), ("Type <b>orphan</b> or <b>idle</b> in search", "Type <b>idle</b> in search"), ("CPU, memory, disk and", "CPU, memory and")]),
    ("js/views/coding.js", &[("'Claude Code sessions can be resumed later", "'Windows ends an agent at once, with the servers and shells it started. A window it opened can close too, so save your work there first. Claude Code sessions can be resumed later"),
        ("`cd ${HuntRow.shq(a.cwd)} && claude --resume ${HuntRow.shq(a.sessionId)}`", "`Set-Location -LiteralPath '${(a.cwd || '.').replaceAll(\"'\", \"''\")}'; claude --resume '${a.sessionId.replaceAll(\"'\", \"''\")}'`")]), // PowerShell's own
    ("js/views/servers.js", &[("['none', 'project', 'session']", "['none', 'project']")]),
    ("js/views/home.js", &[
        ("The whole Mac, like Activity Monitor's CPU load.", "The whole computer, all cores together."),
        ("The whole Mac: Activity Monitor's app memory + wired + compressed. Cached files aren't counted: macOS frees them on demand.",
         "The whole computer, like In use in Task Manager. Cached files aren't in it: Windows frees them on demand."),
        ("Startup disk. Finder may show a little more free: it counts space macOS can purge. Click for what's reading and writing it",
         "The drive Windows is on. 1 GB is a billion bytes here, so Explorer's numbers are about 7% lower"),
        ("enableTile(disk, 'disk', !!d)", "enableTile(disk, 'disk', false)"),
    ]),
    ("js/views/vitals.js", &[
        ("item('Show', `${V}.app('show','${g.pid}')`),", ""), ("'<div class=\"actions-divider\"></div>', item('Quit', `${V}.app(", "item('Quit', `${V}.app("),
        ("% of one core, like Activity Monitor. Grouped", "% of one core, so one busy core reads 100%. Task Manager divides by all cores. Grouped"),
        (r"Memory like Activity Monitor. macOS processes show resident memory: macOS doesn\'t share their exact footprint.",
         "Memory each process holds alone, like Task Manager\\'s Memory column."),
        ("name}?`, `PID ${pid}`, force", "name}?`, `PID ${pid}. Windows ends it at once, so unsaved work is lost.`, force"),
        ("${pids.join(', ')}`, force", "${pids.join(', ')}. Windows ends them at once, so unsaved work is lost.`, force"),
        ("SIGTERM: ask it to stop", "Ends it at once: unsaved work is lost"),
    ]),
];

/// Then everywhere, in this order
const WORDS: &[(&str, &str)] = &[
    ("this Mac", "this computer"), ("This Mac", "This computer"), ("your Mac", "your computer"), ("my Mac", "my computer"), ("whole Mac", "whole computer"), ("the Mac's", "this computer's"),
    ("&#8984;-", "Ctrl-"), ("&#8997;-", "Alt-"), ("&#8679;&#8984;", "Ctrl Shift "), ("&#8984;", "Ctrl "), ("&#8997;", "Alt "), ("&#8679;", "Shift"),
    ("⌘⇧", "Ctrl Shift "), (r"\u2318\u21E7", "Ctrl Shift "), ("⌘", "Ctrl "), (r"\u2318", "Ctrl "), ("⌥", "Alt "), (r"\u2325", "Alt "),
    ("metaKey", "\0"), ("ctrlKey", "metaKey"), ("\0", "ctrlKey"),
];

/// Buttons and rows for what isn't here yet, inside markup too long to take out line by line
const HIDE: &str = "#orbBtn, #usageReveal, #autoUpdateRow, .settings-row:has(#rexHintToggle), .settings-row:has(#netAlwaysToggle), \
    .ob-tile[data-free], [onclick^=\"openEditor(\"], .actions-menu [onclick^=\"openTerminal(\"], [onclick^=\"startServer(\"], [onclick^=\"HuntRuns.\"], \
    [onclick^=\"HuntViews.containers.locate(\"], [onclick^=\"HuntViews.containers.openCompose(\"], .st-auto, #stPanes [data-v=\"large\"], #stPanes [data-v=\"apps\"], #stPanes [data-v=\"dupes\"]";
/// Taken out again by html() where something shows notifications
const HIDE_LINUX: &str = ", .settings-row:has(#notificationsToggle)";
/// Windows has no SIGHUP, can't show where a process writes, and has one way to end it
const HIDE_WINDOWS: &str = ", [onclick^=\"restartProcess(\"], [onclick^=\"openLogs(\"], [onclick^=\"openLogs(\"] + .actions-divider, .tp-proc button.danger, .actions-menu [onclick^=\"HuntViews.vitals.killGroup\"][onclick$=\",true)\"], \
    .jobs-recipes, .jc-card:not([data-tpl=\"custom\"]):not([data-tpl=\"script\"]), .jc-browse, .jc-envbox, .jc-logbox, [data-try], [data-preview], [onclick^=\"HuntViews.coding.stop(\"][onclick$=\"true)\"]";

fn is(path: &str, file: &str) -> bool { path == file || path.ends_with(&format!("/{file}")) }

fn without(path: &str, text: &str, drops: Drops) -> String {
    let drops: Vec<&str> = drops.iter().filter(|r| is(path, r.0)).flat_map(|r| r.1.iter().copied()).collect();
    text.split_inclusive('\n').filter(|l| !drops.iter().any(|d| l.contains(d))).collect()
}

fn swapped(path: &str, text: &str, swaps: Swaps) -> String {
    swaps.iter().filter(|r| is(path, r.0)).flat_map(|r| r.1).fold(text.into(), |t: String, (from, to)| t.replace(from, to))
}

fn change(path: &str, text: &str, windows: bool) -> String {
    let path = path.replace('\\', "/");
    let mut out = without(&path, &without(&path, text, DROP), if windows { WINDOWS_DROP } else { LINUX_DROP });
    out = swapped(&path, &swapped(&path, &out, SWAP), if windows { WINDOWS } else { LINUX });
    for (from, to) in WORDS { out = out.replace(from, to); }
    if path.ends_with(".html") {
        // scrollbars are always there on these systems, and white unless told otherwise
        let hide = format!("<style>{HIDE}{} {{ display: none !important; }} html {{ scrollbar-color: rgb(128 128 128 / .5) transparent; }}</style>\n</head>", if windows { HIDE_WINDOWS } else { HIDE_LINUX });
        out = out.replacen("</head>", &hide, 1);
    }
    out
}

pub fn html(path: &str, text: &str) -> String {
    let out = change(path, text, cfg!(windows));
    #[cfg(windows)]
    {
        let path = path.replace('\\', "/");
        return if crate::sources::sessions::distributions().is_empty() { without(&path, &out, NO_SESSIONS) } else { swapped(&path, &out, WSL) };
    }
    // the switch for notifications
    #[cfg(target_os = "linux")]
    if path.ends_with("index.html") && crate::desktop::notifies() { return out.replacen(", .settings-row:has(#notificationsToggle)", "", 1); }
    #[cfg(not(windows))]
    out
}

/// A file as this system should get it: Hunt's own pages and scripts change, the rest passes through
pub fn rewrite(path: &Path, bytes: Vec<u8>) -> Vec<u8> {
    let p = path.to_string_lossy();
    if !(p.ends_with(".js") || p.ends_with(".html")) || p.contains("vendor") { return bytes; }
    match String::from_utf8(bytes) { Ok(t) => html(&p, &t).into_bytes(), Err(e) => e.into_bytes() }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(name: &str) -> String {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let p = if name.starts_with("js/") { root.join("public").join(name) } else { root.join(name) };
        std::fs::read_to_string(p).unwrap().replace("\r\n", "\n")
    }

    #[test]
    fn every_rule_still_matches_the_page() {
        for (f, drops) in DROP.iter().chain(LINUX_DROP).chain(WINDOWS_DROP).chain(NO_SESSIONS) {
            for d in *drops { assert!(file(f).lines().any(|l| l.contains(d)), "{f} has no line with {d}"); }
        }
        for (f, swaps) in SWAP.iter().chain(LINUX).chain(WINDOWS).chain(WSL) {
            for (from, _) in *swaps { assert!(file(f).contains(from), "{f} doesn't have {from}"); }
        }
        assert!(HIDE_LINUX.contains(", .settings-row:has(#notificationsToggle)"), "html() takes it out");
        for id in ["orbBtn", "usageReveal", "updateCheck", "autoUpdateRow", "rexHintToggle", "netAlwaysToggle", "notificationsToggle"] {
            assert!(file("public/index.html").contains(&format!("id=\"{id}\"")), "{id}");
        }
    }

    #[test]
    fn no_mac_words_are_left_where_people_look() {
        for windows in [false, true] {
            for f in ["public/index.html", "views/history.html", "views/lock.html", "js/tabprefs.js", "js/onboarding.js", "js/keys.js", "js/history.js", "js/menus.js", "js/view-helpers.js",
                "js/view-registry.js", "js/settings.js", "js/views/home.js", "js/views/servers.js", "js/views/vitals.js", "js/views/containers.js", "js/views/sessions.js", "js/views/coding.js", "js/views/machines.js", "js/views/machine-disk.js", "js/terminal.js", "js/views/jobs.js", "js/views/apps.js", "js/views/storage.js"] {
                let mut text = change(f, &file(f), windows);
                // what a Mac says about its volumes, snapshots and Full Disk Access: storage.rs sends none of it
                for (from, to) in [("function systemLines", "// folders skipped"), ("async function thinSnapshots", "// the disk as one ring"), ("(snapshotNote ?", "const details"), ("if (s.fda === false", "view.querySelector('#stNotes')")] {
                    if let Some(a) = text.find(from).filter(|_| f.ends_with("storage.js")) { let b = a + text[a..].find(to).unwrap(); text.replace_range(a..b, ""); }
                }
                for (n, l) in text.lines().enumerate() {
                    if l.trim_start().starts_with("//") { continue; } // and the notes at the end of a line
                    let l = l.split(" // ").next().unwrap().replace("BlinkMacSystemFont", "").replace("Machine", "");
                    // the panes with no button to open them, and the word as a variable
                    if ["The moon in the header", "Keeps macOS's nettop", "Show in Finder", "const macOS", "&& macOS("].iter().any(|ok| l.contains(ok)) { continue; }
                    for w in ["Mac", "macOS", "Finder", "Touch ID", "Activity Monitor", "⌘", "⌥", r"\u2318", r"\u2325", "&#8984;", "launchd"] {
                        assert!(!l.contains(w), "{f}:{} says {w}: {l}", n + 1);
                    }
                }
            }
        }
    }

    #[test]
    fn sessions_show_on_windows_with_wsl_only() {
        let tab = |t: &str| t.contains("data-tab=\"sessions\"") || t.contains("Click a <b>session</b>");
        let (f, page) = ("public/index.html", file("public/index.html"));
        assert!(tab(&change(f, &page, false)) && tab(&change(f, &page, true)) && !tab(&without(f, &change(f, &page, true), NO_SESSIONS)));
    }

    #[test]
    fn agents_inside_wsl_are_said_to_be_missing() {
        for (f, says) in [("js/views/coding.js", r"needs you. Agents inside WSL aren\'t shown yet.'"), ("js/views/home.js", "needs you. Agents inside WSL aren't shown yet.`"), ("js/views/home.js", "title=\"Agents inside WSL")] {
            let page = change(f, &file(f), true);
            assert!(!page.contains(says) && swapped(f, &page, WSL).contains(says), "{f}: {says}");
        }
    }

    #[test]
    fn keys_move_from_command_to_control() {
        let k = change("public/js/shortcuts.js", &file("js/shortcuts.js"), false);
        assert!(k.contains("if (!e.ctrlKey || e.altKey || e.metaKey) return;") && !k.contains("'ask'"));
        let r = change("public/js/view-registry.js", &file("js/view-registry.js"), false);
        assert!(r.contains(r"replace(/  Ctrl \d$/, '') + '  Ctrl ' + (i + 1)"));
        assert_eq!(rewrite(Path::new("/r/public/css/dashboard.css"), "⌘".into()), "⌘".as_bytes());
        assert_eq!(rewrite(Path::new("/r/public/js/x.js"), vec![0x1f, 0x8b, 8]), [0x1f, 0x8b, 8], "a gzipped file");
    }
}
