// Which tabs show, and whether onboarding runs. Pure, so tests load it as is.
// settings.hiddenTabs lists the tabs turned off; Home is always on.
(function (root) {
  const TABS = [
    { id: 'home', name: 'Home', blurb: 'What needs your attention, at a glance', on: true },
    { id: 'servers', name: 'Ports', blurb: "Dev servers and what's listening", on: true },
    { id: 'sessions', name: 'Sessions', blurb: 'tmux, Zellij, screen, Herdr, Rex · in Ghostty, iTerm2 and more', on: true },
    { id: 'containers', name: 'Containers', blurb: 'Docker containers and Kubernetes', on: true },
    { id: 'apps', name: 'Apps', blurb: 'Running apps and what they use', on: true },
    { id: 'coding', name: 'Agents', blurb: 'Claude, Codex and other coding agents', on: true },
    { id: 'machines', name: 'Machines', blurb: 'Other Macs and servers over SSH', on: false },
    { id: 'storage', name: 'Storage', blurb: 'What fills your disk, and what can go', on: true },
    { id: 'jobs', name: 'Jobs', blurb: 'Scheduled jobs: launchd and cron', on: false },
  ];
  const IDS = TABS.map(t => t.id);
  // only known tabs, never Home
  const clean = hidden => [...new Set((Array.isArray(hidden) ? hidden : []).filter(t => IDS.includes(t) && t !== 'home'))];
  const TabPrefs = {
    TABS,
    defaultHidden: () => TABS.filter(t => !t.on).map(t => t.id),
    clean,
    // the server sets onboarded false only when there was no settings file (first run)
    needsOnboarding: s => s?.onboarded === false,
    visible: hidden => IDS.filter(t => !clean(hidden).includes(t)),
    // ⌘n opens the nth tab shown, so the numbers close up when a tab goes
    tabAt: (n, hidden) => TabPrefs.visible(hidden)[n - 1] || null,
    shortcutTab: (tab, hidden) => IDS.includes(tab) && !clean(hidden).includes(tab) ? tab : null,
  };
  if (typeof module === 'object') module.exports = TabPrefs; else root.TabPrefs = TabPrefs;
})(this);
