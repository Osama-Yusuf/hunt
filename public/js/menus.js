// ── Row menu placement and keys (shared by dashboard and history) ────
// Below the button when it fits, else on the side with more room, never past the window
let menuTrigger = null; // kept here: a live refresh rewrites the button's classes
function placeMenu(menu, trigger) {
  menuTrigger = trigger;
  const rect = trigger.getBoundingClientRect(), gap = 4, edge = 8;
  const below = window.innerHeight - rect.bottom - gap - edge, above = rect.top - gap - edge;
  menu.style.maxHeight = '';
  const up = menu.offsetHeight > below && above > below;
  menu.style.maxHeight = `${Math.max(up ? above : below, 0)}px`;
  menu.style.top = up ? 'auto' : `${rect.bottom + gap}px`;
  menu.style.bottom = up ? `${window.innerHeight - rect.top + gap}px` : 'auto';
  menu.style.right = `${window.innerWidth - rect.right}px`;
  menu.style.left = 'auto';
  if (trigger.matches(':focus-visible')) menu.querySelector('button')?.focus(); // opened from the keyboard
}
// Escape closes it and goes back to its button; Tab and the arrows stay inside. True when the key was used.
function menuKey(e, menu, close) {
  if (!menu.classList.contains('open')) return false;
  const step = { ArrowDown: 1, ArrowUp: -1, Tab: e.shiftKey ? -1 : 1 }[e.key];
  if (e.key === 'Escape') {
    close();
    menuTrigger?.focus();
  } else if (step) {
    const all = [...menu.querySelectorAll('button:not([disabled])')], i = all.indexOf(document.activeElement);
    all[i < 0 ? (step > 0 ? 0 : all.length - 1) : (i + step + all.length) % all.length]?.focus();
  } else return false;
  e.preventDefault();
  e.stopImmediatePropagation();
  return true;
}
// ── Dialogs: Tab stays inside the one on top, and closing it goes back to what opened it ──
// Only modal ones: Ask Hunt's panel sits beside the page, which stays usable
const DIALOGS = '.modal, [aria-modal="true"], [role="alertdialog"]';
const shownIn = (root, sel) => [...root.querySelectorAll(sel)].filter(x => x.getClientRects().length && !x.closest('[inert]'));
function keepTab(e, dialog) {
  const all = shownIn(dialog, 'button, input, select, textarea, a[href], summary, [tabindex="0"]')
    .filter(x => !x.disabled && x.tabIndex !== -1 && !(x.type === 'radio' && !x.checked && dialog.querySelector(`input[name="${x.name}"]:checked`)));
  const i = all.indexOf(document.activeElement);
  if (i >= 0 && (e.shiftKey ? i > 0 : i < all.length - 1)) return;
  e.preventDefault();
  all[e.shiftKey ? all.length - 1 : 0]?.focus();
}
document.addEventListener('keydown', e => {
  if (e.key !== 'Tab' || e.defaultPrevented) return; // some keep it in themselves
  const top = shownIn(document, DIALOGS).at(-1);
  if (top && !top.matches('.term-modal')) keepTab(e, top); // a terminal's Tab is the shell's
});
let dialogFrom = null; // what has focus outside any dialog or menu, or had it when one opened
document.addEventListener('focusin', e => { if (!e.target.closest(`${DIALOGS}, .actions-menu`)) dialogFrom = e.target; });
document.addEventListener('focusout', e => {
  // focus went nowhere (a click on empty space): nothing to go back to. Switching apps keeps activeElement
  if (e.target === dialogFrom && !e.relatedTarget) setTimeout(() => { if (document.activeElement === document.body && !shownIn(document, DIALOGS).length) dialogFrom = null; });
});
// The ones built on the spot, straight into the body
new MutationObserver(changes => {
  const dialogs = nodes => [...nodes].flatMap(n => n.querySelector ? [n.matches(DIALOGS) ? n : n.querySelector(DIALOGS)] : []).filter(Boolean);
  for (const c of changes) {
    for (const d of dialogs(c.addedNodes)) {
      if (!d.isConnected || !d.getClientRects().length || d.contains(document.activeElement)) continue;
      const first = d.querySelector('[autofocus]');
      if (!first && !d.hasAttribute('tabindex')) d.tabIndex = -1;
      (first || d).focus({ preventScroll: true });
    }
    if (dialogs(c.removedNodes).length && document.activeElement === document.body && !shownIn(document, DIALOGS).length) dialogFrom?.focus?.({ preventScroll: true });
  }
}).observe(document.body, { childList: true });
