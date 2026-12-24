// Dashboard globals: $, Hunt, HuntRow, HuntViews, copyText, esc, openLogs, searchInput, showToast,
// sourceAction, tildify, timeAgo.
// Servers started from the Ports tab: the sheet that starts one, and the list above the ports.
// sources/servers.rs reads the project, checks everything again and does the work.
(function (g) {
  const LIVE = ['starting', 'running', 'waiting', 'stopping'], SHOWN = 3;
  const PLAY = '<svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M7 4.5v15l12-7.5z"/></svg>';
  let all = false;
  const tail = p => String(p).replace(/\/+$/, '').split('/').pop();
  const runs = () => g.Hunt.runs || [];
  const byId = id => runs().find(r => r.id === id);
  const live = r => LIVE.includes(r.status);
  const post = (action, params, onError) => sourceAction('servers', action, params, onError);

  // ── The list ─────────────────────────────────────────────────────
  function why(r) {
    if (r.error) return `Couldn't start: ${r.error}`;
    if (r.taken) return `Port ${r.taken} was taken`;
    if (r.taken === 0) return 'Its port was taken';
    if (r.code === 127) return "The command wasn't found";
    return r.signal ? `Crashed with signal ${r.signal}` : `Crashed with exit code ${r.code}`;
  }
  function stateOf(r) {
    switch (r.status) {
      case 'running': return ['running', `Running, started ${timeAgo(r.since)}`];
      case 'starting': return ['working', 'Starting'];
      case 'stopping': return ['working', 'Stopping'];
      case 'waiting': return ['warn', `${why(r)}. Trying again in a moment`];
      case 'gaveup': return ['bad', `${why(r)}. It kept crashing, so Hunt stopped restarting it`];
      case 'crashed': return ['bad', why(r)];
      case 'exited': return ['stopped', 'Finished'];
      default: return ['stopped', 'Stopped'];
    }
  }
  function rowHTML(r) {
    const [dot, text] = stateOf(r), on = live(r), id = esc(r.id);
    const btn = (label, call, cls = '') => `<button class="hbtn ${cls}" onclick="HuntRuns.${call}" aria-label="${esc(`${label}: ${r.name}`)}">${label}</button>`;
    const ports = on ? r.ports || [] : [];
    return `<li class="run-row" data-id="${id}">
      <span class="status-dot ${dot}" aria-hidden="true"></span>
      <div class="run-main"><div class="run-top"><b class="trunc" title="${esc(r.dir)}">${esc(r.name)}</b>${ports.map(p => `<a class="code port-link" href="http://localhost:${+p}" target="_blank" title="Open in browser">:${+p}</a>`).join('')}<code class="trunc" title="${esc(r.command)}">${esc(r.command)}</code></div>
        <div class="run-state${dot === 'bad' ? ' bad' : ''}">${esc(text)}</div></div>
      <div class="run-acts">${btn('Logs', `log('${id}')`)}${r.status === 'stopping' ? '' : on ? btn('Stop', `stop('${id}')`) : btn('Start again', `again('${id}','start')`)}${HuntRow.rowMenu('run-' + id, [
        on && `<button onclick="HuntRuns.again('${id}','restart')">Restart</button>`,
        `<button role="menuitemcheckbox" aria-checked="${!!r.restart}" onclick="HuntRuns.keep('${id}',${!r.restart})">Restart if it crashes${r.restart ? '<span class="run-tick" aria-hidden="true">✓</span>' : ''}</button>`,
        `<button onclick="copyText(this.dataset.c, 'Command')" data-c="${esc(r.command)}">Copy command</button>`,
        `<button onclick="copyText(this.dataset.c, 'Path')" data-c="${esc(r.dir)}">Copy folder path</button>`,
        !on && `<div class="actions-divider"></div><button class="danger" onclick="HuntRuns.remove('${id}')">Remove from this list</button>`,
      ])}</div></li>`;
  }
  function html(list, term = '') {
    const q = term.toLowerCase();
    const match = list.filter(r => !q || [r.name, r.dir, r.command, ...(r.ports || [])].some(v => String(v).toLowerCase().includes(q)));
    if (!match.length) return '';
    // what runs or needs a look stays in view; the ones that ended well fold away
    const quiet = r => r.status === 'stopped' || r.status === 'exited';
    const loud = match.filter(r => !quiet(r)), rest = match.filter(quiet), shown = all || q ? rest : rest.slice(0, Math.max(0, SHOWN - loud.length));
    const more = rest.length - shown.length;
    return `<section class="runs" aria-label="Started from Hunt"><h3>Started from Hunt</h3><ul>${[...loud, ...shown].map(rowHTML).join('')}</ul>${
      more ? `<button class="link-btn run-more" onclick="HuntRuns.more(true)">Show ${more} stopped</button>` : all && rest.length > SHOWN && !q ? '<button class="link-btn run-more" onclick="HuntRuns.more(false)">Show fewer</button>' : ''}</section>`;
  }
  function render() {
    const el = $('runs');
    if (el) el.html = html(runs(), searchInput.value);
  }

  const showLog = r => openLogs('', '', r);
  async function again(id, action) {
    const r = byId(id);
    if (!r) return;
    const a = await post(action, { id });
    if (a?.conflict) open({ dir: r.dir, command: r.command, restart: r.restart, conflict: a.conflict });
    else if (a) showToast(`${r.name} ${action === 'restart' ? 'restarted' : 'started'}`);
  }
  async function stop(id) { if (await post('stop', { id })) showToast(`${byId(id)?.name || 'Server'} stopped`); }
  const keep = (id, on) => post('keep', { id, on });
  const remove = id => post('remove', { id });

  // ── The sheet ────────────────────────────────────────────────────
  function conflictHTML(c) {
    const at = c.dir ? ` in ${tildify(c.dir)}` : '';
    const who = !c.pid ? `Port ${c.port} is taken by something of macOS's or another user's.`
      : `Port ${c.port} is ${c.after ? 'still ' : ''}taken by ${c.name}${at} (PID ${c.pid}).`;
    const next = c.canStop ? (c.after ? "It didn't let go, or something started it again." : '') : c.pid ? "Hunt won't stop an app to free its port." : '';
    return `<p><b>${esc(who)}</b> ${esc(next)}</p><div class="run-conflict-acts">${c.canStop ? '<button type="button" class="hbtn danger" data-over="stop">Stop it and start</button>' : ''}<button type="button" class="hbtn" data-over="anyway">Start anyway</button></div>`;
  }
  function commandsHTML(list, picked) {
    const one = c => `<button type="button" class="run-cmd" data-cmd="${esc(c.command)}" aria-pressed="${c.command === picked}"><b class="trunc">${esc(c.name)}</b><span class="trunc" title="${esc(c.body || c.command)}">${esc(c.body || c.command)}</span><em>${esc(c.from)}</em></button>`;
    const main = list.filter(c => c.likely), rest = list.filter(c => !c.likely);
    if (!main.length) return rest.map(one).join('');
    return main.map(one).join('') + (rest.length ? `<details${rest.some(c => c.command === picked) ? ' open' : ''}><summary>${rest.length} other script${rest.length > 1 ? 's' : ''}</summary><div class="run-cmds">${rest.map(one).join('')}</div></details>` : '');
  }
  const formHTML = o => `<form class="modal jc run-form" tabindex="-1" novalidate role="dialog" aria-modal="true" aria-label="Start a server">
      <div class="modal-header"><div class="modal-title">Start a server</div><span class="jc-keys" aria-hidden="true"><kbd>⌘</kbd><kbd>↵</kbd> start</span><button type="button" class="modal-close" data-close aria-label="Close">&times;</button></div>
      <div class="run-body">
        <label>Project folder<span class="jc-inrow"><input name="dir" class="code" list="runPaths" autocomplete="off" spellcheck="false" placeholder="~/code/my-app" value="${esc(tildify(o.dir || ''))}"${o.dir ? '' : ' autofocus'}><button type="button" class="jc-browse" data-pick="dir" data-folder="true">Browse…</button></span></label>
        <datalist id="runPaths"></datalist>
        <div class="run-folders" role="group" aria-label="Folders Hunt knows"></div>
        <div class="run-note" role="status"></div>
        <div class="run-cmds run-list" role="group" aria-label="Commands in this project"></div>
        <label>Command<input name="command" class="code" autocomplete="off" spellcheck="false" maxlength="2000" placeholder="npm run dev" value="${esc(o.command || '')}"${o.dir ? ' autofocus' : ''}></label>
        <label class="jc-check-row"><input type="checkbox" name="restart"${o.restart ? ' checked' : ''}><span>Restart it if it crashes <span class="run-dim">(stops trying after 5 quick crashes)</span></span></label>
        <div class="jc-card-sum run-sum" hidden><div class="jc-cs-row"><span class="jc-cs-k">Runs</span><b class="code" data-sum="command"></b></div><div class="jc-cs-row" hidden><span class="jc-cs-k">Script</span><b class="code" data-sum="body"></b></div><div class="jc-cs-row"><span class="jc-cs-k">In</span><b class="code" data-sum="dir"></b></div></div>
        <p class="run-dim">It keeps running when you close the window or quit Hunt. It ends when you stop it, log out or restart the Mac.</p>
        <div class="run-conflict" role="alert" hidden></div>
        <div class="job-form-err" role="alert"></div>
      </div>
      <div class="modal-footer"><button type="button" class="btn-cancel" data-close>Cancel</button><button type="submit" class="btn-primary" disabled>${PLAY} Start</button></div>
    </form>`;

  function open(o = {}) {
    document.querySelector('.run-ov')?.remove();
    const ov = document.createElement('div');
    ov.className = 'modal-overlay jc-ov run-ov';
    ov.innerHTML = formHTML(o);
    document.body.appendChild(ov);
    const f = ov.querySelector('form'), { dir, command, restart } = f.elements, el = s => f.querySelector(s);
    const err = el('.job-form-err'), note = el('.run-note'), box = el('.run-conflict'), go = el('[type=submit]');
    // read: the folder the commands below belong to. typed: the command is yours, so a new folder keeps it
    let read = null, project = { commands: [] }, typed = !!o.command, ask = 0, timer, busy = false, held = null;
    const close = () => { clearTimeout(timer); ask++; ov.remove(); };

    function paint() {
      const cmd = command.value.trim();
      el('.run-list').html = commandsHTML(project.commands, cmd);
      f.querySelectorAll('.run-folders button').forEach(b => b.setAttribute('aria-pressed', read === b.dataset.dir));
      el('.run-sum').hidden = !read || !cmd;
      el('[data-sum="command"]').textContent = cmd;
      const script = project.commands.find(c => c.command === cmd && c.body), body = el('[data-sum="body"]');
      body.textContent = script ? script.body + (script.maybe ? '\n(depending on its version and settings, your package manager may skip the pre and post steps)' : '') : '';
      body.parentElement.hidden = !script;
      el('[data-sum="dir"]').textContent = read || '';
      go.disabled = busy || !read || !cmd;
    }
    const conflict = c => { held = c; box.hidden = !c; box.html = c ? conflictHTML(c) : ''; if (c) box.scrollIntoView?.({ block: 'nearest' }); };
    // a changed answer is a new question: what was said about the last one goes
    const fresh = () => { err.textContent = ''; conflict(null); };

    async function look() {
      clearTimeout(timer);
      const at = dir.value.trim(), n = ++ask;
      if (!at) return;
      const r = await post('inspect', { dir: at }, m => { if (n === ask) note.textContent = m; });
      if (n !== ask || !r) return;
      read = r.dir;
      project = r;
      note.textContent = r.note || (r.commands.length ? '' : 'No scripts or Procfile here. Type the command to run.');
      if (!typed) {
        const pick = r.last || r.commands.find(c => c.likely);
        command.value = pick?.command || '';
        restart.checked = !!r.last?.restart;
      }
      paint();
    }
    function moved() {
      read = null; ask++;
      project = { commands: [] };
      note.textContent = '';
      if (!typed) command.value = '';
      fresh();
      paint();
      clearTimeout(timer);
      timer = setTimeout(look, 250);
    }
    async function start(extra = {}) {
      if (busy || !read || !command.value.trim()) return;
      busy = true;
      fresh();
      paint();
      const what = { dir: read, command: command.value.trim(), restart: restart.checked };
      const r = await post('start', { ...what, ...extra }, m => { err.textContent = m; });
      busy = false;
      if (!ov.isConnected) return;
      paint();
      if (r?.conflict) { conflict(r.conflict); box.querySelector('button')?.focus(); }
      else if (r) { close(); showLog({ id: r.id, name: tail(what.dir), command: what.command }); }
    }

    dir.addEventListener('input', moved);
    dir.addEventListener('keydown', e => { if (e.key === 'Enter' && !e.metaKey && !e.isComposing) { e.preventDefault(); look(); } });
    command.addEventListener('input', () => { typed = !!command.value.trim(); fresh(); paint(); });
    HuntViews.jobs.wirePaths(f, el('#runPaths'));
    ov.addEventListener('mousedown', e => { if (e.target === ov) close(); });
    ov.addEventListener('keydown', e => { if (e.key !== 'Tab') e.stopPropagation(); }); // page shortcuts stay out; menus.js keeps Tab inside
    // on the document: a button that just went away or turned off leaves the focus nowhere
    document.addEventListener('keydown', function onKey(e) {
      if (!ov.isConnected) return document.removeEventListener('keydown', onKey, true);
      const act = e.key === 'Escape' ? close : e.key === 'Enter' && e.metaKey ? start : null;
      if (act) e.preventDefault();
      if (act || e.key !== 'Tab' && !ov.contains(e.target)) e.stopPropagation();
      act?.();
    }, true);
    f.addEventListener('submit', e => { e.preventDefault(); start(); });
    f.addEventListener('click', e => {
      const b = e.target.closest('button');
      if (!b) return;
      if (b.hasAttribute('data-close')) close();
      else if (b.dataset.dir) { dir.value = tildify(b.dataset.dir); typed = false; moved(); look(); }
      else if (b.dataset.cmd) { command.value = b.dataset.cmd; typed = false; fresh(); paint(); }
      else if (b.dataset.over) start(b.dataset.over === 'stop' ? { stop: held } : { anyway: true });
    });
    post('folders', {}, () => {}).then(r => {
      if (!ov.isConnected) return;
      el('.run-folders').html = (r?.folders || []).slice(0, 12).map(x => `<button type="button" data-dir="${esc(x.path)}" title="${esc(`${x.path}\n${x.why}`)}">${esc(tildify(x.path).split('/').slice(-2).join('/'))}</button>`).join('');
      paint();
    });
    if (o.dir) look().then(() => { if (o.conflict && ov.isConnected) { conflict(o.conflict); box.querySelector('button')?.focus(); } });
    return ov;
  }

  g.HuntRuns = {
    open, stop, again, keep, remove, render, html, stateOf, commandsHTML, conflictHTML,
    log: id => { const r = byId(id); if (r) showLog(r); },
    more(on) { all = on; render(); },
  };

  if (runs().length) render(); // the first ports can come before this file

  // "Start again" in the port history: the sheet, filled in. The address is cleared so a reload doesn't ask twice
  const from = new URLSearchParams(g.location?.search || '').get('start');
  if (from) {
    history.replaceState(null, '', '/?tab=servers');
    open({ dir: from });
  }
})(window);
