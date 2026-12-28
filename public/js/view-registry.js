// Dashboard globals: $, Hunt, HuntViews, Live, TabPrefs, closeAllMenus,
// currentSettings, esc, refreshExport, resultInfo, searchInput,
// tabIcon, tabShown, tableBody, updateClearBtn.
/**
 * Each view registers under its tab ID in window.HuntViews.
 * render(fromData) mounts on first use and reconciles subsequent renders with
 * Hunt.sourceData. A source refresh passes true. Returning to a cached tab
 * restores its header and search before rendering, then emits hunt:enter.
 * On departure, hunt:leave fires before the optional leave() hook. Suspend
 * timers and listeners there. The tab normally retains its DOM for the next visit.
 * release() drops view-owned resources before the registry discards a cached
 * section. The next render must be able to rebuild it from the latest snapshot.
 */
const MAX_TAB_ELEMENTS = 4000, MAX_HIDDEN_MS = 10 * 60_000;

const TABS = TabPrefs.TABS.map(t => t.id); // nav, ⌘1–9 (shortcuts.js) and the View menu (app.rs) follow this order
const tabList = $('tabs');
const tabButtons = [...tabList.querySelectorAll('[role="tab"]')];
const tabIndicator = $('tabIndicator');
let selectedTab;

function positionTabIndicator() {
  if (!selectedTab) return;
  const left = selectedTab.offsetLeft;
  const width = selectedTab.offsetWidth;
  tabIndicator.style.width = width + 'px';
  tabIndicator.style.transform = `translateX(${left}px)`;
}
// Observe content boxes. Compact mode changes vertical padding only.
const tabResize = new ResizeObserver(positionTabIndicator);
tabButtons.forEach(button => tabResize.observe(button));
const header = $('dashboardHeader');
// Sticky offsets (thead, scroll-padding) sit below the nav.
let navHeight;
function setNavHeight() {
  if (header.getAnimations?.().length) return; // mid-transition: transitionend measures the final height
  const h = Math.round(header.offsetHeight);
  if (h !== navHeight) document.documentElement.style.setProperty('--nav-height', (navHeight = h) + 'px');
}
new ResizeObserver(setNavHeight).observe(header, { box: 'border-box' });
header.addEventListener('transitionend', e => { if (e.target === header) setNavHeight(); });
new IntersectionObserver(([entry]) => {
  header.classList.toggle('is-scrolled', !entry.isIntersecting);
}).observe($('navSentinel'));
const SEARCH_HINTS = {
  servers: 'Search ports, PIDs, processes, paths\u2026',
  sessions: 'Search sessions, folders, branches, agents\u2026',
  containers: 'Search containers, images, volumes\u2026',
  apps: 'Search apps, bundle IDs, processes, PIDs\u2026',
  coding: 'Search agents, folders, branches, sessions\u2026',
  home: 'Search what needs attention\u2026',
  machines: 'Search machines, hosts, systems\u2026',
  storage: 'Search folders and what can go\u2026',
  jobs: 'Search jobs, programs, schedules\u2026',
};
window.HuntViews = {};
window.Hunt = { sourceData: {}, tab: 'servers' };
// One empty screen for every tab: the tab's own icon in soft rings, what goes here, and how to get it there.
// hints are [label, command] chips that copy on click; act is [label, onclick JS]
window.emptyHero = ({ tab = Hunt.tab, title, text = '', hints = [], act, tone = 'accent', icon: own }) => {
  const icon = own || tabIcon(tab, 26);
  return `<section class="ehero ehero-${tone}">
        <div class="ehero-art" aria-hidden="true"><i></i><i></i><i></i><b>${icon}</b></div>
        <h2>${esc(title)}</h2>${text ? `<p>${esc(text)}</p>` : ''}
        ${hints.length ? `<div class="ehero-hints">${hints.map(([l, c]) => `<button class="ehero-hint" data-c="${esc(c)}" onclick="copyText(this.dataset.c, 'Command')" title="Click to copy"><span>${esc(l)}</span><code>${esc(c)}</code></button>`).join('')}</div>` : ''}
        ${act ? `<button class="btn-primary ehero-act" onclick="${esc(act[1])}">${esc(act[0])}</button>` : ''}
      </section>`;
};
// a search or filter hides everything: say so, and offer the way back
window.emptyMatch = (what, label = 'Clear search', clear = "document.getElementById('clearBtn')?.click()") =>
  `<div class="ematch"><span>No ${esc(what)} match.</span><button class="link-btn" onclick="${esc(clear)}">${esc(label)}</button></div>`;
// Keep at most one populated section per tab. Sweep on navigation so idle tabs
// need neither a timer nor a mutation observer to enforce the cache limits.
const tabState = Object.fromEntries(TABS.map(tab => [tab, {
  root: tab === 'servers' ? tableBody.closest('section') : $(tab + 'View'),
  hiddenAt: null, header: null, search: '', x: 0, y: 0, focus: null, caret: null,
}]));
const sharedHeader = [$('viewStats'), $('viewTools')];
const viewElements = document.querySelectorAll('[data-view]');
function releaseTab(tab, state) {
  HuntViews[tab]?.release?.();
  if (tab !== 'servers') state.root.replaceChildren();
  state.header = null;
  state.focus = null;
  state.hiddenAt = null;
}
function sweep(now) {
  for (const [tab, cached] of Object.entries(tabState)) {
    if (cached.hiddenAt !== null && now - cached.hiddenAt >= MAX_HIDDEN_MS) releaseTab(tab, cached);
  }
}
setInterval(() => sweep(Date.now()), 60_000); // an idle dashboard still lets go
let revealTimer;
// Tabs turned off (Settings, Tabs; onboarding) leave the nav and never render
let hiddenTabs = [];
const shownButtons = () => tabButtons.filter(b => !b.hidden);
Hunt.applyTabs = hidden => {
  hiddenTabs = TabPrefs.clean(hidden);
  currentSettings.hiddenTabs = hiddenTabs;
  for (const b of tabButtons) b.hidden = hiddenTabs.includes(b.dataset.tab);
  shownButtons().forEach((b, i) => { // ⌘n follows the nav as shown
    b.dataset.kbd = '⌘' + (i + 1);
    const attr = b.hasAttribute('title') ? 'title' : 'data-tip'; // tooltip.js moves title to data-tip on hover
    b.setAttribute(attr, (b.getAttribute(attr) || '').replace(/  ⌘\d$/, '') + '  ⌘' + (i + 1));
  });
  if (hiddenTabs.includes(Hunt.tab)) setTab('home'); // leave it first, then let it go
  // cached views may link into a tab that just went: let them go (never the one on screen),
  // and redraw the one on screen, whose links check tabShown()
  for (const tab of TABS) if (tab !== 'servers' && tab !== Hunt.tab && tabState[tab].root.childElementCount) releaseTab(tab, tabState[tab]);
  if (Hunt.tab !== 'servers') renderActiveView(true);
  positionTabIndicator();
};
// links into a tab (Home's "Show in …", vitals menus) only show while that tab does
window.tabShown = tab => !!TabPrefs.shortcutTab(tab, hiddenTabs);
Hunt.hiddenTabs = () => hiddenTabs;
function setTab(next, active = document.activeElement, keepTabFocus = false) {
  if (!TabPrefs.shortcutTab(next, hiddenTabs)) return;
  const button = tabButtons.find(b => b.dataset.tab === next);
  if (selectedTab !== button) {
    // Measure before changing the view or any of the tab styles.
    const hadSelection = !!selectedTab;
    selectedTab = button;
    positionTabIndicator();
    button.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
    if (hadSelection) tabIndicator.classList.add('placed');
    for (const tab of tabButtons) {
      tab.setAttribute('aria-selected', tab === button);
      tab.tabIndex = tab === button ? 0 : -1;
    }
  }
  const previous = Hunt.tab;
  if (previous !== next) {
    const now = Date.now(), state = tabState[previous];
    state.search = searchInput.value;
    state.x = window.scrollX;
    state.y = window.scrollY;
    state.focus = active === searchInput || active?.closest('[data-view]') ? active : null;
    state.caret = active === searchInput ? [active.selectionStart, active.selectionEnd, active.selectionDirection] : null;
    if (state.focus) state.focus.blur();
    Hunt.tab = next;
    clearTimeout(catchUpTimer);
    held = false;
    clearInterval(revealTimer);
    state.root.querySelectorAll('tr.row-hit').forEach(row => row.classList.remove('row-hit'));
    document.dispatchEvent(new CustomEvent('hunt:leave', { detail: previous }));
    HuntViews[previous]?.leave?.();
    state.header = sharedHeader.map(host => Array.from(host.childNodes));
    state.hiddenAt = now;
    if (state.root.getElementsByTagName('*').length > MAX_TAB_ELEMENTS) releaseTab(previous, state);
    sweep(now);
    tabState[next].hiddenAt = null;
    searchInput.value = tabState[next].search;
    sharedHeader.forEach((host, i) => host.replaceChildren(...(tabState[next].header?.[i] || [])));
    tabState[next].header = null;
  }
  document.body.dataset.tab = next;
  viewElements.forEach(el => { el.hidden = !el.dataset.view.split(' ').includes(next); });
  searchInput.placeholder = `${SEARCH_HINTS[next]}  \u2318F`;
  closeAllMenus();
  try { localStorage.setItem('hunt:tab', next); } catch {}
  resultInfo.textContent = '';
  if (next !== 'servers') renderActiveView();
  else if (Hunt.portCount?.() !== undefined) HuntViews.servers.render();
  else window.refreshExport?.();
  updateClearBtn();
  if (previous !== next) {
    document.dispatchEvent(new CustomEvent('hunt:enter', { detail: next }));
    const state = tabState[next];
    const focused = document.activeElement;
    const tabFocused = tabList.contains(focused);
    if (state.focus?.isConnected && !keepTabFocus && (!focused || focused === document.body || tabFocused)) {
      state.focus.focus({ preventScroll: true });
      if (state.caret) searchInput.setSelectionRange(...state.caret);
    } else if (active === searchInput && (!focused || focused === document.body)) {
      searchInput.focus({ preventScroll: true });
    } else if (tabFocused) {
      button.focus({ preventScroll: true });
    }
    state.focus = null;
    window.scrollTo(state.x, state.y);
  }
}
// Home's "Show in …": open the tab, find the row, scroll to it and light it up for a moment.
// Views re-render on every refresh, so the highlight is re-applied until it fades.
// A key ending in ':' matches as a prefix (Servers rows are pid:port).
window.revealRow = (tab, key, name, then) => {
  if (!tabShown(tab)) return;
  if (Hunt.tab !== tab) { tabState[tab].search = ''; setTab(tab); }
  then?.();
  if (tab === 'storage') return HuntViews.storage.reveal(key); // its rows aren't in a table, and most are folded away
  const root = tabState[tab].root;
  const find = () => [...root.querySelectorAll('tr[data-key]')].find(r => r.offsetParent && (r.dataset.key === key || (key.endsWith(':') && r.dataset.key.startsWith(key))));
  let n = 0, searched = false, scrolled = false;
  clearInterval(revealTimer);
  root.querySelectorAll('tr.row-hit').forEach(r => r.classList.remove('row-hit'));
  revealTimer = setInterval(() => {
    const row = find();
    if (!row && !searched && ++n > 6 && name && Hunt.tab === tab) { searched = true; searchInput.value = name; searchInput.dispatchEvent(new Event('input')); }
    if (row) { row.classList.add('row-hit'); if (!scrolled) { scrolled = true; window.scrollStarts?.(); row.scrollIntoView({ block: 'center', behavior: 'smooth' }); } }
    if (++n > 22) { clearInterval(revealTimer); root.querySelectorAll('tr.row-hit').forEach(r => r.classList.remove('row-hit')); }
  }, 150);
};
// Views redraw on every data refresh. A redraw between mouse-down and mouse-up swaps the
// element under the pointer and the click is lost, so refreshes wait for the button to come up.
// A hidden window doesn't redraw at all (each redraw leaves memory behind); it catches up on show.
let pressing = false, held = false, catchUpTimer;
document.addEventListener('pointerdown', () => { pressing = true; }, true);
const catchUp = () => { held = false; if (Hunt.tab === 'servers') HuntViews.servers?.render(); else renderActiveView(true); };
const release = () => {
  pressing = false;
  if (held) {
    clearTimeout(catchUpTimer);
    catchUpTimer = setTimeout(catchUp);
  }
};
document.addEventListener('pointerup', release, true);
document.addEventListener('pointercancel', release, true);
// A context menu takes the button's up event on a Mac, so it ends the press too
document.addEventListener('contextmenu', release, true);
// So do a window drag from the title bar and a native drag: the first move with no button down ends it
document.addEventListener('pointermove', (e) => { if (pressing && !e.buttons) release(); }, true);
document.addEventListener('visibilitychange', () => { if (!document.hidden && !pressing && held) catchUp(); });
function renderActiveView(fromData) {
  if (fromData && (pressing || document.hidden)) { held = true; return; }
  if (Hunt.tab !== 'servers') HuntViews[Hunt.tab]?.render(fromData);
  window.refreshExport?.();
}
// Views report what the search left, same wording as Servers
function setViewResult(shown, total) {
  Live.text(resultInfo, searchInput.value && shown !== total ? `Showing ${shown} of ${total}` : '');
}
// Pointer navigation moves focus to the tab button before its click fires.
let beforeTabClick;
tabList.addEventListener('pointerdown', () => { beforeTabClick = document.activeElement && new WeakRef(document.activeElement); });
tabList.addEventListener('click', e => {
  const button = e.target.closest('[data-tab]');
  // detail 0 = Enter/Space: keyboard activation keeps focus on the tab.
  if (button) setTab(button.dataset.tab, e.detail ? beforeTabClick?.deref() : undefined, !e.detail);
  beforeTabClick = null;
});
tabList.addEventListener('keydown', e => {
  if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
  const tabButtons = shownButtons(), index = tabButtons.indexOf(e.target);
  if (index < 0) return;
  let next;
  switch (e.key) {
    case 'ArrowLeft': next = (index + tabButtons.length - 1) % tabButtons.length; break;
    case 'ArrowRight': next = (index + 1) % tabButtons.length; break;
    case 'Home': next = 0; break;
    case 'End': next = tabButtons.length - 1; break;
    default: return;
  }
  e.preventDefault();
  tabButtons[next].focus(); // manual activation: Enter or Space selects
});

function refreshPortsView() {
  if (document.hidden || pressing) held = true; else HuntViews.servers?.render();
}

function setInitialTab(savedTab) {
  const params = new URLSearchParams(location.search);
  const q = params.get('q'); // ?q= deep-links a search, ?tab= a tab
  const ok = t => TabPrefs.shortcutTab(t, hiddenTabs);
  if (/^\d$/.test(params.get('tab'))) params.set('tab', TabPrefs.tabAt(+params.get('tab'), hiddenTabs) || ''); // ⌘n from History
  const initialTab = ok(params.get('tab')) ? params.get('tab') : ok(savedTab) ? savedTab : ok('servers') ? 'servers' : 'home';
  if (q) {
    tabState[initialTab].search = q;
    if (initialTab === Hunt.tab) searchInput.value = q;
  }
  setTab(initialTab);
}

function handleSourceData(m) {
  Hunt.sourceData[m.id] = m.data;
  // k8s data belongs to the Containers tab, and comes only when it asks: it also decides if the tab offers Kubernetes
  if (m.id === Hunt.tab || m.id === 'k8s' && Hunt.tab === 'containers') renderActiveView(true);
  document.dispatchEvent(new CustomEvent('hunt:source', { detail: m.id }));
}

function updateClearBtn() {
  clearBtn.style.display = (searchInput.value || (Hunt.tab === 'servers' && runtimeFilter.value !== 'all')) ? '' : 'none';
}
