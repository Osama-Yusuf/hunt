// Browse apps (Containers): the catalog in the shared gallery (js/gallery.js), an app's install form,
// and the page of one that's installed. The server (sources/containers/market.rs) holds the catalog,
// checks every answer and does the work; passwords come here only when you press Show or Copy.
(function () {
  const ic = (p, size = 18) => viewIcon(p, size, ' aria-hidden="true"', 1.8);
  const CATEGORIES = [
    { id: 'Databases', name: 'Databases', blurb: 'For the project you are building.', icon: ic('<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v14c0 1.7 3.6 3 8 3s8-1.3 8-3V5"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>') },
    { id: 'Developer tools', name: 'Developer tools', blurb: 'Code, mail, diagrams and automation.', icon: ic('<path d="m8 7-5 5 5 5M16 7l5 5-5 5M14 4l-4 16"/>') },
    { id: 'Everyday', name: 'Everyday', blurb: 'Notes, documents, money and passwords, kept on this Mac.', icon: ic('<path d="M3 11l9-8 9 8v9a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"/>') },
    { id: 'Media', name: 'Media', blurb: 'Your films, music, books and photos on every device.', icon: ic('<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M10 9v6l5-3z"/>') },
    { id: 'Monitoring', name: 'Monitoring', blurb: 'Know what is up, slow or full.', icon: ic('<path d="M3 12h4l3-8 4 16 3-8h4"/>') },
    { id: 'AI', name: 'AI', blurb: 'A home for your own models.', icon: ic('<path d="M12 3l1.9 5.6L19.5 10.5l-5.6 1.9L12 18l-1.9-5.6L4.5 10.5l5.6-1.9z"/><path d="M19 16v5M16.5 18.5h5"/>') },
  ];
  // the ones Simple Icons doesn't have
  const GLYPH = {
    mailpit: '<rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="m4 7 8 6 8-6"/>',
    'it-tools': '<path d="M14.7 6.3a4.5 4.5 0 0 0-6 5.7L3 17.7 6.3 21l5.7-5.7a4.5 4.5 0 0 0 5.7-6L15 12l-3-3z"/>',
    'stirling-pdf': '<path d="M14 2.5H7a2 2 0 0 0-2 2v15a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-12z"/><path d="M14 2.5v5h5M9 13h6M9 17h4"/>',
    memos: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
    changedetection: '<path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
    navidrome: '<path d="M9 18V5l11-2v13"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="17.5" cy="16" r="2.5"/>',
    dozzle: '<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="m7 9 3 3-3 3M13 15h4"/>',
    'open-webui': '<path d="M21 12a8 8 0 0 1-8 8H4l1.8-3.4A8 8 0 1 1 21 12z"/><path d="M9 12h.01M13 12h.01M17 12h.01"/>',
  };
  const FEATURED = ['n8n', 'jellyfin', 'uptime-kuma'];
  let icons = null, data = null;
  const wait = ms => new Promise(r => setTimeout(r, ms));

  // a failed call throws, so the gallery's own error page can show it
  async function act(name, params) {
    let why = '';
    const r = await sourceAction('containers', name, params, e => { why = e; });
    if (!r) throw new Error(why || 'Hunt did not answer');
    return r;
  }
  // every brand's logo is in one file: keep only ours
  async function loadIcons(apps) {
    if (icons) return;
    const want = new Set(apps.map(a => a.icon).filter(Boolean));
    const all = await fetch('/vendor/icons.json').then(r => r.json()).catch(() => null);
    if (all) icons = Object.fromEntries(all.filter(i => want.has(i[0])).map(i => [i[0], i[3]]));
  }
  const iconOf = a => icons?.[a.icon] ? `<svg viewBox="0 0 24 24" fill="currentColor"><path d="${esc(icons[a.icon])}"/></svg>` : GLYPH[a.id] ? ic(GLYPH[a.id], 24) : '';
  const mine = id => data.installed.filter(i => i.id === id);
  const live = id => mine(id).filter(i => i.state !== 'kept');
  const items = () => data.apps.map(a => ({
    id: a.id, name: a.name, blurb: a.blurb, category: a.category, icon: iconOf(a), tint: a.color, tags: a.tags,
    installed: live(a.id).length > 0, badge: mine(a.id).length ? 'Data kept' : '',
  }));
  async function reload() {
    data = await act('apps');
    await loadIcons(data.apps);
  }
  // `shop` holds the open gallery's handle for the pages in it: nothing keeps a closed one alive
  const refresh = async shop => { await reload(); shop.now?.update({ items: items() }); };

  let opening = false;
  // `pick` is an app id; `fresh` asks for the form of one you already have
  async function open(pick, fresh = false) {
    closeAllMenus();
    if (opening) return;
    opening = true;
    try {
      await reload();
      const shop = {};
      shop.now = HuntGallery.open({ title: 'Apps', items: items(), categories: CATEGORIES, featured: FEATURED, verb: 'Install', pick,
        onPick: item => { const f = fresh && item.id === pick; fresh = false; return page(shop, data.apps.find(a => a.id === item.id), f); } });
    } catch (e) { showToast(e.message, 'warn'); }
    opening = false;
  }

  // ── What the detail page shows ──
  async function page(shop, app, fresh) {
    await refresh(shop); // Docker may have started, or a stack gone, since the list was read
    if (data.docker) return dockerPage(app);
    if (live(app.id).length && !fresh) return installedPage(app);
    return installPage(shop, app, fresh);
  }

  const DOCKER = {
    missing: ['Apps run in Docker. Install one of these, open it once, then come back.', [['OrbStack', 'brew install orbstack'], ['Docker Desktop', 'brew install --cask docker-desktop'], ['Colima', 'brew install colima docker docker-compose']]],
    stopped: ['Start the one you use, then check again.', [['OrbStack', 'open -a OrbStack'], ['Docker Desktop', 'open -a Docker'], ['Colima', 'colima start']]],
    cli: ['Docker is running, but its command line tool is missing.', [['Install it', 'brew install docker docker-compose']]],
    compose: ['Docker is running, but it needs Compose to set apps up.', [['Install it', 'brew install docker-compose']]],
  };
  const cmdRow = (label, cmd) => `<li><span>${esc(label)}</span><code>${esc(cmd)}</code><button type="button" class="hbtn" data-copy="${esc(cmd)}" aria-label="Copy the ${esc(label)} command">Copy</button></li>`;
  function dockerPage(app) {
    const [text, cmds] = DOCKER[data.docker.kind] || DOCKER.stopped;
    return {
      html: `<section class="gal-warn"><b>${esc(data.docker.reason)}.</b> ${esc(text)}</section><ul class="am-list">${cmds.map(c => cmdRow(...c)).join('')}</ul>`,
      actions: [{ label: 'Check again', run: () => open(app.id) }],
      mount: wireCopies,
    };
  }
  function wireCopies(form) {
    form.addEventListener('click', e => { const b = e.target.closest('[data-copy]'); if (b) copyText(b.dataset.copy, 'Command'); });
  }

  const field = (key, label, input, hint, wide) => `<label class="gal-field${wide ? ' wide' : ''}">${esc(label)}${input}<small data-hint="${esc(key)}"${hint ? ` data-base="${esc(hint)}"` : ''}>${esc(hint)}</small></label>`;
  const text = (name, value, more = '') => `<input name="${esc(name)}" value="${esc(value)}" autocomplete="off" autocapitalize="off" spellcheck="false" ${more}>`;

  // the form for a plan. Drawn again only when a name moves it between new and kept data
  function formHTML(app, plan) {
    const ask = app.ask || [], others = mine(app.id).filter(i => i.state === 'kept' && i.name !== plan.name);
    const swap = others.map(i => ` <button type="button" class="linkish" data-name="${esc(i.name)}">Use the data of ${esc(i.name)}</button>`).join('');
    return `<p class="am-about">${esc(app.about)}</p>
      ${app.risk ? `<section class="gal-warn"><b>Can control Docker.</b> ${esc(app.risk)}</section>` : ''}
      ${plan.reuse && plan.lost.length ? `<section class="gal-warn"><b>Some of its old data is gone.</b> ${plan.lost.length === 1 ? 'This volume was' : 'These volumes were'} deleted: ${esc(plan.lost.join(', '))}. ${esc(app.name)} starts ${plan.lost.length === 1 ? 'it' : 'them'} empty, with the same login. <button type="button" class="linkish" data-fresh>Start fresh instead</button>${swap}</section>`
        : plan.reuse ? `<section class="gal-warn am-kept"><b>Your data from last time is still here.</b> ${esc(app.name)} picks up where it left off, with the same login. <button type="button" class="linkish" data-fresh>Start fresh instead</button>${swap}</section>`
        : swap ? `<section class="gal-warn am-kept"><b>You have data from before.</b>${swap}</section>` : ''}
      <div class="gal-fields">
        ${plan.asks.filter(a => !a.locked).map(a => { const q = ask.find(x => x.key === a.key);
          return q.folder ? field(a.key, q.label, `<span class="am-pick">${text(a.key, a.value, 'data-ask placeholder="/path/to/folder"')}<button type="button" class="hbtn" data-pick="${esc(a.key)}">Choose…</button></span>`, q.hint, true)
            : field(a.key, q.label, text(a.key, a.value, 'data-ask maxlength="32"'), ''); }).join('')}
        ${plan.ports.map(p => field(p.key, p.label, text(p.key, p.value, 'data-port inputmode="numeric" maxlength="5"'), '')).join('')}
      </div>
      <fieldset class="am-net"><legend>Who can open it</legend>
        <label><input type="radio" name="network" value=""${plan.network ? '' : ' checked'}><span><b>Only this Mac</b><small>Nobody else can reach it.</small></span></label>
        <label><input type="radio" name="network" value="1"${plan.network ? ' checked' : ''}><span><b>My network too</b><small>Phones and computers on your Wi-Fi.</small></span></label>
      </fieldset>
      <section class="gal-warn" data-lan hidden><b>Anyone on the networks you join can reach it</b>, at home and in a café. ${esc(app.lan || (app.login ? 'They still need its login.' : 'Set up your account in it first.'))}</section>
      <section class="gal-sec"><h4>What Hunt will run</h4>
        <p class="am-sum" data-sum></p>
        <pre class="gal-code" data-compose tabindex="0" aria-label="Compose file"></pre>
        <details class="am-more"><summary>Settings file and name</summary>
          <pre class="gal-code" data-env tabindex="0" aria-label="Settings file"></pre>
          <div class="gal-fields">${field('name', 'Stack name', text('name', plan.name, 'maxlength="40"'), '', true)}</div></details></section>`;
  }

  async function installPage(shop, app, fresh) {
    let plan = await act('appPlan', { app: app.id, fresh });
    const touched = new Set(); // ports and the name move on their own until you type one
    const size = plan.size >= 1000 ? `${(plan.size / 1000).toFixed(1)} GB` : `${plan.size} MB`;
    const kept = mine(app.id).filter(i => i.state === 'kept');
    const verb = () => plan.reuse ? 'Install again' : 'Install';
    const params = form => ({
      app: app.id, fresh, network: form.elements.network.value === '1',
      name: touched.has('name') ? form.elements.name.value : undefined,
      ports: Object.fromEntries([...form.querySelectorAll('[data-port]')].filter(i => touched.has(i.name)).map(i => [i.name, i.value])),
      answers: Object.fromEntries([...form.querySelectorAll('[data-ask]')].map(i => [i.name, i.value])),
    });

    // install what the page shows, down to the ports Hunt picked
    const shown = form => ({ ...params(form), name: plan.name, reuse: plan.reuse, ports: Object.fromEntries(plan.ports.map(p => [p.key, p.value])) });
    let recheck = () => {};
    return {
      html: formHTML(app, plan), note: `About ${size} to download`,
      primary: { label: verb(), run: (form, progress, signal) => install(shop, app, shown(form), progress, signal).catch(e => { recheck(); throw e; }) },
      actions: [
        ...kept.map(k => ({ label: kept.length > 1 ? `Delete data of ${k.name}` : 'Delete old data', danger: true, run: () => remove(k.name, true, false, false, true) })),
        { label: 'Website', run: () => { window.open(app.site); } },
      ],
      mount(form, ui) {
        let timer, seq = 0, dead = false;
        const el = k => form.elements[k];
        const hint = (key, error, note, suggest) => {
          const h = form.querySelector(`[data-hint="${key}"]`), input = el(key);
          if (!h || !input) return;
          // an empty answer is asked for by the button's reason, not in red before you typed
          const show = error && (touched.has(key) || input.value) ? error : '';
          input.setAttribute('aria-invalid', show ? 'true' : 'false');
          h.classList.toggle('bad', !!show);
          h.html = show ? `${esc(show)}.${suggest ? ` <button type="button" class="linkish" data-use="${esc(key)}" data-v="${esc(suggest)}">Use ${esc(suggest)}</button>` : ''}`
            : esc(note ? `${note}, so this is the next free one.` : h.dataset.base || '');
        };
        const paint = () => {
          for (const p of plan.ports) { if (!touched.has(p.key)) el(p.key).value = p.value; hint(p.key, p.error, p.note, p.suggest); }
          for (const a of plan.asks) hint(a.key, a.error);
          if (!touched.has('name')) el('name').value = plan.name;
          hint('name', plan.nameError);
          form.querySelector('[data-lan]').hidden = !plan.network;
          form.querySelector('[data-compose]').textContent = plan.compose;
          form.querySelector('[data-env]').textContent = plan.env;
          const n = plan.images.length;
          form.querySelector('[data-sum]').textContent = `${n === 1 ? 'One container' : `${n} containers`}, as a Compose stack called ${plan.name}. The files go in ${tildify(plan.folder)} and are yours to edit.`;
          ui.ready(plan.problem || '');
        };
        // new and kept data ask for different things
        const redraw = () => {
          const at = document.activeElement?.name;
          form.innerHTML = formHTML(app, plan);
          ui.label(verb());
          if (at === 'name') { form.querySelector('.am-more').open = true; el('name').focus(); }
        };
        const check = async () => {
          const n = ++seq;
          try {
            const p = await act('appPlan', params(form));
            if (dead || n !== seq) return;
            const flip = p.reuse !== plan.reuse || (p.reuse && p.name !== plan.name);
            plan = p;
            if (flip) redraw();
            paint();
          } catch (e) { if (!dead && n === seq) ui.ready(e.message); }
        };
        recheck = () => { if (!dead) check(); };
        const soon = () => { seq++; clearTimeout(timer); ui.ready('Checking…'); timer = setTimeout(check, 250); };
        form.addEventListener('input', e => { if (e.target.name) { touched.add(e.target.name); soon(); } });
        form.addEventListener('click', async e => {
          const use = e.target.closest('[data-use]'), pick = e.target.closest('[data-pick]'), name = e.target.closest('[data-name]');
          if (e.target.closest('[data-fresh]')) open(app.id, true);
          if (name) { el('name').value = name.dataset.name; touched.add('name'); soon(); }
          if (use) { el(use.dataset.use).value = use.dataset.v; touched.add(use.dataset.use); soon(); el(use.dataset.use).focus(); }
          if (pick) {
            pick.disabled = true;
            try { const r = await act('appFolder'); if (r.path && !dead) { el(pick.dataset.pick).value = r.path; touched.add(pick.dataset.pick); soon(); } } catch (x) { showToast(x.message, 'warn'); }
            pick.disabled = false;
          }
        });
        paint();
        return () => { dead = true; clearTimeout(timer); };
      },
    };
  }

  async function install(shop, app, params, progress, signal) {
    const { name, id } = await act('appInstall', params);
    const cancel = () => act('appCancel', { name, id }).catch(() => {});
    if (signal.aborted) cancel(); else signal.addEventListener('abort', cancel, { once: true });
    let j, lost = 0;
    for (;;) {
      try { j = await act('appProgress', { name, id }); lost = 0; } catch (e) { if (++lost > 5) throw e; await wait(1000); continue; }
      if (j.state !== 'running') break;
      progress(j.text, j.fraction);
      await wait(400);
    }
    await refresh(shop).catch(() => {});
    if (j.state === 'cancelled') { if (j.error) showToast(j.error.trim(), 'warn'); throw signal.reason || new Error('Cancelled'); }
    if (j.state === 'failed') throw new Error(j.error);
    const r = j.result, where = r.url ? r.url.replace(/^http:\/\//, '').replace(/\/$/, '') : `localhost:${r.port}`;
    return {
      title: r.ready ? `${app.name} is running` : `${app.name} is still starting`,
      text: [r.ready ? `It’s at ${where}.` : `It runs, but hasn’t answered at ${where} yet. Give it a few minutes.`,
        r.user && r.secret ? `Log in as ${r.user}.` : '', ...r.notes].filter(Boolean).join(' '),
      actions: [
        r.ready && r.url && { label: `Open ${app.name}`, run: () => { window.open(r.url); } },
        r.connect === true && { label: 'Copy connection string', run: () => copySecret(name, 'connect', 'Connection string') },
        r.secret && { label: `Copy ${r.secret.toLowerCase()}`, run: () => copySecret(name, 'secret', r.secret) },
        { label: 'Details', run: () => open(app.id) },
      ].filter(Boolean),
    };
  }
  // the write starts inside the click and waits for the value: after a round trip WebKit refuses it
  async function copySecret(name, key, what) {
    const value = act('appSecrets', { name }).then(s => new Blob([s[key]], { type: 'text/plain' }));
    try {
      await navigator.clipboard.write([new ClipboardItem({ 'text/plain': value })]);
      showToast(`${what} copied`);
    } catch (e) {
      await value; // the server's reason, if that's what failed
      throw new Error(`Couldn’t copy it. Use Show under Details, or the .env file (${e.message})`);
    }
  }

  // ── One you have: where it is, how to get in, how to get rid of it ──
  function installedPage(app) {
    const list = live(app.id);
    const row = (label, value, buttons) => `<li><span>${esc(label)}</span><code>${value}</code>${buttons}</li>`;
    const copy = (v, what) => `<button type="button" class="hbtn" data-copy="${esc(v)}" aria-label="Copy ${esc(what)}">Copy</button>`;
    const block = i => {
      const on = i.state === 'running', part = i.state === 'partial';
      return `<section class="am-app" data-name="${esc(i.name)}">
        <header><span class="am-dot${on ? ' on' : ''}"></span><b>${esc(i.name)}</b><span>${on ? 'Running' : part ? 'Partly running' : 'Stopped'}</span>
          ${!on ? `<button type="button" class="btn-primary" data-start>${part ? 'Start the rest' : 'Start'}</button>` : i.url ? `<a class="btn-primary" href="${esc(i.url)}" target="_blank" rel="noopener">Open</a>` : ''}</header>
        <ul class="am-list">
          ${row(i.url ? 'Address' : 'Host and port', esc(i.url || `localhost:${i.port}`), copy(i.url || `localhost:${i.port}`, 'the address'))}
          ${i.lan ? row('On your network', esc(i.lan), copy(i.lan, 'the network address')) : ''}
          ${i.user ? row('User', esc(i.user), copy(i.user, 'the user')) : ''}
          ${i.secret ? row(i.secret, '<span data-secret>••••••••••••</span>', `<button type="button" class="hbtn" data-show aria-pressed="false">Show</button><button type="button" class="hbtn" data-take="secret" data-what="${esc(i.secret)}">Copy</button>`) : ''}
          ${typeof i.connect === 'string' ? row('Endpoint', esc(i.connect), copy(i.connect, 'the endpoint'))
            : i.connect ? row('Connection string', 'Has the password in it', '<button type="button" class="hbtn" data-take="connect" data-what="Connection string">Copy</button>') : ''}
        </ul>
        ${list.length > 1 ? `<button type="button" class="linkish am-remove" data-remove>Uninstall ${esc(i.name)}…</button>` : ''}</section>`;
    };
    const login = list.some(i => i.secret && i.url);
    return {
      html: `${list.map(block).join('')}
        ${app.notes?.length || login ? `<section class="gal-sec"><h4>Good to know</h4><ul class="am-notes">${(app.notes || []).map(n => `<li>${esc(n)}</li>`).join('')}${login ? '<li>This is the login it was installed with. If you change it inside the app, Hunt won’t know.</li>' : ''}</ul></section>` : ''}
        <p class="am-sum">Start, stop, update and logs are in the Stacks tab. The files are in ${esc(tildify(list[0].folder))}.</p>`,
      actions: [
        ...(list.length === 1 ? [{ label: 'Uninstall…', danger: true, run: () => uninstall(list[0].name) }] : []),
        { label: 'Install another', run: () => open(app.id, true) },
      ],
      mount(form) {
        wireCopies(form);
        form.addEventListener('click', async e => {
          const b = e.target.closest('button'), name = e.target.closest('[data-name]')?.dataset.name;
          if (!b || !name || b.disabled) return;
          try {
            if (b.matches('[data-take]')) await copySecret(name, b.dataset.take, b.dataset.what);
            else if (b.matches('[data-remove]')) await uninstall(name);
            else if (b.matches('[data-start]')) {
              const was = b.textContent;
              b.disabled = true; b.textContent = 'Starting…';
              try { await act('stack', { stack: name, op: 'start' }); await open(app.id); } finally { b.disabled = false; b.textContent = was; }
            } else if (b.matches('[data-show]')) {
              const out = form.querySelector(`[data-name="${CSS.escape(name)}"] [data-secret]`), shown = b.getAttribute('aria-pressed') === 'true';
              out.textContent = shown ? '••••••••••••' : (await act('appSecrets', { name })).secret;
              b.setAttribute('aria-pressed', String(!shown));
              b.textContent = shown ? 'Show' : 'Hide';
            }
          } catch (x) { showToast(x.message, 'warn'); }
        });
      },
    };
  }

  // Asks about the data on its own: kept unless you tick it. Resolves to null, or { data }
  function askUninstall(i, vols) {
    return new Promise(resolve => {
      const ov = document.createElement('div'), back = document.activeElement;
      ov.className = 'modal-overlay confirm-overlay';
      ov.style.display = 'flex';
      ov.innerHTML = `<div class="modal confirm-modal am-un" role="alertdialog" aria-modal="true" aria-labelledby="amUnT">
        <div class="confirm-msg" id="amUnT">Uninstall ${esc(i.name)}?</div>
        ${i.data === false ? '<p>Its container, network and settings folder are removed. It keeps no data of its own.</p>'
          : `<p>Its containers and network are removed. Its data and login stay, so installing it again picks up where you left off.</p>
        <label class="am-wipe"><input type="checkbox"><span><b>Delete its data too</b><small>${esc(vols)} This can’t be undone.</small></span></label>`}
        <div class="modal-footer"><button class="btn-cancel" data-no>Cancel <kbd>Esc</kbd></button><button class="btn-danger" data-yes>Uninstall</button></div></div>`;
      const box = ov.querySelector('input'), yes = ov.querySelector('[data-yes]');
      const done = v => { ov.remove(); if (back?.isConnected) back.focus({ preventScroll: true }); resolve(v); };
      if (box) box.onchange = () => { yes.textContent = box.checked ? 'Uninstall and delete data' : 'Uninstall'; };
      yes.onclick = () => done({ data: box ? box.checked : true });
      ov.querySelector('[data-no]').onclick = () => done(null);
      ov.onclick = e => { if (e.target === ov) done(null); };
      ov.addEventListener('keydown', e => {
        e.stopPropagation();
        if (e.key === 'Escape') done(null);
        if (e.key === 'Tab') { // the three controls, round and round
          const all = [...ov.querySelectorAll('input, button')], at = all.indexOf(document.activeElement);
          e.preventDefault(); all[(at + (e.shiftKey ? -1 : 1) + all.length) % all.length].focus();
        }
      });
      document.body.appendChild(ov);
      yes.focus();
    });
  }
  async function uninstall(name) {
    closeAllMenus();
    const d = Hunt.sourceData.containers, vols = (d?.volumes || []).filter(v => v.project === name);
    const size = vols.reduce((n, v) => n + Math.max(0, v.size), 0);
    const mb = size >= 1e9 ? `${(size / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(size / 1e6))} MB`;
    const app = d?.stacks?.find(s => s.name === name)?.app || data?.installed.find(i => i.name === name);
    const yes = await askUninstall({ name, data: app?.data }, vols.length ? `${vols.length === 1 ? 'One volume' : `${vols.length} volumes`}, ${mb}.` : 'Everything it saved, and its settings folder.');
    if (yes) await remove(name, yes.data, true, app?.data === false);
  }
  // `asked`: the dialog above already did
  async function remove(name, wipe, asked, bare, kept) {
    if (!asked && !await confirmDialog(`Delete the data of ${name}?`, 'Its volumes and its settings folder are deleted for good.', 'Delete')) return;
    showToast(`Removing ${name}…`, 'info', 'stack');
    const r = await sourceAction('containers', 'appUninstall', { name, data: !!wipe, kept });
    if (!r) return;
    showToast(bare ? `Uninstalled ${name}` : wipe ? `Removed ${name} and its data` : `Uninstalled ${name}. Its data is kept`, 'success', 'stack');
    if (shopOpen()) { const id = data.installed.find(i => i.name === name)?.id; await open(id); }
  }
  const shopOpen = () => !!document.querySelector('.gal-ov:not(.leave)');

  window.AppMarket = { open, uninstall };
})();
