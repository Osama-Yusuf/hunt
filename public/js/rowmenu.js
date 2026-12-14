// Shared by the views: the hover ⋯ row menu (opened by toggleActionsMenu in dashboard.js) and shell quoting.
(function (g) {
  const shq = a => /^[\w@%+=:,./-]+$/.test(String(a)) ? String(a) : `'${String(a).replace(/'/g, `'\\''`)}'`;
  // items: button markup; '' when there are none
  const rowMenu = (id, items) => {
    items = [].concat(items).filter(Boolean).join('');
    return items ? `<button class="actions-trigger" aria-label="Actions" onclick="event.stopPropagation();toggleActionsMenu('${id}',this)">⋯</button><div class="actions-menu" id="menu-${id}">${items}</div>` : '';
  };
  // Rows hidden from a tab's list, per tab: { tab: { key: label } }. View-only, like the other per-window view state.
  const HKEY = 'hunt:hidden';
  const e = s => g.esc(s); // dashboard.js
  // parsed once; a write here or in another window (storage event) drops the copy
  let cache = null;
  const read = () => { if (!cache) { try { cache = JSON.parse(g.localStorage.getItem(HKEY)) || {}; } catch { cache = {}; } } return cache; };
  g.addEventListener?.('storage', ev => { if (ev.key === HKEY) cache = null; });
  const write = (tab, m) => {
    const all = { ...read() };
    if (Object.keys(m).length) all[tab] = m; else delete all[tab];
    cache = all;
    try { g.localStorage.setItem(HKEY, JSON.stringify(all)); } catch {}
  };
  const redraw = () => g.HuntViews?.[g.Hunt?.tab]?.render?.();
  // the open "N hidden" list stays open across re-renders; a click outside or Escape closes it
  let openTab = null;
  const doc = g.document;
  doc?.addEventListener?.('toggle', ev => { const d = ev.target; if (d.classList?.contains('hidden-rows')) openTab = d.open ? d.dataset.t : openTab === d.dataset.t ? null : openTab; }, true);
  const closeAll = () => { openTab = null; doc.querySelectorAll('details.hidden-rows[open]').forEach(d => { d.open = false; }); };
  doc?.addEventListener?.('click', ev => { if (openTab && !ev.target.closest?.('.hidden-rows')) closeAll(); });
  // first, and it stops there: Escape here doesn't also clear a selection or close a panel
  doc?.addEventListener?.('keydown', ev => { if (openTab && ev.key === 'Escape') { ev.stopPropagation(); ev.preventDefault(); closeAll(); } }, true);
  // keys under `prefix` only: one tab can hold several scopes (k8s: context/namespace/kind/)
  const scoped = (tab, prefix = '') => Object.entries(read()[tab] || {}).filter(([k]) => k.startsWith(prefix));
  const hidden = {
    // own keys only: a row named "constructor" is not hidden by Object.prototype
    map: tab => Object.assign(Object.create(null), read()[tab]),
    has: (tab, key) => Object.hasOwn(read()[tab] || {}, key),
    count: (tab, prefix) => scoped(tab, prefix).length,
    // label null shows it again; the open tab redraws
    set(tab, key, label) {
      const m = hidden.map(tab);
      if (label == null) delete m[key]; else m[key] = label;
      write(tab, m);
      redraw();
    },
    // replace a tab's map without a redraw (a view fixing up its keys mid-render)
    rewrite: (tab, m) => write(tab, m),
    // many at once: { key: label }, one write, one render
    hideAll(tab, add) { write(tab, { ...hidden.map(tab), ...add }); redraw(); },
    // one write, one render
    showAll(tab, prefix = '') {
      write(tab, Object.fromEntries(Object.entries(hidden.map(tab)).filter(([k]) => !k.startsWith(prefix))));
      redraw();
    },
    drop: (tab, list, keyOf) => list.filter(x => !hidden.has(tab, keyOf(x))),
    // the ⋯ item
    item: (tab, key, label) => `<div class="actions-divider"></div><button onclick="closeAllMenus();HuntHidden.set(this.dataset.t,this.dataset.k,this.dataset.l)" data-t="${e(tab)}" data-k="${e(key)}" data-l="${e(label)}">Hide</button>`,
    // "N hidden" in the tab's bar: a native <details>, so Tab, Enter and Space work as they are
    // present: the keys of the rows in the list now. The count is the hidden ones among them; the rest
    // (gone, or in another filter) are listed apart, so they can still be shown
    control(tab, prefix = '', present = null) {
      const m = scoped(tab, prefix), id = tab + '|' + prefix, here = present && new Set(present);
      const on = here ? m.filter(([k]) => here.has(k)) : m, off = here ? m.filter(([k]) => !here.has(k)) : [];
      if (!m.length && openTab === id) openTab = null; // gone: it doesn't reopen later
      const row = ([k, l]) => `<div class="hidden-item"><span class="trunc" title="${e(l)}">${e(l)}</span><button class="link-btn" onclick="HuntHidden.set(this.dataset.t,this.dataset.k,null)" data-t="${e(tab)}" data-k="${e(k)}">Show</button></div>`;
      return m.length ? `<details class="hidden-rows" data-t="${e(id)}"${openTab === id ? ' open' : ''}><summary title="Rows you hid from this list">${on.length} hidden</summary><div class="hidden-pop">${on.map(row).join('')}${off.length ? `<div class="hidden-off">Not present</div>${off.map(row).join('')}` : ''}
        <button class="link-btn hidden-all" onclick="HuntHidden.showAll(this.dataset.t,this.dataset.p)" data-t="${e(tab)}" data-p="${e(prefix)}">Show all</button></div></details>` : '';
    },
    // the list is empty only because of hides
    empty: (tab, n, prefix = '') => `<div class="empty-view">All ${n} are hidden. <button class="link-btn hidden-all" onclick="HuntHidden.showAll(this.dataset.t,this.dataset.p)" data-t="${e(tab)}" data-p="${e(prefix)}">Show all</button></div>`,
  };
  // A pod's Hide identity, from its owner only: a ReplicaSet's pods are its Deployment (the RS name minus
  // the pod-template-hash it ends with, when the hash is known), a DaemonSet's, Job's or StatefulSet's are
  // that owner, and a pod a Node mirrors or nothing owns is itself. pod: { name, owner: 'Kind/name', hash }
  const k8sWho = ({ name, owner, hash }) => {
    const [kind, on] = owner ? [owner.slice(0, owner.indexOf('/')), owner.slice(owner.indexOf('/') + 1)] : [];
    if (!kind || kind === 'Node') return `pod/${name}`;
    if (kind === 'ReplicaSet') return hash && on.endsWith(`-${hash}`) ? `deployment/${on.slice(0, -hash.length - 1)}` : `replicaset/${on}`;
    return `${kind.toLowerCase()}/${on}`;
  };
  g.HuntHidden = hidden;
  g.HuntRow = { shq, rowMenu, hidden, k8sWho };
  if (typeof module !== 'undefined') module.exports = g.HuntRow;
})(globalThis);
