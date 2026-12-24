    // View state survives refresh (per-window convenience, so localStorage)
    const VIEW_KEY = 'hunt:view';
    let savedView = {};
    try { savedView = JSON.parse(localStorage.getItem(VIEW_KEY)) || {}; } catch {}
    let sortColumn = savedView.sortColumn || 'port';
    let sortDirection = savedView.sortDirection || 'asc';
    // 'none' | 'project' | 'session' (older saves stored a boolean)
    // ?view=project|session|none deep-links a grouping
    let groupBy = new URLSearchParams(location.search).get('view') || savedView.groupBy || (savedView.groupByProject ? 'project' : 'none');
    const collapsedGroups = new Set(savedView.collapsed || []);

    function saveView() {
      try {
        localStorage.setItem(VIEW_KEY, JSON.stringify({
          sortColumn, sortDirection, groupBy, collapsed: [...collapsedGroups],
        }));
      } catch {}
    }

    // a tab's nav icon at any size, for views and onboarding
    window.tabIcon = (tab, size = 16) => (document.querySelector(`#tabs [data-tab="${tab}"] svg`)?.outerHTML || '')
      .replace(/width="16" height="16"/, `width="${size}" height="${size}"`);
    // bytes in decimal units, as Finder counts them; short drops the decimal
    window.fmtBytes = (b, short) => {
      if (!(b >= 1e3)) return `${Math.round(b || 0)} B`;
      const u = b >= 1e12 ? [1e12, 'TB'] : b >= 1e9 ? [1e9, 'GB'] : b >= 1e6 ? [1e6, 'MB'] : [1e3, 'KB'];
      const n = b / u[0];
      return `${n >= 100 || short || u[1] === 'KB' ? Math.round(n) : n.toFixed(1)} ${u[1]}`;
    };

    // A number that runs up (or down) to its new value: ease-out, after an optional delay. as() formats it;
    // without it the text is the rounded number. Unchanged or unknown values leave it alone.
    window.countTo = (el, to, as, delay = 0) => {
      if (!el || to === undefined || +el.dataset.v === to && el.dataset.v != null) return;
      const from = +(el.dataset.now ?? el.dataset.v ?? 0), t0 = performance.now() + delay;
      const put = v => { el.dataset.now = v; if (as) el.html = as(v); else Live.text(el, Math.round(v)); };
      el.dataset.v = to;
      cancelAnimationFrame(+el.dataset.raf);
      clearTimeout(+el.dataset.land);
      if (!matchMedia('(prefers-reduced-motion: no-preference)').matches) return put(to);
      const step = now => { const t = Math.min(1, Math.max(0, (now - t0) / 700)); put(from + (to - from) * (1 - Math.pow(1 - t, 4))); if (t < 1) el.dataset.raf = requestAnimationFrame(step); else delete el.dataset.raf; };
      el.dataset.raf = requestAnimationFrame(step);
      el.dataset.land = setTimeout(() => put(to), delay + 750); // frames stall in a hidden window: the value lands anyway
    };

    // ── Theme ────────────────────────────────────────────────────────
    const nextTheme = { dark: 'light', light: 'system', system: 'dark' };

    function updateThemeIcon() {
      const next = nextTheme[preferredTheme];
      const label = `Theme: ${preferredTheme}. Switch to ${next}`;
      $('themeToggle').title = label;
      $('themeToggle').setAttribute('aria-label', label);
      const icon = $('themeIcon');
      if (next === 'system') {
        icon.innerHTML = viewIcon('<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8m-4-4v4"/>');
      } else if (next === 'dark') {
        icon.innerHTML = viewIcon('<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9z"/>');
      } else {
        icon.innerHTML = viewIcon('<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/>');
      }
    }

    document.addEventListener('hunt:theme', updateThemeIcon);
    updateThemeIcon();
    $('themeToggle').addEventListener('click', () => saveAppearance('theme', nextTheme[preferredTheme]));

    // A Rex jump that could not pick the tab (agents' Jump, Sessions' Show in Rex)
    window.rexHint = result => {
      if (!globalThis.RexHint?.take(result, currentSettings)) return;
      RexHint.show(() => {
        currentSettings.rexHintOff = true;
        if ($('rexHintToggle')) $('rexHintToggle').checked = false; // Settings may be open
        putSettings({ rexHintOff: true })
          .then(ok => { if (!ok) showToast('Could not save that', 'warn'); });
      });
    };

    // ── Kill / Restart ───────────────────────────────────────────────
    async function killPids(ports, message) {
      closeAllMenus();
      const starts = new Map(ports.map(p => [String(p.pid), p.startedAt]));
      const pids = [...starts.keys()];
      if (!pids.length) return false;
      if (!await confirmDialog(message, `PID${pids.length > 1 ? 's' : ''} ${pids.join(', ')}`)) return false;
      const results = await Promise.all(pids.map(pid =>
        signalPort('kill', pid, starts.get(pid)).then(r => r.ok).catch(() => false)));
      const failed = results.filter(ok => !ok).length;
      if (failed) showToast(`Killed ${pids.length - failed}, ${failed} failed`, 'warn');
      else showToast(pids.length > 1 ? `Killed ${pids.length} processes` : `Process ${pids[0]} killed`);
      setTimeout(() => loadPorts(true), 800);
      return true;
    }

    function killProcess(pid, startedAt) { return killPids([{ pid, startedAt }], `Kill process ${pid}?`); }

    function killGroup(btn) {
      const group = btn.closest('tr').dataset.key.slice(2);
      const ports = getFilteredAndSortedPorts().filter(p => groupKeyFor(p) === group);
      killPids(ports, `Kill all ${ports.length} processes in ${group}?`);
    }

    function signalPort(action, pid, startedAt) {
      const query = startedAt == null ? '' : `?started=${encodeURIComponent(startedAt)}`;
      return fetch(`/api/${action}/${pid}${query}`, { method: 'POST' });
    }

    async function restartProcess(pid, startedAt) {
      closeAllMenus();
      try {
        const res = await signalPort('restart', pid, startedAt);
        if (res.ok) { showToast(`SIGHUP sent to ${pid}`); setTimeout(() => loadPorts(true), 1500); }
        else { showToast('Failed to restart', 'warn'); }
      } catch { showToast('Failed to restart', 'warn'); }
    }

    // ── Editor ────────────────────────────────────────────────────────
    async function openEditor(dir) {
      const res = await fetch('/api/open-editor', {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ path: dir }),
      }).catch(() => null);
      const d = res && await res.json().catch(() => ({}));
      if (res?.ok) showToast(`Opened in ${d.editor}`);
      else showToast(d?.error || 'Failed to open editor', 'warn');
    }

    Object.assign(connection, {
      onPorts: handlePortsData,
      onSource: handleSourceData,
      onTerminal: handleTermMessage,
      onLost: handleTermLost,
      onUpdate: showUpdate,
    });

    // ── Logs ──────────────────────────────────────────────────────────
    let logsTimer = null, logsToken = 0;
    // run: a server Hunt started ({ id, name, command }), whose output it keeps
    async function openLogs(pid, port, run) {
      const token = ++logsToken;
      let pending = false;
      $('logsTitle').textContent = run ? `Logs \u00B7 ${run.name}` : `Logs \u00B7 :${port} \u00B7 pid ${pid}`;
      $('logsBody').textContent = 'Loading\u2026';
      $('logsMeta').textContent = '';
      $('logsModal').style.display = 'flex';
      const body = $('logsBody');
      const tick = async () => {
        if (token !== logsToken || pending) return;
        pending = true;
        const d = run ? await sourceAction('servers', 'log', { id: run.id }, () => {}).then(r => r && { logs: [{ file: r.file, text: r.text || 'Nothing written yet.' }] })
          : await fetch(`/api/logs/${pid}`).then(r => r.json()).catch(() => null);
        pending = false;
        if (token !== logsToken || !d) return;
        if (!d.logs) { clearInterval(logsTimer); body.textContent = d.error || "Couldn't read its logs."; return; }
        if (!d.logs.length) {
          clearInterval(logsTimer);
          $('logsMeta').textContent = '';
          body.textContent = d.tty
            ? `This process writes to a terminal (${d.tty}). Its output lives in that terminal window and can't be read from outside.`
            : d.piped
              ? 'Output goes to a pipe owned by its parent app, so there is no log file to show.'
              : 'No stdout/stderr found. The process may have exited.';
          return;
        }
        const atBottom = body.scrollHeight - body.scrollTop - body.clientHeight < 40;
        $('logsMeta').textContent = d.logs.map(l => l.file).join('  \u00B7  ');
        body.textContent = d.logs.map(l => l.error ? `[${l.error}]` : l.text).join('\n');
        if (atBottom) body.scrollTop = body.scrollHeight;
      };
      clearInterval(logsTimer);
      await tick();
      if (token !== logsToken) return;
      body.scrollTop = body.scrollHeight;
      logsTimer = setInterval(tick, 1000);
    }
    function closeLogs() {
      ++logsToken; clearInterval(logsTimer); $('logsModal').style.display = 'none';
      if (document.activeElement === document.body) dialogFrom?.focus?.({ preventScroll: true }); // opened by a sheet that's gone (js/menus.js)
    }
    $('logsClose').addEventListener('click', closeLogs);
    let helpFrom = null;
    const closeHelp = () => { if ($('helpModal').style.display === 'none') return; $('helpModal').style.display = 'none'; helpFrom?.focus?.(); };
    $('helpClose').addEventListener('click', closeHelp);
    $('helpModal').addEventListener('click', (e) => { if (e.target === $('helpModal')) closeHelp(); });
    $('logsModal').addEventListener('click', (e) => { if (e.target === $('logsModal')) closeLogs(); });
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && $('logsModal').style.display !== 'none') { e.stopImmediatePropagation(); closeLogs(); }
    }, true);

    // ── Open terminal ─────────────────────────────────────────────────
    async function openTerminal(dir) {
      try {
        const res = await fetch('/api/open-terminal', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ path: dir }),
        });
        if (res.ok) showToast(`Terminal opened at ${dir.split('/').pop()}`);
        else showToast('Failed to open terminal', 'warn');
      } catch { showToast('Failed to open terminal', 'warn'); }
    }

    // ── Favorites ────────────────────────────────────────────────────
    async function toggleFavorite(port, isFav) {
      const method = isFav ? 'DELETE' : 'POST';
      await fetch(`/api/favorites/${port}`, { method });
      // Update local state
      allPorts.forEach(p => {
        if (p.port === port) p.favorite = !isFav;
      });
      renderTable();
      showToast(isFav ? `Port ${port} unpinned` : `Port ${port} pinned`);
    }

    // ── Notifications ────────────────────────────────────────────────
    // The server only lists a port after it survived 2 scans and drops it after
    // 2 misses (or at once if the process died), so changes here are real.
    let notifiedPorts = new Set();  // ports we've announced as up
    let notifyReady = false;        // skip until first load
    const lastInfo = {};

    // hidden: listeners whose runtime Settings hides or just showed again; they didn't start or stop
    function checkNotifications(hidden = []) {
      if (!notifyReady) return;
      const filtered = p => hidden.some(h => h.port === p?.port && h.runtime === p.runtime);
      const currSet = new Set(allPorts.map(p => p.port));
      allPorts.forEach(p => { lastInfo[p.port] = p; });
      for (const port of currSet) {
        if (notifiedPorts.has(port)) continue;
        notifiedPorts.add(port);
        const p = lastInfo[port];
        if (currentSettings.notifications && !filtered(p)) notify(`Port ${port} is up`, `${p.runtimeName} process started (${p.command})`);
      }
      for (const port of [...notifiedPorts]) {
        if (currSet.has(port)) continue;
        notifiedPorts.delete(port);
        const prev = lastInfo[port];
        if (currentSettings.notifications && !filtered(prev)) notify(`Port ${port} is down`, prev ? `${prev.runtimeName} process stopped` : 'Process stopped');
        delete lastInfo[port];
      }
    }

    function notify(title, body) {
      // in the app Hunt posts these natively itself, even with the window closed
      if (!window.__HUNT_APP__ && window.Notification?.permission === 'granted') {
        new Notification(title, { body, icon: '/lock/icon.png' });
      }
      showToast(`${title}: ${body}`, 'info');
    }

    async function requestNotificationPermission() {
      if (!window.__HUNT_APP__ && 'Notification' in window && Notification.permission === 'default') {
        await Notification.requestPermission();
      }
    }

    // ── Export ────────────────────────────────────────────────────────
    let exportOn = true;
    function updateExportVisibility(show) {
      exportOn = show !== false;
      refreshExport();
    }
    // What the current tab shows, as columns and rows. Servers knows its ports; a view can
    // say its own (exportRows); otherwise the biggest table on screen, minus action columns.
    function exportData(countOnly = false) {
      if (Hunt.tab === 'servers') {
        if (countOnly && !portsLoaded) return 0;
        const ports = getFilteredAndSortedPorts();
        if (countOnly) return ports.length;
        return { name: 'servers', cols: ['Port', 'PID', 'User', 'Process', 'Runtime', 'Path'],
          rows: ports.map(p => [p.port || '', p.pid, p.user || '', p.command, p.runtimeName, p.scriptPath || '']) };
      }
      const own = HuntViews[Hunt.tab]?.exportRows?.(countOnly);
      if (countOnly && typeof own === 'number') return own;
      if (own) return countOnly ? own.rows.length : { name: Hunt.tab, ...own };
      const t = [...document.querySelectorAll(`#${Hunt.tab}View table`)].filter(t => t.offsetParent)
        .sort((a, b) => b.tBodies[0]?.rows.length - a.tBodies[0]?.rows.length)[0];
      if (!t?.tHead?.rows.length || !t.tBodies.length) return countOnly ? 0 : { name: Hunt.tab, cols: [], rows: [] };
      const head = [...t.tHead.rows[0].cells].map(c => c.textContent.trim());
      const keep = head.map((h, i) => h ? i : -1).filter(i => i >= 0);
      const rows = [...t.tBodies[0].rows].filter(r => r.offsetParent && r.cells.length >= keep.length);
      if (countOnly) return rows.length;
      const text = c => c ? c.innerText.split('\n').map(x => x.trim()).filter(Boolean).join(' · ') : '';
      return { name: Hunt.tab, cols: keep.map(i => head[i]),
        rows: rows.map(r => keep.map(i => text(r.cells[i]))) };
    }
    // Enabled only when there's something to export, like a toolbar item on the Mac
    function refreshExport() {
      const button = $('exportBtn');
      const wrapper = button?.closest('.export-wrapper');
      if (!wrapper) return;
      const display = exportOn ? '' : 'none';
      if (wrapper.style.display !== display) wrapper.style.display = display;
      const n = exportOn ? exportData(true) : 0;
      if (button.disabled !== !n) button.disabled = !n;
      Live.attr(button, 'title', n ? `Copy ${n} ${n === 1 ? 'row' : 'rows'} from this tab` : 'Nothing to export on this tab');
      if (!n) {
        const menu = $('exportMenu');
        if (menu.classList.contains('open')) menu.classList.remove('open');
      }
    }
    window.refreshExport = refreshExport;

    function exportAs(format) {
      const { name, cols, rows } = exportData();
      const md = v => String(v).replace(/\|/g, '\\|');
      const csv = v => /[",\n]/.test(String(v)) ? `"${String(v).replace(/"/g, '""')}"` : String(v);
      const output = format === 'json' ? JSON.stringify(rows.map(r => Object.fromEntries(cols.map((c, i) => [c, r[i]]))), null, 2)
        : format === 'markdown' ? [`| ${cols.map(md).join(' | ')} |`, `|${cols.map(() => '---').join('|')}|`, ...rows.map(r => `| ${r.map(md).join(' | ')} |`)].join('\n') + '\n'
        : [cols, ...rows].map(r => r.map(csv).join(',')).join('\n') + '\n';
      navigator.clipboard.writeText(output).then(() => showToast(`Copied ${rows.length} ${name} ${rows.length === 1 ? 'row' : 'rows'} as ${format === 'markdown' ? 'Markdown' : format.toUpperCase()}`));
      $('exportMenu').classList.remove('open');
    }

    $('exportBtn').addEventListener('click', (e) => {
      e.stopPropagation();
      $('exportMenu').classList.toggle('open');
    });

    // ── Actions menu ─────────────────────────────────────────────────
    function toggleActionsMenu(id, triggerEl) {
      const sourceMenu = document.getElementById(`menu-${id}`);
      if (!sourceMenu) return;

      const wasOpen = activeMenuId === id;
      closeAllMenus();
      if (wasOpen) return;

      floatingMenu.innerHTML = sourceMenu.innerHTML;
      triggerEl.classList.add('open');

      floatingMenu.classList.add('open');
      menuBackdrop.classList.add('open');
      activeMenuId = id;
      placeMenu(floatingMenu, triggerEl);
    }

    function isAnyMenuOpen() {
      return activeMenuId !== null;
    }

    menuBackdrop.addEventListener('click', closeAllMenus);
    document.addEventListener('keydown', e => menuKey(e, floatingMenu, closeAllMenus), true);
    floatingMenu.addEventListener('click', (e) => {
      if (e.target.closest('button')) {
        clearTimeout(menuCloseTimer);
        menuCloseTimer = setTimeout(closeAllMenus, 50);
      }
    });

    $('groupTabs').addEventListener('click', e => { const b = e.target.closest('[data-g]'); if (b) setGroupBy(b.dataset.g); });
    setGroupBy(GROUP_MODES.includes(groupBy) ? groupBy : 'none', false);

    // a shimmer for a first load; later refreshes swap content in place without it
    window.skeleton = (n = 5) => `<div class="loading-skeleton" aria-busy="true" aria-label="Loading">${'<div class="skeleton-bar"></div>'.repeat(n)}</div>`;

    // ── Event listeners ──────────────────────────────────────────────
    updateClearBtn();

    searchInput.addEventListener('input', () => {
      if (Hunt.tab === 'servers') renderTable(); else renderActiveView();
      updateClearBtn();
    });
    $('idleBtn').addEventListener('click', () => {
      const idle = allPorts.filter(p => p.idle);
      killPids(idle, `Kill ${idle.length} idle server${idle.length > 1 ? 's' : ''}?`);
    });
    $('orphanBtn').addEventListener('click', () => {
      const orphans = allPorts.filter(p => p.orphan);
      killPids(orphans, `Kill ${orphans.length} orphaned process${orphans.length > 1 ? 'es' : ''}?`);
    });
    $('killFilteredBtn').addEventListener('click', () => {
      const ports = getFilteredAndSortedPorts();
      const what = searchInput.value ? `matching "${searchInput.value}"` : 'matching the filter';
      killPids(ports, `Kill all ${ports.length} processes ${what}?`);
    });
    runtimeFilter.addEventListener('change', () => { renderTable(); updateClearBtn(); });
    clearBtn.addEventListener('click', () => {
      searchInput.value = '';
      if (Hunt.tab === 'servers') { runtimeFilter.value = 'all'; renderTable(); } else renderActiveView();
      updateClearBtn();
    });

    // Sortable columns
    tableBody.closest('table').querySelectorAll('th.sortable').forEach(th => {
      th.addEventListener('click', () => {
        const col = th.dataset.column;
        if (sortColumn === col) sortDirection = sortDirection === 'asc' ? 'desc' : 'asc';
        else { sortColumn = col; sortDirection = 'asc'; }
        tableBody.closest('table').querySelectorAll('th.sortable').forEach(h => h.classList.remove('sorted', 'asc', 'desc'));
        th.classList.add('sorted', sortDirection);
        saveView();
        renderTable();
      });
    });
    tableBody.closest('table').querySelector(`th.sortable[data-column="${sortColumn}"]`)?.classList.add('sorted', sortDirection);

    // ── Keyboard shortcuts ───────────────────────────────────────────
    document.addEventListener('keydown', (e) => {
      if (e.target.tagName === 'INPUT' || e.target.tagName === 'SELECT' || e.target.tagName === 'TEXTAREA') {
        if (e.key === 'Escape') { e.target.blur(); closeSettings(); }
        return;
      }
      switch (e.key) {
        case '?': if (!e.metaKey && !e.ctrlKey) window.huntCommand('help'); break; // like GitHub, Gmail
        case 'Escape': closeSettings(); closeHelp(); $('exportMenu').classList.remove('open'); break;
      }
    });

    // Menu bar and ⌘ shortcuts (see shortcuts.js)
    window.huntCommand = (cmd) => {
      if (window.Onboarding?.isOpen()) return; // the menu bar waits until onboarding is done
      // ⌘n (tab-1…9) is the nth tab shown, matching the View menu; tab-<id> names one
      if (cmd.startsWith('tab-')) return setTab(/^tab-\d$/.test(cmd) ? TabPrefs.tabAt(+cmd.slice(4), Hunt.hiddenTabs()) : cmd.slice(4));
      switch (cmd) {
        case 'settings': openSettings(); break;
        case 'back': HuntGallery.back(); break;
        case 'ask': HuntOrb.toggle(); break;
        case 'find': if (HuntGallery.find()) break; searchInput.focus(); searchInput.select(); break;
        // ⌘n: the nth tab shown, matching the View menu
        case 'group-menu': if (!tabShown('servers')) break; setTab('servers'); setGroupBy(GROUP_MODES[(GROUP_MODES.indexOf(groupBy) + 1) % GROUP_MODES.length]); break;
        case 'history': window.location.href = '/history'; break;
        case 'export': if ($('exportBtn').offsetParent) $('exportBtn').click(); else showToast('Turn on the export button in Settings', 'info'); break;
        case 'theme': $('themeToggle').click(); break;
        case 'help': if ($('helpModal').style.display !== 'flex') { helpFrom = document.activeElement; $('helpModal').style.display = 'flex'; $('helpClose').focus(); } break;
        case 'update': openSettings().then(() => { showPane('general'); $('updateCheck').click(); }); break;
      }
    };
    if (location.hash === '#settings') { history.replaceState(null, '', '/'); openSettings(); }

    // ── Init ─────────────────────────────────────────────────────────
    // Starts once every script has run: views and selection.js load after this file, and a
    // fast fetch used to reach them first, throw, and leave the window without a connection
    document.addEventListener('DOMContentLoaded', async function init() {
      const [runtimes] = await Promise.all([fetch('/api/runtimes').then(r => r.json()), loadSettings()]);
      runtimeDefs = runtimes;
      fetch('/api/editors').then(r => r.json()).then(list => { editors = list; }).catch(() => {});

      groupingDepth = currentSettings.groupingDepth ?? 1;
      if (currentSettings.notifications) requestNotificationPermission();
      updateExportVisibility(currentSettings.showExport);
      document.documentElement.dataset.tabs = currentSettings.tabLabels || 'both';
      // read before applyTabs: its fallback to Home would overwrite a saved tab that is still on
      let savedTab = null;
      try { savedTab = localStorage.getItem('hunt:tab'); } catch {}
      Hunt.applyTabs(currentSettings.hiddenTabs);

      setInitialTab(savedTab);
      loadPorts();
      connectWebSocket();
      if (currentSettings.migrationWarnings?.length) {
        console.warn('Hunt migration:', currentSettings.migrationWarnings);
        if (currentSettings.migrationRecovery && await confirmDialog('Almost done moving to Hunt',
          "Hunt couldn't finish bringing over your DevDock data. Nothing was lost. Reopen Hunt to finish.", 'Reopen Hunt', null, true)) {
          fetch('/api/relaunch', { method: 'POST' }).catch(() => {});
        }
      }
      if (currentSettings.renamedFromDevDock) {
        const fda = currentSettings.upgradeNeedsFda;
        const ok = await confirmDialog('DevDock is now Hunt',
          'Same app, new name. Your machines, schedules and settings came with you.' +
          (fda ? ' One step left: macOS asks you to allow Full Disk Access again for the new name.' : ''),
          fda ? 'Open Privacy Settings' : 'Got it', null, true);
        if (ok && fda) sourceAction('storage', 'fda');
        await fetch('/api/settings', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ reviewedUpgrade: true }) });
      }
      if (TabPrefs.needsOnboarding(currentSettings)) Onboarding.open(currentSettings);
    });
