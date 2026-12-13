// Rex jumped but stayed on its last tab: Rex.app needs Remote Control to pick a tab for us.
(function (root) {
  let shown = false; // once per app launch
  const RexHint = {
    // settings.rexHintOff: "Don't show again", kept in Hunt's settings file
    take(result, settings) {
      if (shown || settings?.rexHintOff || result?.tab !== false || result.reason !== 'remote-control') return false;
      return (shown = true);
    },
    rearm() { shown = false; }, // the user turned the tip back on
    show(save) {
      const t = document.createElement('div');
      t.className = 'toast toast-info rex-hint';
      t.setAttribute('role', 'status');
      t.setAttribute('aria-live', 'polite');
      t.innerHTML = `<div>Opened Rex on its last tab. To land on the exact tab, turn on Remote Control in Rex: Settings &rsaquo; General &rsaquo; Remote Control.</div>
        <div class="rex-hint-sub">Optional: without it, Hunt still brings Rex up on its last tab.</div>
        <div class="rex-hint-btns"><button data-k="ok">Got it</button><button data-k="never">Don't show again</button></div>`;
      t.onclick = e => {
        const k = e.target.dataset?.k;
        if (!k) return;
        if (k === 'never') save();
        t.remove();
      };
      // ~12s, paused while the pointer or keyboard focus is on it
      let timer;
      const arm = () => { clearTimeout(timer); timer = setTimeout(() => t.remove(), 12000); };
      const hold = () => clearTimeout(timer);
      t.addEventListener('mouseenter', hold); t.addEventListener('focusin', hold);
      t.addEventListener('mouseleave', arm); t.addEventListener('focusout', arm);
      arm();
      document.body.appendChild(t);
    },
  };
  if (typeof module === 'object') module.exports = RexHint; else root.RexHint = RexHint;
})(this);
