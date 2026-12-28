// On the Mac, WebKit scrolls the page on a thread of its own. When the page changes or scrolls itself meanwhile (another
// tab opened while it still glides), the two can stay apart: drawn at one place, with hover and clicks at another.
// Scrolling to where the page already is brings them together. More than once: the thread can still be finishing.
(function scrollSync() {
  if (!/^Mac/.test(navigator.platform)) return;
  let timers = [];
  window.scrollSettling = false; // what listens to scroll and only cares about yours can skip this one
  function settle() {
    const max = document.documentElement.scrollHeight - innerHeight;
    if (max < 1) return;
    const y = Math.max(0, Math.min(scrollY, max));
    window.scrollSettling = true;
    scrollTo(scrollX, y ? y - 1 : 1); // the same place again would be ignored
    scrollTo(scrollX, y);             // in the same frame, so nothing is seen to move
    requestAnimationFrame(() => requestAnimationFrame(() => { window.scrollSettling = false; }));
  }
  function later() {
    if (window.scrollSettling) return;
    timers.forEach(clearTimeout);
    timers = [150, 500, 1100].map(ms => setTimeout(settle, ms));
  }
  // a smooth scroll says so as it starts: its first scroll event can come after the timer, which would cut it short
  window.scrollStarts = later;
  addEventListener('keydown', later, { passive: true, capture: true });
  addEventListener('wheel', later, { passive: true, capture: true });
  addEventListener('scroll', later, { passive: true });
})();
