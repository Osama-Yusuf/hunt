// Storage → Map: drag a ring, a box or a list row onto the bin to collect it, DaisyDisk style.
// Nothing moves until the bin's review: each drop is checked against the same rules a trash
// runs by (storage `trashCheck`), so the bin refuses what macOS or your apps rely on right away.
(function () {
  let el = null, items = [], onDone = null, cancelDrag = null, visit = 0;
  const cleanup = Live.delayedCleanup();
  const tilde = p => window.tildify ? tildify(p) : p;
  const dir = p => tilde(p.slice(0, p.lastIndexOf('/')) || '/');
  const total = () => items.reduce((s, i) => s + i.size, 0);
  const inside = (p, of) => p.startsWith(of.endsWith('/') ? of : of + '/');
  const CAN = `<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
    <g class="bin-lid"><path d="M3 6h18"/><path d="M9 6V4.5A1.5 1.5 0 0 1 10.5 3h3A1.5 1.5 0 0 1 15 4.5V6"/></g>
    <path d="M5 6l1 14a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2l1-14"/><path d="M10 11v6M14 11v6"/></svg>`;
  const reviewer = () => { const d = Hunt.sourceData.agents, l = d?.enabled ? d.agents.filter(x => x.installed) : []; return l.find(x => x.id === 'claude') || l[0]; };

  function paint(changed = true) {
    if (!el) return;
    const n = items.length;
    el.classList.toggle('has', n > 0);
    el.querySelector('.bin-info').html = n ? `<b>${n} item${n === 1 ? '' : 's'}</b><span>${fmtBytes(total())}</span>` : '<b>Drop to collect</b><span>Nothing moves until you review</span>';
    el.querySelector('.bin-n').textContent = n || '';
    if (changed) window.dispatchEvent(new Event('hunt-bin-change')); // the map leaves out what's in here
  }

  // the pointer is over the bin, the whole of it with room to spare: it grows as a drag starts,
  // so the can alone would slide out from under a pointer aimed at it
  const over = (x, y) => { const r = el.getBoundingClientRect(), m = 40; return x > r.left - m && x < r.right + m && y > r.top - m && y < r.bottom + m; };

  function start(e, item) {
    if (e.button !== 0 || !el) return;
    cancelDrag?.();
    const x0 = e.clientX, y0 = e.clientY;
    let ghost = null;
    const move = ev => {
      if (ev.buttons === 0) return up(ev, true); // let go outside the window: no drop, nothing left listening
      if (!ghost) {
        if (Math.hypot(ev.clientX - x0, ev.clientY - y0) < 6) return; // a click stays a click
        ghost = document.createElement('div');
        ghost.className = 'bin-ghost';
        ghost.innerHTML = `<i style="background:${item.color || 'var(--accent)'}"></i><b>${esc(item.name)}</b><span>${fmtBytes(item.size)}</span>`;
        document.body.appendChild(ghost);
        document.body.classList.add('bin-dragging');
        el.classList.add('dragging');
      }
      ghost.style.transform = `translate(${ev.clientX + 14}px, ${ev.clientY + 14}px)`;
      el.classList.toggle('over', over(ev.clientX, ev.clientY));
    };
    const up = (ev, lost) => {
      cancelDrag = null;
      window.removeEventListener('mousemove', move); window.removeEventListener('mouseup', up);
      if (!ghost) return;
      // the click that ends a drag isn't a click on whatever is under it; gone right after, so it
      // never eats a later one when no click came
      const eat = c => { c.stopPropagation(); c.preventDefault(); };
      window.addEventListener('click', eat, { capture: true, once: true });
      cleanup.after(() => window.removeEventListener('click', eat, { capture: true }), 0);
      const hit = !lost && over(ev.clientX, ev.clientY);
      el.classList.remove('dragging', 'over');
      document.body.classList.remove('bin-dragging');
      window.dispatchEvent(new Event('hunt-bin-end')); // the map lets go of what it kept lit
      hit ? drop(item, ghost) : (ghost.classList.add('gone'), cleanup.after(() => ghost.remove(), 220));
    };
    cancelDrag = () => {
      window.removeEventListener('mousemove', move); window.removeEventListener('mouseup', up);
      ghost?.remove();
      el.classList.remove('dragging', 'over');
      document.body.classList.remove('bin-dragging');
      cancelDrag = null;
    };
    window.addEventListener('mousemove', move); window.addEventListener('mouseup', up);
  }

  async function drop(item, ghost) {
    const fly = () => { if (!ghost) return; const can = el.querySelector('.bin-can').getBoundingClientRect(); ghost.style.transition = 'transform .38s cubic-bezier(.5,0,.75,0), opacity .38s'; ghost.style.transform = `translate(${can.left + can.width / 2 - 20}px, ${can.top + can.height / 2 - 10}px) scale(.2)`; ghost.style.opacity = '0'; cleanup.after(() => ghost.remove(), 400); };
    const no = msg => { ghost?.classList.add('gone'); cleanup.after(() => ghost?.remove(), 220); el.classList.remove('shake'); void el.offsetWidth; el.classList.add('shake', 'refused'); clearTimeout(el._r); el._r = setTimeout(() => el.classList.remove('refused'), 1100); if (msg) showToast(msg, 'warn'); };
    const parent = items.find(i => inside(item.path, i.path) || i.path === item.path);
    if (parent) return no(parent.path === item.path ? 'Already in the bin' : `Already in the bin, inside ${parent.name}`);
    const current = visit;
    el.classList.add('checking');
    const r = await sourceAction('storage', 'trashCheck', { path: item.path }); // says why it can't, itself
    if (current !== visit) { ghost?.remove(); return; }
    el.classList.remove('checking');
    if (!r) return no();
    items = items.filter(i => !inside(i.path, item.path)); // a folder takes the place of what's inside it
    items.push({ ...item, size: r.size ?? item.size }); // 0 is an answer: another name or clone keeps its space
    fly();
    el.classList.remove('pop'); void el.offsetWidth; el.classList.add('pop');
    paint();
  }

  function review() {
    // a drop still being checked would land after the sheet is drawn: wait for it
    if (!items.length || el.classList.contains('checking') || sheetOpen()) return;
    const plan = [...items]; // only what the sheet shows can move
    const r0 = reviewer();
    const ov = document.createElement('div');
    ov.className = 'st-review-ov';
    const rows = () => items.map(i => `<li data-path="${esc(i.path)}"><i class="bin-sw" style="background:${i.color || 'var(--accent)'}"></i>
      <span class="bin-rv"><b title="${esc(i.path)}">${esc(i.name)}</b><span title="${esc(i.path)}">${esc(dir(i.path))}</span></span><b class="bin-sz">${fmtBytes(i.size)}</b>
      <button class="bin-x" data-bin-out="${esc(i.path)}" title="Take it out of the bin" aria-label="Take ${esc(i.name)} out">×</button></li>`).join('');
    ov.innerHTML = `<div class="st-review un-review" role="dialog" aria-modal="true" aria-label="Move to the Trash">
      <div class="un-rv-head"><span class="un-ico un-ico-none">${CAN}</span><div><h3>Move to the Trash</h3><span>What you dropped in the bin. Take out anything you're not sure of</span></div><b class="un-rv-total" id="binTotal">${fmtBytes(total())}</b></div>
      <div class="st-plan bin-plan"><ul>${rows()}</ul></div>
      <p class="st-fine">Everything goes to the Trash: Put Back undoes it, and the space comes back when you empty it.</p>
      <div class="st-review-btns">${r0 ? `<button class="sel-ask ask-${esc(r0.id)} st-ask" id="binAsk" title="${esc(r0.label)} looks inside each and flags anything that isn't safe to lose. Read-only.">${window.HuntGlyph?.(r0.id) || ''}<span>Ask ${esc(r0.label)}</span></button>` : ''}<button class="hbtn" id="binCancel">Cancel</button><button class="un-danger" id="binGo">Move to the Trash · ${fmtBytes(total())}</button></div>
    </div>`;
    document.body.appendChild(ov);
    requestAnimationFrame(() => ov.classList.add('in'));
    const $ = s => ov.querySelector(s);
    const close = () => { if (ov.dataset.running) return; ov.classList.remove('in'); setTimeout(() => ov.remove(), 200); document.removeEventListener('keydown', key); };
    const key = e => { if (e.key === 'Escape') close(); };
    document.addEventListener('keydown', key);
    ov.addEventListener('click', e => {
      if (e.target === ov) return close();
      const out = e.target.closest('[data-bin-out]')?.dataset.binOut;
      if (out == null || ov.dataset.running) return;
      items = items.filter(i => i.path !== out); paint();
      if (!items.length) return close();
      e.target.closest('li').remove();
      const left = plan.filter(p => items.includes(p)).reduce((s, i) => s + i.size, 0);
      $('#binTotal').textContent = fmtBytes(left); $('#binGo').textContent = `Move to the Trash · ${fmtBytes(left)}`;
    });
    $('#binCancel').onclick = close;
    if ($('#binAsk')) $('#binAsk').onclick = async () => {
      const shown = plan.filter(p => items.includes(p));
      const request = `Hunt is about to move ${shown.length === 1 ? 'this' : `these ${shown.length}`} to the Trash. Look inside each and tell me if any isn't safe to lose: work that isn't committed, pushed, synced or backed up, files an app or project still needs, or anything that can't be downloaded or rebuilt. Say plainly which are fine.`;
      $('#binAsk').disabled = true;
      const res = await sourceAction('agents', 'start', { agent: r0.id, request, readOnly: true, cwd: '',
        items: shown.slice(0, 40).map(i => ({ kind: 'folder', name: tilde(i.path), facts: { path: i.path, size: fmtBytes(i.size) } })) });
      if (!res) { $('#binAsk').disabled = false; return; }
      close();
      window.HuntAgents?.show(res.id, { session: res.session, agent: r0.id, label: r0.label, request, readOnly: true });
    };
    $('#binGo').onclick = async () => {
      ov.dataset.running = '1';
      ov.querySelectorAll('.bin-x').forEach(b => b.remove());
      $('.st-review-btns').innerHTML = '<span class="st-running">Moving to the Trash…</span>';
      let moved = 0, failed = 0;
      for (const i of plan.filter(p => items.includes(p))) {
        const li = ov.querySelector(`li[data-path="${CSS.escape(i.path)}"]`);
        if (!li) continue;
        const r = await sourceAction('storage', 'trash', { path: i.path });
        if (r) { li.classList.add('done'); moved += r.size ?? i.size; items = items.filter(x => x !== i); }
        else { li.classList.add('failed'); failed++; }
        $('#binTotal').textContent = fmtBytes(moved);
      }
      delete ov.dataset.running;
      $('.un-rv-head h3').textContent = 'In the Trash';
      $('.st-review-btns').innerHTML = `${failed ? `<span class="st-fail">${failed} stayed in the bin</span>` : ''}<button class="st-go" id="binDone">Done</button>`;
      $('#binDone').onclick = close; $('#binDone').focus();
      if (!onDone) window.dispatchEvent(new Event('hunt-bin-stale')); // Storage was left meanwhile
      await onDone?.(); // the fresh tree first, so what just moved doesn't flash back in at full size
      paint();
    };
    $('#binGo').focus();
  }

  window.HuntBin = {
    // once, into the Map pane: it hides with the pane
    mount(host, opts) {
      onDone = opts?.onDone;
      el = host.querySelector('.bin');
      if (el) { paint(false); return; }
      el = document.createElement('div');
      el.className = 'bin';
      el.innerHTML = `<button class="bin-can" title="Drag folders and files here from the map or the list">${CAN}<em class="bin-n"></em></button>
        <div class="bin-info"></div><button class="st-go bin-review">Review</button><button class="bin-clear" title="Empty the bin: nothing is touched" aria-label="Empty the bin">×</button>`;
      host.appendChild(el);
      el.querySelector('.bin-review').onclick = review;
      el.querySelector('.bin-can').onclick = review;
      el.querySelector('.bin-clear').onclick = () => { items = []; paint(); };
      paint();
    },
    unmount() {
      cancelDrag?.();
      cleanup.flush();
      document.querySelectorAll('.bin-ghost').forEach(ghost => ghost.remove());
      visit++;
      clearTimeout(el?._r);
      el?.classList.remove('checking', 'refused', 'pop', 'shake');
      el = null; onDone = null;
    },
    drag: start,
    // from a menu: into the bin like a drop, so every trash goes through the same review
    add(item) { if (el) drop(item, null); },
    held: () => items.map(i => ({ path: i.path, size: i.size })),
  };
})();
