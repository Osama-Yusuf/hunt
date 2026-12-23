// Clusters on this Mac: New cluster (in the shared gallery), the list you manage them from, and the job
// strip while one is being made, started, stopped or deleted. The work is in sources/k8s/clusters.rs.
// Nothing here polls: the list is read when it opens, a job is followed only while it runs.
(function () {
  const svg = (p, size = 15) => viewIcon(p, size, ' aria-hidden="true"');
  const I = {
    plus: svg('<path d="M12 5v14M5 12h14"/>'), stack: svg('<path d="M12 3l9 5-9 5-9-5z"/><path d="M3 12.5l9 5 9-5"/><path d="M3 17l9 5 9-5"/>'),
    play: svg('<polygon points="6 4 20 12 6 20 6 4"/>', 14), stop: svg('<rect x="5" y="5" width="14" height="14" rx="1"/>', 14), open: svg('<path d="M5 12h14M13 6l6 6-6 6"/>', 14),
    trash: svg('<path d="M3 6h18M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6M10 11v6M14 11v6M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"/>', 14),
    image: svg('<path d="M12 3v12M7 10l5 5 5-5M5 21h14"/>', 14), link: svg('<path d="M10 14a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-1 1M14 10a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l1-1"/>', 14),
    copy: svg('<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>', 13), term: svg('<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>', 13),
    ok: svg('<path d="M5 12.5l4.5 4.5L19 7.5"/>', 13), warn: svg('<path d="M12 7v6M12 17v.01"/>', 13), refresh: svg('<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><polyline points="21 3 21 8 16 8"/>', 14),
  };
  // Kubernetes and k3s: Simple Icons, CC0
  const brand = d => `<svg viewBox="0 0 24 24" fill="currentColor"><path d="${d}"/></svg>`;
  const line = p => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${p}</svg>`;
  const KUBE = brand('M10.204 14.35l.007.01-.999 2.413a5.171 5.171 0 0 1-2.075-2.597l2.578-.437.004.005a.44.44 0 0 1 .484.606zm-.833-2.129a.44.44 0 0 0 .173-.756l.002-.011L7.585 9.7a5.143 5.143 0 0 0-.73 3.255l2.514-.725.002-.009zm1.145-1.98a.44.44 0 0 0 .699-.337l.01-.005.15-2.62a5.144 5.144 0 0 0-3.01 1.442l2.147 1.523.004-.002zm.76 2.75l.723.349.722-.347.18-.78-.5-.623h-.804l-.5.623.179.779zm1.5-3.095a.44.44 0 0 0 .7.336l.008.003 2.134-1.513a5.188 5.188 0 0 0-2.992-1.442l.148 2.615.002.001zm10.876 5.97l-5.773 7.181a1.6 1.6 0 0 1-1.248.594l-9.261.003a1.6 1.6 0 0 1-1.247-.596l-5.776-7.18a1.583 1.583 0 0 1-.307-1.34L2.1 5.573c.108-.47.425-.864.863-1.073L11.305.513a1.606 1.606 0 0 1 1.385 0l8.345 3.985c.438.209.755.604.863 1.073l2.062 8.955c.108.47-.005.963-.308 1.34zm-3.289-2.057c-.042-.01-.103-.026-.145-.034-.174-.033-.315-.025-.479-.038-.35-.037-.638-.067-.895-.148-.105-.04-.18-.165-.216-.216l-.201-.059a6.45 6.45 0 0 0-.105-2.332 6.465 6.465 0 0 0-.936-2.163c.052-.047.15-.133.177-.159.008-.09.001-.183.094-.282.197-.185.444-.338.743-.522.142-.084.273-.137.415-.242.032-.024.076-.062.11-.089.24-.191.295-.52.123-.736-.172-.216-.506-.236-.745-.045-.034.027-.08.062-.111.088-.134.116-.217.23-.33.35-.246.25-.45.458-.673.609-.097.056-.239.037-.303.033l-.19.135a6.545 6.545 0 0 0-4.146-2.003l-.012-.223c-.065-.062-.143-.115-.163-.25-.022-.268.015-.557.057-.905.023-.163.061-.298.068-.475.001-.04-.001-.099-.001-.142 0-.306-.224-.555-.5-.555-.275 0-.499.249-.499.555l.001.014c0 .041-.002.092 0 .128.006.177.044.312.067.475.042.348.078.637.056.906a.545.545 0 0 1-.162.258l-.012.211a6.424 6.424 0 0 0-4.166 2.003 8.373 8.373 0 0 1-.18-.128c-.09.012-.18.04-.297-.029-.223-.15-.427-.358-.673-.608-.113-.12-.195-.234-.329-.349-.03-.026-.077-.062-.111-.088a.594.594 0 0 0-.348-.132.481.481 0 0 0-.398.176c-.172.216-.117.546.123.737l.007.005.104.083c.142.105.272.159.414.242.299.185.546.338.743.522.076.082.09.226.1.288l.16.143a6.462 6.462 0 0 0-1.02 4.506l-.208.06c-.055.072-.133.184-.215.217-.257.081-.546.11-.895.147-.164.014-.305.006-.48.039-.037.007-.09.02-.133.03l-.004.002-.007.002c-.295.071-.484.342-.423.608.061.267.349.429.645.365l.007-.001.01-.003.129-.029c.17-.046.294-.113.448-.172.33-.118.604-.217.87-.256.112-.009.23.069.288.101l.217-.037a6.5 6.5 0 0 0 2.88 3.596l-.09.218c.033.084.069.199.044.282-.097.252-.263.517-.452.813-.091.136-.185.242-.268.399-.02.037-.045.095-.064.134-.128.275-.034.591.213.71.248.12.556-.007.69-.282v-.002c.02-.039.046-.09.062-.127.07-.162.094-.301.144-.458.132-.332.205-.68.387-.897.05-.06.13-.082.215-.105l.113-.205a6.453 6.453 0 0 0 4.609.012l.106.192c.086.028.18.042.256.155.136.232.229.507.342.84.05.156.074.295.145.457.016.037.043.09.062.129.133.276.442.402.69.282.247-.118.341-.435.213-.71-.02-.039-.045-.096-.065-.134-.083-.156-.177-.261-.268-.398-.19-.296-.346-.541-.443-.793-.04-.13.007-.21.038-.294-.018-.022-.059-.144-.083-.202a6.499 6.499 0 0 0 2.88-3.622c.064.01.176.03.213.038.075-.05.144-.114.28-.104.266.039.54.138.87.256.154.06.277.128.448.173.036.01.088.019.13.028l.009.003.007.001c.297.064.584-.098.645-.365.06-.266-.128-.537-.423-.608zM16.4 9.701l-1.95 1.746v.005a.44.44 0 0 0 .173.757l.003.01 2.526.728a5.199 5.199 0 0 0-.108-1.674A5.208 5.208 0 0 0 16.4 9.7zm-4.013 5.325a.437.437 0 0 0-.404-.232.44.44 0 0 0-.372.233h-.002l-1.268 2.292a5.164 5.164 0 0 0 3.326.003l-1.27-2.296h-.01zm1.888-1.293a.44.44 0 0 0-.27.036.44.44 0 0 0-.214.572l-.003.004 1.01 2.438a5.15 5.15 0 0 0 2.081-2.615l-2.6-.44-.004.005z');
  const TOOLS = {
    kind: { name: 'kind', blurb: 'Standard Kubernetes in a container. The one most projects test with.', category: 'docker', icon: KUBE, tint: '#326ce5', tags: ['Standard Kubernetes', 'Any version', 'Several nodes'] },
    k3d: { name: 'k3d', blurb: 'Lightweight k3s in containers. Light on memory, with ingress and metrics built in.', category: 'docker', icon: brand('M21.46 2.172H2.54A2.548 2.548 0 0 0 0 4.712v14.575a2.548 2.548 0 0 0 2.54 2.54h18.92a2.548 2.548 0 0 0 2.54-2.54V4.713a2.548 2.548 0 0 0-2.54-2.54ZM10.14 16.465 5.524 19.15a1.235 1.235 0 1 1-1.242-2.137L8.9 14.33a1.235 1.235 0 1 1 1.241 2.136zm1.817-4.088h-.006a1.235 1.235 0 0 1-1.23-1.24l.023-5.32a1.236 1.236 0 0 1 1.236-1.23h.005a1.235 1.235 0 0 1 1.23 1.241l-.023 5.32a1.236 1.236 0 0 1-1.235 1.23zm8.17 6.32a1.235 1.235 0 0 1-1.688.453l-4.624-2.67a1.235 1.235 0 1 1 1.235-2.14l4.624 2.67a1.235 1.235 0 0 1 .452 1.688z'), tint: '#ffc61c', tags: ['Light', 'Ingress', 'Metrics'] },
    minikube: { name: 'minikube', blurb: 'The classic for learning, with a large set of add-ons.', category: 'docker', icon: line('<path d="M12 2.8l8 4.6v9.2l-8 4.6-8-4.6V7.4z"/><path d="M8.5 15.5V9.6L12 12l3.5-2.4v5.9"/>'), tint: '#2aa5a0', tags: ['Learning', 'Add-ons'] },
    orbstack: { name: 'OrbStack Kubernetes', blurb: 'The cluster built into OrbStack. Nothing to install, one per Mac.', category: 'builtin', icon: line('<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="3.2"/>'), tint: '#8b8cf6', tags: ['Built in', 'One node'] },
  };
  const CATS = [{ id: 'docker', name: 'In Docker', blurb: 'Each cluster is a few containers. Make as many as you like, delete them without a trace.', icon: I.stack }, { id: 'builtin', name: 'Built in', blurb: 'Comes with the app that runs your containers.', icon: I.ok }];
  const label = t => t === 'orbstack' ? 'OrbStack' : TOOLS[t]?.name || t;
  const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;
  const ask = (action, body, onError) => sourceAction('k8s', action, body, onError);

  let data = null, job = null, page = false, loading = false, failed = '', logOpen = false, following = 0;
  const paint = () => HuntViews.containers.render();

  async function load() {
    loading = true;
    if (page) paint();
    const r = await ask('clusters', {}, e => { failed = e; });
    loading = false;
    if (r) { data = r; failed = ''; if (r.job?.state === 'running' && job?.state !== 'running') follow(r.job); }
    paint();
    return r;
  }

  // ── following a job: only while one runs ──
  const wait = ms => new Promise(ok => setTimeout(ok, ms));
  async function follow(j, on = paint) {
    const n = ++following;
    let lost = 0, end = j;
    job = j;
    on(j);
    while (end.state === 'running') {
      await wait(700);
      const r = await ask('clusterJob', {}, () => {});
      if (n !== following) return end;
      if (!r && ++lost < 15) continue;
      lost = 0;
      end = r?.job?.id === j.id ? r.job : { ...j, state: 'failed', lost: true, error: 'Hunt lost track of this', hint: 'Check the list of clusters for what is there.' };
      if (end.state === 'running') on(job = end);
    }
    // it ended: read what changed first, so the list never shows the state before it
    const [, d] = await Promise.all([ask('probe', {}, () => {}), ask('clusters', {}, () => {})]);
    if (d) data = d;
    if (n === following) on(job = end);
    return end;
  }

  const DOING = { create: 'Creating', start: 'Starting', stop: 'Stopping', delete: 'Deleting', link: 'Adding', load: 'Copying an image to' };
  const DONE = { start: 'is running', stop: 'is stopped', delete: 'is deleted', link: 'is in your kubeconfig', load: 'has the image' };
  const logHTML = j => `<details class="kc-log" data-kclog${logOpen ? ' open' : ''}><summary>Log</summary><pre>${esc((j.log || []).join('\n'))}</pre></details>`;
  function strip() {
    // the gallery shows its own run
    if (!job || job.inGallery || ['done', 'cancelled'].includes(job.state) && !job.left) return '';
    const run = job.state === 'running', step = job.steps[job.at];
    return `<section class="kc-job${run ? '' : ' bad'}" role="status"><div class="kc-job-row">${run ? '<i class="kc-spin"></i>' : `<i class="kc-bad">${I.warn}</i>`}
      <div class="kc-job-t"><b>${run ? `${DOING[job.op]} ${esc(job.name)}` : `${DOING[job.op]} ${esc(job.name)} didn't work`}</b><span>${esc(run ? [step, job.detail].filter(Boolean).join(' · ') : [job.hint, job.error, job.left].filter(Boolean).map(t => t.replace(/[^.!?]$/, '$&.')).join(' '))}</span></div>
      ${run ? job.op === 'delete' ? '' : `<button class="bulk-btn" data-kc="cancel"${job.stopping ? ' disabled' : ''}>${job.stopping ? 'Cancelling…' : 'Cancel'}</button>` : '<button class="bulk-btn" data-kc="dismiss">Dismiss</button>'}</div>${logHTML(job)}</section>`;
  }
  const cancel = id => ask('clusterCancel', { id }, () => {});

  async function act(op, c, extra = {}) {
    closeAllMenus();
    if (job?.state === 'running') return showToast(`Still ${DOING[job.op].toLowerCase()} ${job.name}`, 'info');
    const r = await ask(`cluster${op[0].toUpperCase()}${op.slice(1)}`, { tool: c.tool, name: c.name, ...extra });
    if (!r) return load();
    const j = await follow(r.job);
    if (j.state === 'done') showToast(`${j.name} ${DONE[op]}${j.kept ? `. ${c.context} stays in your kubeconfig: it may be another cluster's` : ''}`);
    if (j.state === 'cancelled') showToast(`Stopped. ${j.name} may be part way.`, 'info');
    if (j.state === 'done' && op !== 'load') HuntViews.containers.clusterChanged(c.context, op);
  }
  async function del(c) {
    closeAllMenus();
    const typed = await confirmDialog(`Delete the ${label(c.tool)} cluster ${c.name}?`, `Everything in it goes for good, volumes included, and ${c.context} leaves your kubeconfig. Other clusters stay as they are. Type ${c.name} to confirm.`, 'Delete', '', true);
    if (typed == null) return;
    if (typed !== c.name) return showToast(`That isn't ${c.name}, so nothing was deleted`, 'warn');
    act('delete', c, { confirm: typed });
  }
  async function image(c) {
    closeAllMenus();
    const first = Hunt.sourceData.containers?.images?.find(i => i.tags[0])?.tags[0] || 'my-app:latest';
    const name = await confirmDialog(`Copy a local image to ${c.name}`, 'Pods can then use it without a registry. Set imagePullPolicy: IfNotPresent. Its name and tag:', 'Copy', first, true);
    if (name) act('load', c, { image: name });
  }

  // ── the list ──
  const STATE = { running: ['Running', 'ok'], stopped: ['Stopped', 'muted'], partial: ['Partly up', 'warn'] };
  const shown = () => (data?.clusters || []).filter(c => c.tool !== 'orbstack' || c.state === 'running' || c.linked);
  const keyOf = c => `${c.tool}/${c.name}`;
  function rowHTML(c, i) {
    const busy = job?.state === 'running' && job.tool === c.tool && job.name === c.name, up = c.state === 'running', orb = c.tool === 'orbstack';
    const [text, tone] = busy ? [`${DOING[job.op].split(' ')[0]}…`, 'warn'] : STATE[c.state];
    const b = (k, icon, t, cls = '') => `<button class="${cls}" data-kc="${k}" data-c="${esc(keyOf(c))}">${icon}${t}</button>`;
    return `<tr><td class="col-name"><div class="kc-name"><span class="kc-ic" style="--t:${TOOLS[c.tool].tint}">${TOOLS[c.tool].icon}</span><div><b class="trunc" title="${esc(c.name)}">${esc(orb ? 'OrbStack' : c.name)}</b><span class="trunc k8s-sub">${esc([orb ? 'Built in' : label(c.tool), c.version].filter(Boolean).join(' · '))}</span></div></div></td>
      <td><span class="kpill kpill-${tone}">${text}</span></td><td class="num">${c.nodes}</td>
      <td>${c.linked ? `<span class="trunc mono" title="${esc(c.context)}">${esc(c.context)}</span>${data.current === c.context ? ' <span class="chip" title="What kubectl uses in your terminals">default</span>' : ''}` : orb || !up ? '<span class="k8s-sub">Not in kubeconfig</span>' : `<button class="link-btn kc-link" data-kc="link" data-c="${esc(keyOf(c))}">${I.link}Add to kubeconfig</button>`}</td>
      <td class="mono col-user">${c.createdAt ? timeAgo(c.createdAt) : '—'}</td>
      <td class="actions-cell"><div class="kc-acts">${busy ? '' : up ? c.linked ? b('open', I.open, 'Open', 'bulk-btn') : '' : b('start', I.play, 'Start', 'bulk-btn')}${HuntRow.rowMenu(`kc-${i}`, [
        up && c.linked && b('open', I.open, 'Open'), c.state !== 'stopped' && b('stop', I.stop, 'Stop'), !up && b('start', I.play, 'Start'),
        up && !orb && b('load', I.image, 'Copy a local image to it…'),
        c.linked && `<button onclick="copyText(this.dataset.v, 'kubectl command')" data-v="${esc(`kubectl --context ${HuntRow.shq(c.context)} get pods -A`)}">${I.copy}Copy kubectl command</button>`,
        !c.linked && up && !orb && b('link', I.link, 'Add to kubeconfig'),
        !orb && `<div class="actions-divider"></div>${b('delete', I.trash, 'Delete…', 'danger')}`,
      ])}</div></td></tr>`;
  }
  function pageHTML() {
    const e = data?.engine, list = shown();
    const body = !data ? failed ? emptyHero({ title: "Couldn't list your clusters", text: failed, tone: 'yellow' }) : skeleton()
      : !e ? emptyHero({ title: "Docker isn't running", text: 'Clusters on this Mac run in Docker. Start it, then refresh.', tone: 'yellow', hints: [['OrbStack', 'open -a OrbStack'], ['Docker Desktop', 'open -a Docker']] })
      : list.length ? `<div class="scroll"><table class="img-table k8s-table kc-table"><thead><tr><th>Name</th><th>Status</th><th class="num">Nodes</th><th>Context</th><th class="col-user">Created</th><th></th></tr></thead><tbody>${list.map(rowHTML).join('')}</tbody></table></div>`
      : hero();
    return `<div class="subbar k8s-bar"><button class="bulk-btn" data-kc="back" title="Back (Esc)">← Back</button><span class="k8s-title">Clusters on this Mac</span>
      <span class="k8s-right">${e ? `<span class="subbar-count">${esc(e.name)} · ${plural(e.cpus, 'CPU')} · ${(e.memory / 2 ** 30).toFixed(0)} GB</span>` : ''}
      <button class="icon-btn k8s-refresh${loading ? ' spinning' : ''}" data-kc="refresh" title="Refresh" aria-label="Refresh">${I.refresh}</button><button class="btn-primary kc-new" data-kc="new">${I.plus}New cluster</button></span></div>
      ${strip()}<div class="k8s-body">${body}</div>`;
  }
  const hero = () => emptyHero({ icon: KUBE.replace('0 0 24 24', '-6 -6 36 36'), title: 'Run Kubernetes on this Mac', text: 'Hunt makes a cluster out of containers and opens it here. No setup, and you can delete it any time.', act: ['New cluster', 'HuntClusters.create()'] });

  // ── New cluster ──
  // Installed first, then what needs nothing installed, then the common one
  function recommend(d) {
    const t = d.tools;
    return t.kind ? ['kind', 'It is installed, and it is what most projects test with.'] : t.k3d ? ['k3d', 'It is installed and light on memory.'] : t.orbstack && !d.clusters?.some(c => c.tool === 'orbstack' && c.state === 'running') ? ['orbstack', 'You already have it, so there is nothing to install.']
      : t.minikube ? ['minikube', 'It is installed.'] : ['kind', 'It is small, and what most projects test with.'];
  }
  async function create(pick) {
    closeAllMenus();
    if (job?.state === 'running') return showToast(`Still ${DOING[job.op].toLowerCase()} ${job.name}`, 'info');
    const d = await load();
    if (!d) return showToast(failed, 'warn');
    if (d.job?.state === 'running') return showToast(`Still ${DOING[d.job.op].toLowerCase()} ${d.job.name}`, 'info');
    const [best, why] = recommend(d);
    const items = Object.entries(TOOLS).filter(([id]) => id !== 'orbstack' || d.tools.orbstack).map(([id, t]) => ({ id, ...t, badge: id === best ? 'Recommended' : d.tools[id] ? '' : 'Not installed' }));
    const shop = HuntGallery.open({ title: 'New cluster', items, categories: CATS, featured: [best, ...items.map(i => i.id).filter(i => i !== best && i !== 'minikube')].slice(0, 3), verb: 'Choose', pick: typeof pick === 'string' ? pick : best, onPick: item => sheet(item, d, item.id === best ? why : '', () => shop) });
  }
  const freeName = (d, base = 'dev') => { const used = new Set(d.clusters.map(c => c.name)); let n = 1, x = base; while (used.has(x)) x = `${base}-${++n}`; return x; };

  function sheet(item, d, why, shop) {
    const tool = item.id, orb = tool === 'orbstack', file = tool === 'kind' || tool === 'k3d';
    const portHint = tool === 'k3d' ? 'Port 80 is the ingress. A NodePort service uses 30000 to 32767.' : 'A NodePort service uses 30000 to 32767.';
    const html = `${why ? `<p class="kc-why">${I.ok}<span><b>Recommended.</b> ${esc(why)}</span></p>` : ''}
      <div class="kc-checks" aria-live="polite"><p class="kc-ready"><i class="kc-spin"></i>Checking Docker, memory and disk</p></div>
      ${orb ? '' : `<div class="gal-fields"><label class="gal-field">Name<input name="name" value="${esc(freeName(d))}" maxlength="32" autocomplete="off" spellcheck="false" required></label>
        <label class="gal-field">Kubernetes version<input name="version" list="kcVersions" placeholder="${esc(item.name)}'s default" autocomplete="off" spellcheck="false"><datalist id="kcVersions">${d.versions[tool].map(v => `<option value="${v}">`).join('')}</datalist></label></div>
      <details class="kc-more"><summary>Nodes, ports${tool === 'k3d' ? ', ingress and your own config' : file ? ' and your own config' : ' and metrics'}</summary><div class="kc-more-in">
        <fieldset class="kc-fs"><div class="gal-fields"><label class="gal-field">Control planes<select name="servers"><option value="1">1</option><option value="3">3, to try high availability</option></select></label>
          <label class="gal-field">Workers<select name="workers">${[...Array(10).keys()].map(n => `<option value="${n}">${n || '0, the control plane runs your pods'}</option>`).join('')}</select></label></div>
        ${tool === 'k3d' ? '<label class="kc-check"><input type="checkbox" name="ingress"><span><b>Ingress</b><small>Traefik, reachable at localhost:8080 and localhost:8443</small></span></label>' : tool === 'minikube' ? '<label class="kc-check"><input type="checkbox" name="metrics" checked><span><b>Metrics</b><small>So kubectl top works</small></span></label>' : ''}
        <div class="gal-sec"><h4>Ports from this Mac into the cluster</h4><div class="kc-ports"></div><button type="button" class="linkish" data-kf="port">Add a port</button><small class="kc-hint">${portHint}</small></div></fieldset>
        ${file ? '<div class="kc-own"><button type="button" class="linkish" data-kf="edit">Edit the config by hand</button><label class="linkish kc-file">Load a file<input type="file" accept=".yaml,.yml,.json,text/yaml"></label></div>' : ''}</div></details>`}
      <label class="kc-check"><input type="checkbox" name="default"><span><b>Use it in my terminals too</b><small>${d.current ? `kubectl there stays on ${esc(d.current)} unless you tick this.` : 'You have no default context yet, so kubectl starts using this one.'} Hunt opens it either way.</small></span></label>
      <section class="gal-sec kc-runs"><h4>What runs</h4><pre class="gal-code kc-cmd"></pre><pre class="gal-code kc-yaml" hidden></pre><textarea class="gal-code kc-edit" name="config" spellcheck="false" aria-label="${esc(item.name)} config" hidden></textarea><small class="kc-hint kc-after"></small></section>`;
    return { html, note: orb ? 'It takes about a minute.' : 'It takes a few minutes the first time, while Kubernetes downloads.', primary: { label: orb ? 'Turn on Kubernetes' : 'Create cluster', run: (form, progress, signal) => run(form, progress, signal, shop) }, mount: (form, ui) => mount(form, ui, tool, d) };
  }

  const read = form => ({
    tool: form.dataset.tool, name: form.name_?.value ?? '', version: form.version?.value ?? '', servers: +(form.servers?.value || 1), workers: +(form.workers?.value || 0),
    ingress: !!form.ingress?.checked, metrics: !!form.metrics?.checked, default: form.default.checked,
    ports: [...form.querySelectorAll('.kc-port')].map(r => [...r.querySelectorAll('input')].map(i => i.value.trim())).filter(([a, b]) => a || b).map(([host, node]) => ({ host: Math.floor(+host) || 0, node: Math.floor(+node) || 0 })),
    config: form.config && !form.config.hidden ? form.config.value : null,
  });
  const portRow = (host = '', node = '') => `<div class="kc-port"><label class="gal-field"><span class="gal-sr">Port on this Mac</span><input inputmode="numeric" placeholder="This Mac, 8080" value="${host}"></label><span aria-hidden="true">→</span><label class="gal-field"><span class="gal-sr">Port in the cluster</span><input inputmode="numeric" placeholder="Cluster, 30080" value="${node}"></label><button type="button" class="gal-x" data-kf="unport" aria-label="Remove this port">${svg('<path d="M6 6l12 12M18 6L6 18"/>', 13)}</button></div>`;

  function mount(form, ui, tool, d) {
    form.dataset.tool = tool;
    form.name_ = form.elements.name; // form.name is the form's own
    const $1 = s => form.querySelector(s), ports = $1('.kc-ports'), edit = $1('.kc-edit');
    let timer = 0, n = 0, gone = false;
    ui.ready('Checking…');
    async function check() {
      const at = ++n, r = await ask('clusterPlan', read(form), e => { if (at === n && !gone) { ui.ready(e); $1('.kc-checks').innerHTML = ''; } });
      if (!r || at !== n || gone) return;
      const bad = r.checks.filter(c => c.level === 'bad'), warn = r.checks.filter(c => c.level === 'warn'), good = r.checks.filter(c => c.level === 'ok');
      $1('.kc-checks').html = [...bad, ...warn].map(c => `<div class="kc-c ${c.level}"><i>${I.warn}</i><div><b>${esc(c.text)}</b>${c.fix ? `<span>${esc(c.fix)}</span>` : ''}${['kind', 'k3d', 'minikube', 'kubectl'].includes(c.id) ? install(c.id, d.brew) : ''}</div></div>`).join('')
        + (good.length && !bad.length ? `<p class="kc-ready">${I.ok}<span>${esc(good.filter(c => ['docker', 'memory', 'disk'].includes(c.id)).map(c => c.text).join(' · '))}</span></p>` : '');
      form.name_?.setAttribute('aria-invalid', bad.some(c => c.id === 'name'));
      if (r.command) {
        $1('.kc-cmd').textContent = r.command;
        $1('.kc-yaml').textContent = r.config || '';
        $1('.kc-yaml').hidden = !r.config || !edit.hidden;
        $1('.kc-after').textContent = tool === 'orbstack' ? 'OrbStack adds its own context to your kubeconfig. Hunt saves a backup first and puts your default context back.'
          : `${r.config ? 'cluster.yaml is the config above. ' : ''}Once it answers, Hunt adds ${r.context} to ${tildify(r.kubeconfig || '~/.kube/config')}, after a backup. Nothing else in that file changes.`;
      }
      ui.ready(bad[0]?.text || '');
    }
    const soon = () => { n++; clearTimeout(timer); ui.ready('Checking…'); timer = setTimeout(check, 350); };
    const own = on => { edit.hidden = !on; $1('.kc-yaml').hidden = on; $1('.kc-fs').disabled = on; form.version.disabled = on; $1('[data-kf="edit"]').textContent = on ? 'Go back to the form' : 'Edit the config by hand'; };
    form.addEventListener('input', soon);
    form.addEventListener('change', e => {
      if (e.target.name === 'ingress') { // the rows are what's mapped: the box only fills them in
        ports.querySelectorAll('[data-ing]').forEach(r => r.remove());
        if (e.target.checked) { ports.insertAdjacentHTML('beforeend', portRow(8080, 80) + portRow(8443, 443)); [...ports.children].slice(-2).forEach(r => { r.dataset.ing = 1; }); }
        soon();
      }
      if (e.target.type === 'file' && e.target.files[0]) {
        const f = e.target.files[0];
        if (f.size > 65536) return showToast('That file is over 64 KB', 'warn');
        f.text().then(t => { edit.value = t; own(true); soon(); edit.scrollIntoView({ block: 'center' }); }, () => showToast("Couldn't read that file", 'warn'));
        e.target.value = '';
      }
    });
    form.addEventListener('click', e => {
      const k = e.target.closest('[data-kf]')?.dataset.kf, t = e.target.closest('[data-install]');
      if (k === 'port') { ports.insertAdjacentHTML('beforeend', portRow()); ports.lastElementChild.querySelector('input').focus(); }
      if (k === 'unport') { e.target.closest('.kc-port').remove(); $1('[data-kf="port"]').focus(); soon(); }
      if (k === 'edit') { const on = edit.hidden; if (on) edit.value = $1('.kc-yaml').textContent; own(on); if (on) { edit.focus(); edit.scrollIntoView({ block: 'center' }); } soon(); }
      if (k === 'again') soon();
      if (t) t.dataset.do === 'copy' ? copyText(`brew install ${t.dataset.install}`, 'Command')
        : fetch('/api/sources/k8s/open-in-terminal', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ install: t.dataset.install }) })
          .then(r => showToast(r.ok ? `Installing ${t.dataset.install} in Terminal` : 'Could not open Terminal', r.ok ? 'success' : 'warn'), () => showToast('Could not open Terminal', 'warn'));
    });
    const focus = () => { if ($1('.kc-c.bad')) soon(); }; // back from Terminal or the Docker app: look again
    window.addEventListener('focus', focus);
    check();
    form.name_?.select();
    return () => { gone = true; clearTimeout(timer); window.removeEventListener('focus', focus); };
  }
  const install = (t, brew) => `<div class="ans-cmd"><code>brew install ${t}</code><div class="ans-cmd-acts"><button type="button" class="aw-copy" data-install="${t}" data-do="copy" title="Copy" aria-label="Copy">${I.copy}</button>${brew ? `<button type="button" class="aw-copy" data-install="${t}" data-do="run" title="Run in Terminal" aria-label="Run in Terminal">${I.term}</button>` : ''}</div></div>
    <span>${brew ? '' : 'It needs Homebrew first, from brew.sh. '}<button type="button" class="linkish" data-kf="again">Check again</button></span>`;

  // the gallery draws the steps; the live line and the log go under them
  async function run(form, progress, signal, shop) {
    const box = form.closest('.gal-d').querySelector('.gal-run');
    box.querySelector('.kc-live')?.remove();
    box.insertAdjacentHTML('beforeend', '<div class="kc-live"><p></p><details class="kc-log"><summary>Log</summary><pre></pre></details></div>');
    const [live, pre] = [box.querySelector('.kc-live p'), box.querySelector('.kc-live pre')];
    let error = '', stopping = false;
    const first = await ask('clusterCreate', read(form), e => { error = e; });
    if (!first) throw new Error(error);
    const stop = () => { stopping = true; cancel(first.id); live.textContent = 'Stopping, then removing what was made'; };
    if (signal.aborted) stop(); else signal.addEventListener('abort', stop, { once: true });
    const j = await follow(first, v => {
      v.inGallery = form.isConnected; // closed while it cleans up: the strip takes over
      if (!v.inGallery) paint();
      if (v.state !== 'running') return;
      if (!stopping) { progress(v.steps[v.at], v.at / v.steps.length); live.textContent = v.detail || ''; }
      const end = pre.scrollTop + pre.clientHeight > pre.scrollHeight - 30;
      pre.textContent = v.log.join('\n');
      if (end) pre.scrollTop = pre.scrollHeight;
    });
    signal.removeEventListener('abort', stop);
    job = null; // the gallery says how it went
    paint();
    if (j.lost) throw new Error(`${j.error}. ${j.hint}`);
    if (j.left) throw new Error(`${j.error || 'Cancelled'}\n\nSome of it is still there: ${j.left}\nDelete ${j.name} from the list of clusters.`);
    if (j.state === 'cancelled') throw signal.reason;
    if (j.state !== 'done') throw new Error([j.hint, j.error, `Hunt removed what it had made.\n\n${j.log.slice(-15).join('\n')}`].filter(Boolean).join('\n\n'));
    HuntViews.containers.openContext(j.context);
    shop()?.close();
    return { title: `${j.name} is ready` };
  }

  // ── wiring ──
  const view = document.getElementById('containersView');
  function open() { page = true; window.HuntSelection?.clear?.(); load(); }
  function close() { page = false; paint(); }
  document.addEventListener('click', e => {
    const b = e.target.closest?.('[data-kc]');
    if (!b) return;
    const k = b.dataset.kc, c = shown().find(x => keyOf(x) === b.dataset.c);
    if (k === 'back') close();
    else if (k === 'new') create();
    else if (k === 'refresh') load();
    else if (k === 'cancel') { cancel(job.id); job.stopping = true; paint(); }
    else if (k === 'dismiss') { job = null; paint(); }
    else if (!c) load();
    else if (k === 'open') { closeAllMenus(); HuntViews.containers.openContext(c.context); }
    else if (k === 'delete') del(c);
    else if (k === 'load') image(c);
    else act(k, c);
  });
  view.addEventListener('toggle', e => { if (e.target.matches?.('[data-kclog]')) logOpen = e.target.open; }, true);
  document.addEventListener('keydown', e => {
    if (e.key !== 'Escape' || !page || Hunt.tab !== 'containers' || window.HuntSelection?.blocked?.()) return;
    e.preventDefault(); e.stopImmediatePropagation();
    if (document.querySelector('#floatingMenu.open')) closeAllMenus(); else close();
  });

  window.HuntClusters = {
    open, create, load, strip, hero,
    // the stopped cluster behind a context, unless it is on its way up
    down: ctx => (job?.state === 'running' && job.context === ctx) ? undefined : (data?.clusters || []).find(c => c.context === ctx && c.linked && c.state === 'stopped'),
    page: () => page && pageHTML(), leave() { page = false; }, 
    start(ctx) { const c = this.down(ctx); if (c) act('start', c); }, recommend, freeName, icons: I,
  };
})();
