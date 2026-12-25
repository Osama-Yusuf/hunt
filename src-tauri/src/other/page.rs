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
        r#"data-tab="containers""#, r#"data-tab="coding""#, r#"data-tab="machines""#,
        r#"<button data-pane="disk">"#, r#"<button data-pane="alerts">"#, r#"src="/js/alerts.js""#, r#"<button data-pane="editor">"#, r#"<button data-pane="agents">"#,
        "document.documentElement.classList.add('app')", // room for the Mac's window buttons
        "0.05% CPU", // measured on a Mac
        "Ask Hunt about this Mac", "Turn a discovered pattern", "Kubernetes: ", "Ask an agent about the selection",
    ]),
    ("js/tabprefs.js", &["{ id: 'containers'", "{ id: 'coding'", "{ id: 'machines'"]),
    ("js/shortcuts.js", &["cmd: 'ask'"]),
    ("js/settings.js", &["  loadAgentModels();"]),
    ("js/views/vitals.js", &["net: { label: 'Network'"]),
];

/// Ready on Windows only
const LINUX_DROP: Drops = &[("public/index.html", &[r#"data-tab="apps""#, r#"data-tab="jobs""#, r#"data-tab="storage""#]), ("js/tabprefs.js", &["{ id: 'apps'", "{ id: 'jobs'", "{ id: 'storage'"])];

/// Sessions: not on Linux yet, and on Windows they are tmux's inside WSL, so only with a distribution
const NO_SESSIONS: Drops = &[("public/index.html", &[r#"data-tab="sessions""#, "Click a <b>session</b>"]), ("js/tabprefs.js", &["{ id: 'sessions'"])];

/// Text changed in one file
const SWAP: Swaps = &[
    ("public/index.html", &[
        ("Switch within a tab: grouping, multiplexer, Containers/Images, app kind, agent state", "Switch the grouping"),
        ("Hold &#8984; &#8997; &#8963;", "Hold Ctrl or Alt"),
        ("to copy it, right-click to open a terminal there.", "to copy it."),
        ("before, with restart<", "before<"),
    ]),
    ("views/history.html", &[]),
    ("views/lock.html", &[("Unlock with Touch ID", "Unlock")]),
    // the buttons HIDE takes out can't have focus, so the arrow keys would stop at them
    ("js/menus.js", &[
        ("[...menu.querySelectorAll('button:not([disabled])')]", "shownIn(menu, 'button:not([disabled])')"),
        ("menu.querySelector('button')?.focus()", "shownIn(menu, 'button')[0]?.focus()"),
    ]),
    ("js/keys.js", &[("{ Meta: 'meta', Alt: 'alt', Control: 'ctrl' }", "{ Control: 'meta', Alt: 'alt' }")]),
    ("js/onboarding.js", &[(", ['containers', 'containers running'], ['sessions', 'terminal sessions'], ['coding', 'coding agents'], ['apps', 'apps open']", "")]),
    ("js/history.js", &[(r#" oncontextmenu="event.preventDefault();openTerminal(this.dataset.path)""#, ""), (" · Right-click to open terminal", "")]),
    ("js/views/servers.js", &[
        (r#"'oncontextmenu="event.preventDefault();openTerminal(this.dataset.path)"', 'Click to copy \u00B7 Right-click to open terminal'"#, "'', 'Click to copy'"),
    ]),
    ("js/views/home.js", &[
        ("<label>Agents · servers</label>", "<label>Servers</label>"),
        ("value(agents, v.agents || 0, ` agents · ${v.servers || 0} servers`)", "value(agents, v.servers || 0, ' running')"),
        ("servers and ${v.agents || 0} agents. Nothing", "servers. Nothing"),
        ("`servers + agents: ${", "`servers: ${"), ("'servers + agents: '", "'servers: '"),
        ("Your servers and coding agents, including", "Your servers, including"),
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
];

const LINUX: Swaps = &[
    ("js/dashboard.js", &[("Output goes to a pipe owned by its parent app,", "Output goes to a pipe or the system journal,")]),
    ("js/views/home.js", &[
        ("The whole Mac, like Activity Monitor's CPU load.", "The whole computer, all cores together."),
        ("The whole Mac: Activity Monitor's app memory + wired + compressed. Cached files aren't counted: macOS frees them on demand.",
         "The whole computer: total less available, as free counts it. Cached files aren't in it: the system frees them on demand."),
        ("Startup disk. Finder may show a little more free: it counts space macOS can purge. Click for what's reading and writing it",
         "The disk your system is on. 1 GB is a billion bytes, as df -H counts it. Click for what's reading and writing it"),
    ]),
    ("js/views/vitals.js", &[
        ("like Activity Monitor. Grouped", "like top. Grouped"),
        (r"Memory like Activity Monitor. macOS processes show resident memory: macOS doesn\'t share their exact footprint.",
         "Memory each process holds alone. Libraries and files it shares with others aren\\'t counted, so top\\'s RES is higher."),
        (r"macOS doesn\'t share other users\' disk use, so its own services aren\'t listed.", r"Linux doesn\'t share other users\' disk use, so system services aren\'t listed."),
    ]),
];

const WINDOWS_DROP: Drops = &[
    ("public/index.html", &[r#"data-g="session""#,
        // Storage has the map and Clean
        r#"src="/js/views/uninstall.js""#, r#"src="/js/views/dupes.js""#, r#"src="/js/views/bin.js""#, r#"src="/js/views/compress.js""#, r#"src="/js/views/large.js""#]),
    ("js/onboarding.js", &["if (free) paintFree(free"]), // it would start a scan
    ("js/views/vitals.js", &["disk: { label: 'Disk'", "disk: 'Reads and writes"]),
    ("js/views/sessions.js", &["<td>${s.ports.map("]),
    ("js/views/apps.js", &["btn('show', a.pid", "btn('reveal', a.pid", "'Bundle ID')", "btn('restart', a.pid", "['Architecture'", "a => a.bundleId &&", "a => a.electron &&", "a => a.kind === 'background' &&",
        "<span class=\"stat-label\">menu bar</span>", "Live.text(menus", "menu: ['No menu bar apps'", "background: ['Nothing", "system: ['No system", "<div class=\"subtabs\""]),
    ("js/views/jobs.js", &["['Show plist in Finder'", "['View log'"]),
];

const WINDOWS: Swaps = &[
    ("js/tabprefs.js", &[("tmux, Zellij, screen, Herdr, Rex · in Ghostty, iTerm2 and more", "tmux sessions inside WSL"), ("Scheduled jobs: launchd and cron", "What Task Scheduler runs, and when")]),
    ("js/onboarding.js", &[("${picked.has('storage') ? `<div class=\"ob-note\">", "${false ? `<div class=\"ob-note\">")]),
    ("js/view-registry.js", &[("Search sessions, folders, branches, agents", "Search sessions, folders, agents")]),
    ("js/terminal.js", &[("DETACH_KEYS[params.mux] ?", "DETACH_KEYS[params.mux?.split(':')[0]] ?"), ("esc(DETACH_KEYS[params.mux])", "esc(DETACH_KEYS[params.mux.split(':')[0]])")]),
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
    // one drive, its map, and paths as Windows writes them
    ("js/views/storage.js", &[
        ("const tilde = p => typeof tildify === 'function' ? tildify(p) : p;", "const tilde = p => (S().root || '') + p.replaceAll('/', '\\\\');"),
        ("copyText(path, 'Path')", "copyText(tilde(path), 'Path')"),
        ("+ (demo ? '' : `<option value=\"${FOLDER}\">Scan a folder…</option>`)", ""),
        ("name: 'Macintosh HD'", "name: 'System drive'"), ("tree.n === 'Macintosh HD' ? 'Macintosh HD' : tree.n", "tree.n"),
        ("['macOS', d.system", "['System', d.system"), ("n: 'macOS'", "n: 'System'"), ("macOS: 'system'", "System: 'system'"),
        ("[vol ? 'Used' : 'Your files', files", "['Files', files"),
        ("Hidden by macOS", "Not counted"),
        ("Show what the scan could identify", "In folders Hunt may not read, in OneDrive, or kept by the file system"),
        ("macOS keeps this one private", "Not read: closed to you, a link, or OneDrive"),
        ("Hard links and clones that", "Files with several names that"),
        ("Memory macOS moved to disk", "Memory moved to disk"),
        ("What npm, Homebrew, pip and friends", "What npm, pip, Cargo and friends"),
        ("'Moved to the Trash', 'Put Back from the Trash if you change your mind'", "'Moved to the Recycle Bin', 'Restore it from there if you change your mind. The space comes back when you empty it'"),
        ("Reading it takes about half a minute; nothing changes.", "It only reads sizes; nothing changes."),
        ("<button data-st-action=\"reveal\" data-path=\"${esc(s.path)}\"${demoOff()}>Show in Finder</button>", ""),
        ("${vol ? '' : `<div class=\"actions-divider\"></div><button class=\"danger\" data-st-action=\"bin\" data-path=\"${esc(s.path)}\" data-name=\"${esc(n.n)}\" data-size=\"${n.s}\" data-color=\"${s.fill}\"${demoOff()}>Add to the bin</button>`}", ""),
    ]),
    // which ports a session serves isn't known from outside WSL
    ("js/views/sessions.js", &[("<th>Ports</th>", ""),
        ("[['Get tmux', 'brew install tmux'], ['Or Zellij', 'brew install zellij']]", "[['Start one inside WSL', 'tmux new -s dev']]"),
        ("Install a terminal multiplexer and its sessions show up here, attached or not.", "tmux sessions inside WSL show up here, attached or not, while their distribution runs. Hunt never starts one that is stopped."),
    ]),
    ("public/index.html", &[("Scheduled jobs: launchd and cron", "Scheduled tasks"), ("Type <b>orphan</b> or <b>idle</b> in search", "Type <b>idle</b> in search"), ("CPU, memory, disk and", "CPU, memory and")]),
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
const HIDE: &str = "#orbBtn, #usageReveal, #updateCheck, #autoUpdateRow, .settings-row:has(#rexHintToggle), .settings-row:has(#netAlwaysToggle), \
    .ob-tile[data-free], #homeView .hagents, [onclick^=\"openEditor(\"], .actions-menu [onclick^=\"openTerminal(\"], [onclick^=\"startServer(\"], [onclick^=\"HuntRuns.\"]";
/// No notifications on Linux yet
const HIDE_LINUX: &str = ", .settings-row:has(#notificationsToggle)";
/// Windows has no SIGHUP, can't show where a process writes, and has one way to end it
const HIDE_WINDOWS: &str = ", [onclick^=\"restartProcess(\"], [onclick^=\"openLogs(\"], .tp-proc button.danger, .actions-menu [onclick^=\"HuntViews.vitals.killGroup\"][onclick$=\",true)\"], \
    .jobs-recipes, .jc-card:not([data-tpl=\"custom\"]):not([data-tpl=\"script\"]), .jc-browse, .jc-envbox, .jc-logbox, [data-try], [data-preview], .st-auto, #stPanes [data-v=\"large\"], #stPanes [data-v=\"apps\"], #stPanes [data-v=\"dupes\"]";

fn is(path: &str, file: &str) -> bool { path == file || path.ends_with(&format!("/{file}")) }

fn without(path: &str, text: &str, drops: Drops) -> String {
    let drops: Vec<&str> = drops.iter().filter(|r| is(path, r.0)).flat_map(|r| r.1.iter().copied()).collect();
    text.split_inclusive('\n').filter(|l| !drops.iter().any(|d| l.contains(d))).collect()
}

fn change(path: &str, text: &str, windows: bool) -> String {
    let path = path.replace('\\', "/");
    let of = |file: &str| is(&path, file);
    let more: &[Drops] = if windows { &[WINDOWS_DROP] } else { &[LINUX_DROP, NO_SESSIONS] };
    let mut out = more.iter().fold(without(&path, text, DROP), |t, d| without(&path, &t, d));
    for (_, swaps) in SWAP.iter().chain(if windows { WINDOWS } else { LINUX }).filter(|r| of(r.0)) {
        for (from, to) in *swaps { out = out.replace(from, to); }
    }
    for (from, to) in WORDS { out = out.replace(from, to); }
    if path.ends_with(".html") {
        let hide = format!("<style>{HIDE}{} {{ display: none !important; }}</style>\n</head>", if windows { HIDE_WINDOWS } else { HIDE_LINUX });
        out = out.replacen("</head>", &hide, 1);
    }
    out
}

pub fn html(path: &str, text: &str) -> String {
    let out = change(path, text, cfg!(windows));
    #[cfg(windows)]
    if crate::sources::sessions::distributions().is_empty() { return without(&path.replace('\\', "/"), &out, NO_SESSIONS); }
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
        for (f, swaps) in SWAP.iter().chain(LINUX).chain(WINDOWS) {
            for (from, _) in *swaps { assert!(file(f).contains(from), "{f} doesn't have {from}"); }
        }
        for id in ["orbBtn", "usageReveal", "updateCheck", "autoUpdateRow", "rexHintToggle", "netAlwaysToggle", "notificationsToggle"] {
            assert!(file("public/index.html").contains(&format!("id=\"{id}\"")), "{id}");
        }
    }

    #[test]
    fn no_mac_words_are_left_where_people_look() {
        for windows in [false, true] {
            for f in ["public/index.html", "views/history.html", "views/lock.html", "js/tabprefs.js", "js/onboarding.js", "js/keys.js", "js/history.js", "js/menus.js", "js/view-helpers.js",
                "js/view-registry.js", "js/settings.js", "js/views/home.js", "js/views/servers.js", "js/views/vitals.js", "js/views/sessions.js", "js/terminal.js", "js/views/apps.js", "js/views/jobs.js", "js/views/storage.js"] {
                if ["js/views/apps.js", "js/views/jobs.js", "js/views/storage.js"].contains(&f) && !windows { continue; }
                let mut text = change(f, &file(f), windows);
                // what a Mac says about its volumes, snapshots and Full Disk Access: windows/storage.rs sends none of it
                for (from, to) in [("function systemLines", "// folders skipped"), ("async function thinSnapshots", "// the disk as one ring"), ("(snapshotNote ?", "const details"), ("if (s.fda === false", "view.querySelector('#stNotes')")] {
                    if let Some(a) = text.find(from).filter(|_| f.ends_with("storage.js")) { let b = a + text[a..].find(to).unwrap(); text.replace_range(a..b, ""); }
                }
                for (n, l) in text.lines().enumerate() {
                    if l.trim_start().starts_with("//") { continue; } // and the notes at the end of a line
                    let l = l.split(" // ").next().unwrap().replace("BlinkMacSystemFont", "");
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
        assert!(!tab(&change(f, &page, false)) && tab(&change(f, &page, true)) && !tab(&without(f, &change(f, &page, true), NO_SESSIONS)));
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
