// Mac-standard shortcuts. In the desktop app the native menu bar owns these
// (electron/main.js calls window.huntCommand); this listener covers the browser.
(function () {
  const MAP = [
    { key: ',', cmd: 'settings' },
    { key: 'f', cmd: 'find' },
    { key: 'k', cmd: 'ask' },
    ...'123456789'.split('').map(n => ({ key: n, cmd: 'tab-' + n })),
    { key: 'g', shift: true, cmd: 'group-menu' },
    { key: 'y', cmd: 'history' },
    { key: '[', cmd: 'back' },
    { key: 'e', shift: true, cmd: 'export' },
    { key: 'l', shift: true, cmd: 'theme' },
  ];
  document.addEventListener('keydown', (e) => {
    if (!e.metaKey || e.altKey || e.ctrlKey) return;
    const k = e.key.toLowerCase();
    const hit = MAP.find(m => m.key === k && !!m.shift === e.shiftKey);
    if (!hit || typeof window.huntCommand !== 'function') return;
    e.preventDefault();
    window.huntCommand(hit.cmd);
  });
})();
