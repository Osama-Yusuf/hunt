The macOS config overlay ships resources that the v1.9.27 process opens after
the updater swaps the bundle and before the user restarts. Both helper paths
use the same binary signed by the release script.

The installer snapshot is byte-for-byte identical to the v1.9.27 release.
Hunt reads the v2 installer in development and in the bundle. Give future
installer revisions a new resource path when their bytes change.

TODO: Remove the compatibility overlay, its symlink, and the v1.9.27 installer
snapshot after the next release.

## Swap audit for v1.9.27

The reference is tag `v1.9.27`, commit `8b7779ce`. Its updater exchanges the
app at its existing path. The old executable, server, port, authentication
key, WebKit origin and in-memory settings survive that exchange.

### Bundle reads

[resources.txt](v1.9.27/resources.txt) lists the 52 individual paths under
`Contents/Resources`. It includes the two generated gzip pickers, the bundle
icon and every file reachable through the old static-file handler. The release
test checks the extracted updater archive, including the symlink and an actual
runner invocation. The old executable also reads the following bundle entries.

| Reader in the tagged source | Runtime lookup and result |
| --- | --- |
| `app.rs`, `server.rs` | The resource root contains `public/index.html`, `views/history.html` and `views/lock.html`. The first two still accept the old server's `{{appearance}}` substitution. `/lock/icon.png` comes from bytes compiled into the running executable. |
| `server.rs`, dashboard and History | CSS, xterm and both picker URLs retain their paths. Both replacement HTML templates load the scripts together from `/ui/`. If an old document is midway through loading, a response at a previous `/js/` URL reloads that document. An already loaded page keeps its original scripts. |
| `app.rs`, `state.rs` | The tray reads `assets/trayTemplate@2x.png`. The 1x image and `assets/icon.png` also ship. `build.json` retains both fields. The process captured its version and build at startup. |
| `sources/machines.rs` | `native/devdock-key` and `native/hunt-key` are the same signed helper bytes. The old `pubkey` and `sign` argument, stdin and output formats still work with the original key blob. `agent/install-agent.sh` hashes to the installer at the old process's version-pinned download URL. |
| `sources/agents.rs`, `runner/`, Tauri restart | `Contents/MacOS/DevDock` is a relative symlink to `Hunt`. Both fresh runs and restarted replies use `run-agent <dir>` with the caller's directory. The runner dispatches before starting the desktop or migrating any store. Restart opens the installed app. |
| AppKit, Tauri, `sources/apps.rs`, `sources/uninstall.rs` | `Contents/Info.plist` provides the executable, bundle names, version, identifier and icon. `Contents/Resources/icon.icns` exists. The optional Electron framework probe stays false. The prior server can enumerate the new identifier in Storage. The replacement dashboard filters Hunt from the returned list before rendering or selecting apps. |

### Data and external runtime paths

The old server retains its original data root
`~/Library/Application Support/DevDock`, or `DEVDOCK_DATA`, and its settings
override `DEVDOCK_SETTINGS`. Bundle installation writes to neither. The
following names remain available for reads and writes until restart.

| Tagged reader | Paths under the old data root |
| --- | --- |
| `settings.rs`, ports and History | `devdock-settings.json`, including favorites and port history, and its atomic replacement `devdock-settings.json.tmp` |
| `sources/containers.rs` | `compose-files.json` |
| `sources/machines.rs` | `machines.json`, `machines.json.tmp`, `master-cert.pem`, `master-key.pem`, `action-key.blob`, `pictures/<id>.png` |
| `usage.rs`, `sources/machines/history.rs`, `sources/home.rs` | `usage.jsonl`, `usage-keys.json`, `usage-<id>.jsonl`, and the `.tmp` siblings used when pruning history |
| `sources/storage/{map,scan,cleanup}.rs`, `walk.rs` | `storage-map.bin`, `storage-map.tmp`, `storage-rescans.json`, `storage-rescans.tmp`, `storage-log.jsonl` |
| `sources/jobs.rs` | `jobs-backup/cron.crontab.<20-digit-ns>.bak` and `jobs-backup/launchd.<label>.<20-digit-ns>.bak` |

The swap leaves the old WebKit store at `~/Library/WebKit/com.devdock.desktop`.
Its local storage keys have prefix `devdock:` and suffixes `agent-size`,
`apps`, `coding-filter`, `coding-sort`, `containers`, `hidden`, `history-view`,
`home-snooze`, `jobs-filter`, `jobs-system`, `k8s-kind`, `limit-told`,
`machine-ctr`, `machine-snooze`, `machine-tab`, `machine-vitals-period`,
`sessions-mux`, `settings-pane`, `storage`, `storage-fda`, `storage-fda-pill`,
`tab`, `term-max`, `uninstall-sort`, `view` and `vitals-period`. Dashboard and
History load the migrator before reading preferences. Conflicting values have
a verified backup outside both preference namespaces.

The old tmux sessions keep their `devdock-agent-<id>` names. Their directory
is `$TMPDIR/devdock-agents/<id>/` with `spec.json`, `meta.json`, `prompt.md`,
`events.jsonl`, `raw.jsonl` and `inbox.jsonl`. The dashboard uses the session
returned by the server even before its first scan. The old `tmuxOpen` setting
selects Hunt in the replacement form. Icon and thumbnail caches remain under
`$TMPDIR/devdock-icons` and `$TMPDIR/devdock-thumbs`. LaunchAgent plists,
their working directories and stdout/stderr paths, crontab entries and the
`com.devdock.staging` filesystem marker are outside the exchanged bundle.
The previous process continues to use its own environment, including
`DEVDOCK_RES`, `DEVDOCK_PORT`, `DEVDOCK_DEMO`, `DEVDOCK_STORAGE_ROOT`,
`DEVDOCK_INSTALL_URL` and `DEVDOCK_UPDATE_URL`.

### Native and page communication

- The tagged native code injects `window.__DEVDOCK_APP__` and invokes
  `window.devdockCommand`. The early script normalizes the window flag and
  forwards menu commands on both dashboard and History. The other two native
  evaluations call `location.reload()` and re-enable the lock page's buttons.
  The window label is `main`. Its title bar uses `data-tauri-drag-region`.
- Page-owned names in the previous generation include `DevDock`,
  `DevDockViews`, `DevDockAgents`, `DevDockBin`, `DevDockDupes`, `DevDockGlyph`,
  `DevDockHidden`, `DevDockPatterns`, `DevDockRow`, `DevDockSelection`,
  `DevDockSuggest` and `DevDockUninstall`. Its DOM events are `devdock:source`,
  `devdock:theme`, `devdock:enter`, `devdock:leave`, `devdock-bin-change`,
  `devdock-bin-end` and `devdock-bin-stale`. Each document uses one generation
  of page-owned names. Native code only crosses the two window bindings above.
- The HTTP server retains its loopback address, per-port `devdock-<port>` cookie,
  `/__auth/<key>`, `/__unlock` navigation, and all tagged `/api/` routes.
  The tagged API names are `ping`, `ports`, `version`, `update`, `update/install`,
  `relaunch`, `health`, `health/<port>`, `kill/<pid>`, `restart/<pid>`,
  `start-server`, `open-terminal`, `app-icon/<pid>`, `bundle-icon/<id>`,
  `dupe-thumb/<id>`, `machines/<id>/picture`, `sources/<id>/open-in-terminal`,
  `sources/<id>/<action>`, `logs/<pid>`, `phone/<pid>/<port>`, `editors`,
  `open-editor`, `settings`, `favorites/<port>`, `history`, `history/<port>`
  and `runtimes`.
  The WebSocket remains at `/` with `ports`, `source`, `update`, `reaped`,
  `term-open`, `term-start`, `term-in`, `term-out`, `term-resize`, `term-exit`
  and `term-close`. Source IDs remain `sessions`, `containers`, `apps`, `coding`,
  `agents`, `limits`, `home`, `machines`, `storage`, `jobs` and `k8s`. There
  are no application-specific Tauri invoke commands in the tagged dashboard.
- The old process owns `/tmp/com_devdock_desktop_si.sock` until quit. Native
  screen-lock and sleep notifications, Touch ID, and the main-app login service
  continue in the running process. The new desktop handles login registration
  and the old identity during startup. The replacement helper and agent keep
  the pairing and action signature domains `devdock-pair-v1|` and
  `devdock-action-v1`. The old SSH install path produces and consumes its own
  `devdock-install` readiness marker.

The Storage filter applies when the replacement dashboard loads. An already
loaded v1.9.27 dashboard and its old uninstall endpoint still use the code
shipped in that release. Reloading the dashboard applies the filter.

TODO: Remove the swap-only script packaging, runner alias, old static URL
handlers and their archive checks after the next release. At that point review
the previous-name constants in the desktop, agent, login-item, release and
performance-harness migration modules together with the installed-client
protocols that still consume them.
