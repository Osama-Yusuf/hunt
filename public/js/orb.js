// Ask Hunt: the moon in the header, and the panel under it. A question goes to /api/orb/ask,
// which streams back what Hunt already knows, exactly what it sent, then the answer.
// The answer is untrusted text: it's escaped, never linked, and can only point at facts by id.
// Buttons are drawn here from the facts themselves and go through Hunt's own confirmations.
const HuntOrb = (() => {
  const svg = (d, s = 14) => viewIcon(d, s);
  const ICON = {
    close: svg('<path d="M6 6l12 12M18 6 6 18"/>'), fresh: svg('<path d="M12 5v14M5 12h14"/>'), 
    send: svg('<path d="M12 19V5M6 11l6-6 6 6"/>', 15), stop: '<svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor"><rect x="4" y="4" width="16" height="16" rx="3"/></svg>',
    dig: '<svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor"><path d="M12 1.5c.9 6.4 3.2 8.7 9.6 9.6v1.8c-6.4.9-8.7 3.2-9.6 9.6h0c-.9-6.4-3.2-8.7-9.6-9.6v-1.8c6.4-.9 8.7-3.2 9.6-9.6Z"/></svg>',
    check: svg('<path d="m5 12.5 4.5 4.5L19 7.5"/>', 12),
  };
  const AREAS = { mac: 'This Mac', ports: 'Dev servers', agents: 'Coding agents', containers: 'Containers', machines: 'Machines', jobs: 'Jobs', storage: 'Storage' };
  const INSTALL = [['Claude Code', 'npm install -g @anthropic-ai/claude-code'], ['Codex', 'npm install -g @openai/codex'], ['OpenCode', 'brew install opencode']];
  const moon = '<span class="moon" aria-hidden="true"><i></i></span>';

  // ── pure: tested on their own ──────────────────────────────────────
  /** Questions worth asking right now, from what Home, Machines and Jobs flagged */
  function suggest({ home, machines, jobs } = {}) {
    const out = [], add = (q, why, sev = '') => { if (out.length < (sev ? 3 : 4) && !out.some(x => x.q === q)) out.push({ q, why, sev }); };
    const items = home?.items || [], of = t => items.filter(i => i.type === t);
    const name = s => `${s.name}${s.ports?.length ? ` :${s.ports[0]}` : ''}`;
    for (const i of of('cpu').slice(0, 1)) add(`Why is ${name(i.subject)} so busy?`, `${(i.value / 100).toFixed(1)} cores`, 'critical');
    for (const i of of('mem').slice(0, 1)) add(`Is ${name(i.subject)} leaking memory?`, `${(i.value / 1024).toFixed(1)} GB`, 'critical');
    for (const m of (machines?.machines || [])) {
      if (m.status === 'offline') add(`What was ${m.name} doing before it went offline?`, 'offline', 'warning');
      else if (m.items?.some(i => i.severity === 'critical')) add(`What's wrong with ${m.name}?`, 'needs a look', 'critical');
    }
    for (const i of of('crash').slice(0, 1)) add(`What's wrong with ${i.subject.name}?`, `${i.value} restarts`, 'critical');
    if (of('needs-you').length) add('Which agents are waiting for me?', `${of('needs-you').length} waiting`, 'warning');
    const failed = (jobs?.jobs || []).filter(j => j.lastExit > 0 && !j.pid).length;
    if (failed) add('Which scheduled jobs failed?', `${failed} failed`, 'warning');
    if (of('forgotten').length) add('What can I safely stop?', 'left behind');
    add('Why is my Mac slow?', ''); add("What's using the most memory?", ''); add('What is filling my disk?', ''); add('How are my agents doing?', '');
    return out;
  }

  // [f1, f2] and [f1][f2] mean the same
  const apart = text => (text || '').replace(/\[((?:f\d+[,;\s]*)+)\]/g, (_, l) => l.match(/f\d+/g).map(x => `[${x}]`).join(''));

  /** The facts an answer rests on: cited ones in order, then any it wants opened or acted on */
  function evidence(t) {
    const ids = [...apart(t.text).matchAll(/\[(f\d+)\]/g)].map(m => m[1]).concat((t.acts || []).map(a => a.fact));
    const facts = [...new Set(ids)].map(id => t.facts?.find(f => f.id === id)).filter(Boolean);
    return facts.map(f => ({ ...f, acts: (f.acts || []).filter(a => t.acts?.some(x => x.fact === f.id && x.do === a.do)) }));
  }

  /** The first line is the headline. One too long for that gives its first sentence, or none */
  function headline(text) {
    const [first = '', ...rest] = (text || '').trim().split('\n');
    if (/^\s*[-*•]\s/.test(first)) return ['', text];
    let lead = first;
    if (first.length > 170) {
      lead = first.match(/^.{20,170}?[.!?](?:\s*\[f[\d,;\sf]+\])*(?=\s|$)/)?.[0] || '';
      if (!lead || lead.split('**').length % 2 === 0 || lead.split('`').length % 2 === 0) return ['', text];
    }
    return [lead, [first.slice(lead.length).trim(), ...rest].join('\n').trim()];
  }

  const UNITS = ['mem', 'cpu', 'net', 'size'];
  /** How the evidence is drawn: shares of a whole as moons, amounts of one kind as planets on one
      scale, the past as a line. Two drawings at most, the ones the answer names first; what's
      left are rows, and all but the first of them wait under Details unless there's something to do */
  function charts(facts) {
    const one = f => f.bars?.length === 1 && !f.bars[0].name ? f.bars[0] : null; // a named one is a machine's meter
    const past = f => f.trend?.points?.length > 1;
    const able = facts.filter(f => f.acts?.length);
    // buttons sit together under the drawing, unless their names wouldn't tell them apart: then each gets its row
    const distinct = able.every(f => f.name.length <= 28) && new Set(able.map(f => f.name)).size === able.length;
    const free = facts.filter(f => distinct || !f.acts?.length);
    const at = b => Math.min(...b.rows.map(f => facts.indexOf(f)));
    const moons = free.filter(f => !past(f) && one(f)?.unit === 'share').slice(0, 4);
    const planets = UNITS.map(unit => {
      const rows = free.filter(f => !past(f) && one(f)?.unit === unit).sort((a, b) => one(b).value - one(a).value).slice(0, 4);
      return { as: 'planets', unit, rows, max: one(rows[0] || {})?.value };
    }).filter(g => g.rows.length > 1); // a lone amount has nothing to be bigger than
    const lines = free.filter(past).slice(0, 2);
    const alone = !planets.length && !lines.length;
    const art = [...(moons.length > 1 || (moons.length && alone) ? [{ as: 'moons', rows: moons }] : []), ...planets, ...lines.map(f => ({ as: 'line', rows: [f] }))]
      .sort((a, b) => at(a) - at(b)).slice(0, 2);
    const drawn = art.flatMap(b => b.rows), told = new Set(drawn.map(f => f.name));
    const rest = facts.filter(f => !drawn.includes(f));
    let room = art.length ? 1 : 2;
    const rows = rest.filter(f => (f.acts?.length && !distinct) || f.sev || (!told.has(f.name) && room-- > 0));
    return { art, rows, extra: rest.filter(f => !rows.includes(f)), able: distinct ? able : [] };
  }

  /** The outline of a moon with this share of its face lit: half a circle, plus or minus half an ellipse */
  function phase(share, r = 46) {
    const f = Math.max(0, Math.min(1, share)), rx = Math.abs(1 - 2 * f) * r;
    return `M0 ${-r}A${r} ${r} 0 0 1 0 ${r}A${rx.toFixed(2)} ${r} 0 0 ${f < .5 ? 0 : 1} 0 ${-r}Z`;
  }

  /** Bold, code and bullets. The [f3] marks choose the rows under the answer and are never shown. Everything else stays text */
  function answerHTML(text) {
    const inline = s => esc(s).replace(/`([^`]+)`/g, '<code>$1</code>').replace(/\*\*([^*]+)\*\*/g, '<b>$1</b>').replace(/\*\*/g, '');
    let html = '', list = false;
    for (const line of apart(text).replace(/\s*\[f\d+\]/g, '').replace(/\s*\[(f[\d,;\sf]*)?$/, '').split('\n')) {
      const li = line.match(/^\s*[-*•]\s+(.*)/);
      if (!!li !== list) { html += list ? '</ul>' : '<ul>'; list = !!li; }
      if (li) html += `<li>${inline(li[1])}</li>`; else if (line.trim()) html += `<p${/^Not known:/i.test(line.trim()) ? ' class="orb-unknown"' : ''}>${inline(line)}</p>`;
    }
    return html + (list ? '</ul>' : '');
  }

  // ── state ──────────────────────────────────────────────────────────
  let dials = []; // the ones on the start screen, which has no turn
  let panel, thread, input, turns = [], agent, checked = false, review = null, ready = false, returnTo;
  const btn = () => $('orbBtn');
  const asking = () => turns.find(t => t.status === 'asking');
  const isOpen = () => !!panel && !panel.hidden;

  /** The moon shows the real state: thinking, an answer waiting, something flagged, or calm */
  function paintMoon() {
    const alerts = [...document.querySelectorAll('#tabs [data-alert]')].filter(b => !b.hidden).map(b => b.dataset.alert);
    const alert = alerts.includes('critical') ? 'critical' : alerts.includes('needs-you') ? 'needs-you' : '';
    const state = asking() ? 'thinking' : ready ? 'ready' : alert || 'calm';
    const said = { thinking: 'thinking', ready: 'answer ready', critical: 'something is wrong', 'needs-you': 'something needs you' }[state];
    for (const el of [btn(), panel]) if (el) el.dataset.moon = state;
    btn().setAttribute('aria-label', `Ask Hunt${said ? `, ${said}` : ''}`);
  }

  function build() {
    panel = document.createElement('section');
    panel.id = 'orbPanel';
    panel.className = 'orb-panel';
    panel.hidden = true;
    panel.setAttribute('role', 'dialog');
    panel.setAttribute('aria-label', 'Ask Hunt');
    panel.innerHTML = `
      <header class="orb-head">${moon}<div><b>Ask Hunt</b><span id="orbWho"></span></div>
        <button class="btn-icon" data-do="fresh" title="New question">${ICON.fresh}</button><button class="btn-icon" data-do="close" title="Close (Esc)">${ICON.close}</button></header>
      <div class="orb-thread" tabindex="-1"></div><div class="orb-gate" hidden></div>
      <div class="orb-foot">
        <div class="orb-review" hidden></div>
        <form class="aw-bar"><textarea rows="1" maxlength="1000" placeholder="Ask about this Mac…" aria-label="Your question"></textarea><button class="aw-send" aria-label="Ask">${ICON.send}</button></form>
        <div class="orb-note"><button type="button" class="link-btn" data-do="review">See what will be sent</button></div>
      </div>
      <div class="orb-live" role="status"></div>`;
    document.body.append(panel);
    thread = panel.querySelector('.orb-thread');
    input = panel.querySelector('textarea');
    // an edited question keeps what was left out, and is shown again before it goes
    input.addEventListener('input', () => { grow(); if (review) { review = { ...review, id: null, again: true, text: 'The question changed. Ask to see the new list, or press Esc to stop reviewing.' }; paintReview(); } });
    panel.querySelector('form').addEventListener('submit', e => { e.preventDefault(); if (asking()) cancel(); else ask(input.value); });
    panel.addEventListener('click', onClick);
    panel.addEventListener('keydown', e => {
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); if (review) { review = null; paintReview(); input.focus(); } else close(); return; }
      if (e.target === input && e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); e.stopPropagation(); if (!asking()) ask(input.value); return; }
      if (!e.metaKey || ['a', 'Enter'].includes(e.key)) e.stopPropagation(); // the page's own keys act on the rows behind
    });
  }
  const grow = () => { input.style.height = 'auto'; input.style.height = `${Math.min(input.scrollHeight, 110)}px`; paintFoot(); };

  // ── painting ───────────────────────────────────────────────────────
  const canShow = f => !!f.show && tabShown(f.show.tab);
  const GLYPH = { mac: '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8"/>', ports: '<rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/>',
    agents: '<path d="m5 8 4 4-4 4M12 16h7"/>', containers: '<path d="M12 3 4 7v10l8 4 8-4V7zM4 7l8 4 8-4M12 11v10"/>', machines: '<rect x="4" y="3" width="16" height="18" rx="2"/><path d="M8 7h8M8 11h8M12 17h.01"/>',
    jobs: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>', storage: '<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/>' };
  function iconHTML(f) {
    const i = f.icon || {};
    if (i.app) return `<img class="orb-ico" src="/api/app-icon/${encodeURIComponent(i.app)}" alt="">`;
    const logo = i.agent && AGENT_ICONS[i.agent] ? agentHTML(i.agent, i.agent) : RUNTIME_ICONS[i.runtime] ? runtimeIconHTML(i.runtime, esc(i.color || 'currentColor'), '', 15) : svg(GLYPH[f.area] || GLYPH.mac, 15);
    return `<span class="orb-ico" aria-hidden="true">${logo}</span>`;
  }
  // macOS fills memory on purpose: nearly full is only bad news for a disk or a limit
  const full = (f, b) => b.unit === 'share' && b.value >= 90 && f.kind !== 'mem' && !/^memory$/i.test(b.name || '');
  // cores say more than "246%" does
  const amount = b => b.unit === 'share' ? `${Math.round(b.value)}%` : b.unit !== 'cpu' ? b.label : b.value < 5 ? 'under 0.1 cores' : `${(b.value / 100).toFixed(1)} cores`;
  const short = f => { const n = f.name.replace(/^This Mac's /, ''); return n === f.name ? n : n[0].toUpperCase() + n.slice(1); };
  /** Opens where the fact lives in Hunt, when that tab is on */
  const opens = (f, cls, inner, title = '') => canShow(f) ? `<button class="${cls}" data-fact="${esc(f.id)}" data-do="show" title="${esc(title || f.name)}">${inner}</button>` : `<span class="${cls}" title="${esc(title || f.name)}">${inner}</span>`;
  const moonHTML = (value, red) => `<svg class="orb-phase${red ? ' is-full' : ''}" viewBox="-50 -50 100 100" aria-hidden="true"><circle r="46"/><path data-share="${(value / 100).toFixed(4)}" d="${phase(value / 100)}"/><g><circle cx="15" cy="-17" r="7"/><circle cx="25" cy="13" r="10"/><circle cx="3" cy="24" r="5"/><circle cx="-19" cy="-4" r="8"/><circle cx="-11" cy="-28" r="4"/></g></svg>`;
  const moonsHTML = rows => `<div class="orb-moons">${rows.map(f => { const b = f.bars[0]; return opens(f, 'orb-dial', `${moonHTML(b.value, full(f, b))}<span><strong>${esc(amount(b))}</strong><b>${esc(short(f))}</b></span>`, `${f.name}: ${f.text}`); }).join('')}</div>`;
  /** Areas in proportion, on one arc. The icon goes inside when it fits */
  const planetsHTML = ({ rows, max }) => `<div class="orb-planets" style="--n:${rows.length}"><svg viewBox="0 -20 100 40" preserveAspectRatio="none" aria-hidden="true"><path pathLength="1" d="M0 12Q50 -12 100 12"/></svg>${rows.map((f, i) => {
    const b = f.bars[0], d = Math.max(7, 66 * Math.sqrt(max > 0 ? b.value / max : 0)), u = (i + .5) / rows.length;
    return opens(f, 'orb-planet', `<span class="orb-globe${f.sev === 'critical' ? ' is-red' : ''}" style="--d:${d.toFixed(1)}px;--y:${(12 * (1 - 2 * u) ** 2).toFixed(1)}px;--i:${i}"><i>${d >= 34 ? iconHTML(f) : ''}</i></span><strong>${esc(amount(b))}</strong><b>${esc(f.name)}</b>`, `${f.name}: ${f.text}`); }).join('')}</div>`;
  function pastHTML(f) {
    const { points, unit, from, to, span } = f.trend, top = Math.max(...points) * 1.12 || 1;
    const xy = points.map((v, i) => [i / (points.length - 1) * 100, 40 - v / top * 38].map(n => n.toFixed(2)).join(' '));
    return opens(f, 'orb-past', `<span class="orb-name"><b>${esc(f.name)}</b><em>${unit === 'mem' ? 'memory' : 'processor'}, ${esc(span)}</em></span>
      <span class="orb-line"><svg viewBox="0 0 100 40" preserveAspectRatio="none" aria-hidden="true"><path class="is-under" d="M${xy.join('L')}L100 40L0 40Z"/><path class="is-over" pathLength="1" d="M${xy.join('L')}"/></svg><i style="top:${((40 - points.at(-1) / top * 38) / 40 * 100).toFixed(1)}%"></i></span>
      <span class="orb-ends"><span>${esc(from)}</span><strong>${esc(to)}</strong></span>`, `${f.name}: ${f.text}`);
  }
  const ART = { moons: b => moonsHTML(b.rows), planets: planetsHTML, line: b => pastHTML(b.rows[0]) };
  const actsHTML = (f, named) => (f.acts || []).map(a => { const label = a.do === 'stop' ? 'Stop' : named ? 'Jump to' : 'Jump to it';
    return `<button class="hbtn ${a.do === 'stop' ? 'danger' : ''}" data-fact="${esc(f.id)}" data-do="${a.do === 'stop' ? 'halt' : 'jump'}"${named ? '' : ` aria-label="${esc(`${label}: ${f.name}`)}"`}>${label}${named ? ` ${esc(f.name)}` : ''}</button>`; }).join('');
  function rowHTML(f, own) {
    const b = f.bars?.[0], lone = b && !b.name, meters = b?.name ? `<span class="orb-minis">${f.bars.slice(0, 4).map(m => `<span title="${esc(m.name)}">${moonHTML(m.value, full(f, m))}<span><em>${esc(m.label)}</em><small>${esc(m.name.split('/').pop() || m.name)}</small></span></span>`).join('')}</span>` : '';
    const note = lone ? b.unit === 'share' && !b.label.endsWith('%') ? `${b.label} ${b.rest}` : b.rest : meters ? b.rest : f.text;
    return `<li class="orb-fact"${f.sev ? ` data-sev="${esc(f.sev)}"` : ''}>${opens(f, 'orb-what', `${iconHTML(f)}<span class="orb-body"><span class="orb-name"><b>${esc(f.name)}</b>${lone ? `<strong>${esc(amount(b))}</strong>` : ''}</span>${meters}${note ? `<small>${esc(note)}</small>` : ''}</span>`, f.text)}${own && f.acts?.length ? `<div class="orb-acts">${actsHTML(f)}</div>` : ''}</li>`;
  }
  const rowsHTML = (rows, own) => rows.length ? `<ul class="orb-facts">${rows.map(f => rowHTML(f, own)).join('')}</ul>` : '';
  function factsHTML(facts) {
    const { art, rows, able } = charts(facts);
    return `${art.map(b => ART[b.as](b)).join('')}${rowsHTML(rows, !able.length)}${able.length ? `<div class="orb-acts">${able.map(f => actsHTML(f, true)).join('')}</div>` : ''}`;
  }

  function turnHTML(t, last) {
    const facts = evidence(t), done = t.status === 'done';
    let body = t.note ? `<p class="orb-tip">${esc(t.note)}</p>` : '';
    const [lead, more] = headline(t.text);
    if (t.text) body += `<div class="orb-answer">${lead ? `<div class="orb-lead">${answerHTML(lead)}</div>` : ''}${answerHTML(more)}</div>`;
    if (done && facts.length) body += factsHTML(facts);
    if (t.status === 'stopped') body += '<div class="orb-wait">Stopped.</div>';
    if (t.error) body += `<div class="orb-error"><b>${esc(t.error.title)}</b><p>${esc(t.error.hint)}</p><div>${errorActs(t.error)}</div></div>`;
    if (last && done) body += `<div class="orb-next">${t.areas || t.dug || !t.to ? '' : `<button class="orb-chip is-dig" data-q="${esc(`Dig deeper: ${t.q}`)}">${ICON.dig}Dig deeper</button>`}${(t.next || []).slice(0, 2).map(q => `<button class="orb-chip" data-q="${esc(q)}">${esc(q)}</button>`).join('')}</div>`;
    const sent = t.sent && t.status !== 'asking', { extra } = charts(done ? facts : []);
    if (sent || extra.length) body += `<details class="orb-more"><summary>Details</summary>${rowsHTML(extra)}${sent ? `<p>${t.text ? 'What was sent' : 'What may have been sent'} to ${esc(t.to)}, with all of its tools off.${t.rounds > 1 ? ` It went in ${t.rounds} rounds as Hunt checked more; this is the last, with every fact from the others.` : ''}${t.adds ? ` ${esc(t.adds)}` : ''}</p><pre tabindex="0">${esc(t.sent)}</pre><details><summary>Hunt's instructions</summary><pre tabindex="0">${esc(t.system)}</pre></details>` : ''}</details>`;
    return body;
  }
  function errorActs(e) {
    const b = (label, act, cls = '') => `<button class="hbtn ${cls}" data-do="${act}">${label}</button>`;
    const retry = b(e.kind === 'review' ? 'Review again' : 'Try again', 'retry');
    if (e.kind === 'login') return b('Sign in', 'login', 'primary') + retry;
    if (['limit', 'timeout', 'provider'].includes(e.kind)) return retry + b('Choose another agent', 'settings');
    return retry;
  }

  /** This Mac right now, from what Home last measured */
  function nowHTML() {
    const v = Hunt.sourceData.home?.vitals, m = v?.machine, show = key => ({ tab: 'home', key });
    if (!m) return '';
    const share = (kind, name, value, text) => value >= 0 ? [{ id: kind, kind, name, text, show: kind === 'disk' ? { tab: 'storage' } : show(kind), bars: [{ unit: 'share', value }] }] : [];
    const now = [...share('cpu', 'CPU', m.cpu ?? -1, 'busy right now'), ...share('mem', 'Memory', v.totalMem ? m.mem / v.totalMem * 100 : -1, 'in use'), ...share('disk', 'Disk', m.disk?.total ? (1 - m.disk.free / m.disk.total) * 100 : -1, 'full')];
    dials = now;
    return now.length ? moonsHTML(now) : '';
  }

  function startHTML() {
    if (!checked) return '';
    if (!agent) return emptyHero({ tab: 'coding', title: 'Connect a coding agent', text: 'Hunt answers through an agent you already use, on your own account. Install one, sign in to it, then check again.', hints: INSTALL, act: ['Check again', 'HuntOrb.check()'] });
    if (!agent.allowed) return `<div class="orb-consent"><h3>Answers come from ${esc(agent.label)}</h3>
        <ul><li>Each question sends a short list of facts, like process names, folders, CPU and memory, to ${esc(agent.provider)} through your own ${esc(agent.label)} account.</li>
        <li>To explain something, Hunt may check more on this Mac first. You see each check as it runs. They only read.</li>
        <li>Anything that looks like a password, token or environment value is removed first. Hunt never sends file contents or logs.</li>
        <li>The agent can't run anything or change your Mac. You can read what was sent under every answer.</li>${agent.adds ? `<li>${esc(agent.adds)}</li>` : ''}</ul>
        <button class="btn-primary" data-do="allow">Use ${esc(agent.label)}</button><button class="hbtn ghost" data-do="settings">Choose another agent</button></div>`;
    const list = suggest({ home: Hunt.sourceData.home, machines: tabShown('machines') ? Hunt.sourceData.machines : null, jobs: tabShown('jobs') ? Hunt.sourceData.jobs : null });
    return `<div class="orb-start">${nowHTML()}<h3>${list.some(s => s.sev) ? 'Worth asking right now' : 'Ask about anything Hunt can see'}</h3>
      ${list.map(s => `<button class="orb-ask" data-q="${esc(s.q)}" ${s.sev ? `data-sev="${s.sev}"` : ''}><span>${esc(s.q)}</span>${s.why ? `<em>${esc(s.why)}</em>` : ''}</button>`).join('')}</div>`;
  }

  function turnEl(t) {
    const el = document.createElement('article');
    el.className = 'orb-turn'; el._turn = t;
    el.innerHTML = `<h3 class="orb-q"><button data-do="fold"><span>${esc(t.q)}</span><small></small></button></h3><div class="orb-looks"><button class="orb-looked" data-do="looks" aria-expanded="false"></button><ol></ol></div><div class="orb-said"></div>`;
    return el;
  }
  // where each star of the trail sits: a hand-placed zigzag, not a list of bullets
  const STARS = [6, 15, 9, 19, 11, 4, 14];
  /** What Hunt did to find out, a star for each check. Stars are only ever added, so each one is drawn once */
  function paintTrail(el, t) {
    const list = el.querySelector('ol'), busy = t.status === 'asking' && !t.text, steps = [...(t.looks || [])];
    if (busy) steps.push({ id: ' now', say: t.sent ? `${agent?.label || 'Your agent'} is thinking it over` : 'Looking at what Hunt knows' });
    steps.forEach((s, i) => {
      let li = [...list.children].find(x => x._id === s.id);
      if (!li) { li = document.createElement('li'); li._id = s.id; li.innerHTML = '<svg viewBox="0 0 26 28" aria-hidden="true"><line pathLength="1"/></svg><i></i><span></span><em></em>'; }
      if (list.children[i] !== li) list.insertBefore(li, list.children[i] || null);
      const x = STARS[i % STARS.length], line = li.querySelector('line');
      li.style.setProperty('--x', `${x}px`);
      for (const [k, v] of Object.entries({ x1: i ? STARS[(i - 1) % STARS.length] : x, y1: 0, x2: x, y2: 28 })) line.setAttribute(k, v);
      li.classList.toggle('is-first', !i); li.classList.toggle('is-on', s.found == null && t.status === 'asking');
      li.children[2].textContent = s.say; li.children[3].textContent = s.found ?? '';
    });
    while (list.children.length > steps.length) list.lastElementChild.remove();
    const n = t.looks?.length || 0, button = el.querySelector('.orb-looked'), open = busy || !!t.showLooks;
    button.hidden = busy || !n;
    button.innerHTML = n ? `<span aria-hidden="true">${'<i></i>'.repeat(Math.min(n, 7))}</span>Hunt checked ${n} ${n === 1 ? 'thing' : 'things'}` : '';
    button.setAttribute('aria-expanded', open);
    el.querySelector('.orb-looks').classList.toggle('is-open', open);
    list.inert = !open;
  }
  function paintTurn(el, t, last) {
    const folded = !last && !t.open, html = turnHTML(t, last), said = el.lastElementChild, lead = headline(t.text)[0] || t.text || t.error?.title || 'Stopped';
    el.classList.toggle('is-folded', folded);
    const fold = el.querySelector('.orb-q button');
    fold.disabled = last; fold.setAttribute('aria-expanded', !folded);
    fold.lastElementChild.textContent = folded ? answerHTML(lead).replace(/<[^>]+>/g, '').replace(/&(amp|lt|gt|quot|#39);/g, (_, c) => ({ amp: '&', lt: '<', gt: '>', quot: '"', '#39': "'" })[c]) : '';
    paintTrail(el, t);
    if (said._html === html) return;
    said._html = html; said.innerHTML = html;
    if (t.landed) land(said, t);
  }
  /** The drawings arrive once, when the answer does */
  function land(said, t) {
    t.landed = false;
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    said.classList.add('is-new'); setTimeout(() => said.classList.remove('is-new'), 1600);
    wax(said);
  }
  function wax(root) {
    const lit = [...root.querySelectorAll('.orb-phase path')], t0 = performance.now();
    const step = now => {
      const k = Math.min(1, (now - t0) / 900), e = 1 - (1 - k) ** 3;
      for (const p of lit) p.setAttribute('d', phase(p.dataset.share * e));
      if (k < 1 && root.isConnected) requestAnimationFrame(step);
    };
    if (lit.length) requestAnimationFrame(step);
  }

  function paint() {
    if (!panel) return;
    const near = thread.scrollHeight - thread.scrollTop - thread.clientHeight < 60;
    if (!turns.length) thread.innerHTML = startHTML();
    else {
      turns.forEach((t, i) => { // only what changed: an open "Details" and a text selection stay
        let el = thread.children[i];
        if (el?._turn !== t) { // turns are only added at the end and dropped from the front
          while (thread.children[i] && thread.children[i]._turn !== t) thread.children[i].remove();
          el = thread.children[i] || thread.appendChild(turnEl(t));
        }
        paintTurn(el, t, i === turns.length - 1);
      });
      while (thread.children.length > turns.length) thread.lastElementChild.remove();
      if (near) follow();
    }
    // another agent picked mid-thread asks for its own yes, under the answers so far
    const gate = panel.querySelector('.orb-gate');
    gate.hidden = !(turns.length && checked && !agent?.allowed);
    gate.innerHTML = gate.hidden ? '' : startHTML();
    paintFoot(); paintMoon();
  }
  /** Down to the newest text, but never past its question: a long answer is read from the top */
  const follow = () => { thread.scrollTo({ top: Math.min(thread.scrollHeight, thread.lastElementChild.offsetTop - thread.offsetTop - 12), behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' }); };
  function paintFoot() {
    const busy = !!asking(), send = panel.querySelector('.aw-send');
    panel.querySelector('.orb-foot').hidden = !agent?.allowed;
    panel.querySelector('[data-do="fresh"]').hidden = !turns.length;
    $('orbWho').textContent = agent?.label || ''; $('orbWho').title = agent?.model || '';
    send.innerHTML = busy ? ICON.stop : ICON.send;
    send.classList.toggle('is-stop', busy);
    send.classList.toggle('on', !busy && !!input.value.trim());
    send.setAttribute('aria-label', busy ? 'Stop' : 'Ask');
    panel.querySelector('.orb-note').hidden = busy || !input.value.trim() || !!review;
  }
  function paintReview() {
    const el = panel.querySelector('.orb-review');
    const at = el.contains(document.activeElement) && document.activeElement.dataset.area; // the keyboard stays on its toggle
    el.hidden = !review;
    if (review) el.innerHTML = `<div class="orb-areas" role="group" aria-label="What to include">${Object.entries(AREAS).map(([id, l]) => `<button type="button" class="orb-area" data-area="${id}"${review.id || review.areas.length ? '' : ' disabled'} aria-pressed="${review.areas.includes(id)}">${ICON.check}${l}</button>`).join('')}</div>
      <p class="orb-wait">Sent once, exactly as below. Hunt won't check anything more for it.</p><pre tabindex="0" aria-label="Exactly what will be sent">${esc(review.text)}</pre>`;
    if (review && at) el.querySelector(`[data-area=${at}]`).focus();
    paintFoot();
  }

  // ── asking ─────────────────────────────────────────────────────────
  const post = (path, body, signal) => fetch(`/api/orb/${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body), signal });
  // earlier answers only go back to where they came from
  const history = () => turns.filter(t => t.status === 'done' && t.key === agent.key).slice(-6).map(t => ({ q: t.q, a: t.text.replace(/\s*\[f[\d, f]+\]/g, ''), about: [...new Set(evidence(t).map(f => f.name))].slice(0, 8) }));

  async function ask(q) {
    q = q.trim();
    if (!q || asking() || !agent?.allowed) return;
    const seen = review;
    // changed, failed, or a suggestion clicked under the review: show it first, with the same things left out
    if (seen && (seen.again || seen.q !== q)) { input.value = q; grow(); return void previewWith(seen.byHand ? seen.areas : undefined); }
    if (seen && !seen.id) return showToast('Still updating what will be sent', 'info', 'orb'); // never the list from before a toggle
    const ctl = new AbortController(), t = { q, status: 'asking', ctl, key: agent.key, areas: seen?.areas, looks: [], rounds: 0, dug: /^Dig deeper\b/.test(q) };
    const body = { q, history: history(), to: agent.key, ...(seen && { review: seen.id }) };
    if (!turns.length) thread.replaceChildren();
    turns = [...turns.slice(-19), t];
    review = null; input.value = '';
    paintReview(); grow(); paint();
    follow();
    try {
      const res = await post('ask', body, ctl.signal);
      if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error || 'Something went wrong');
      const reader = res.body.getReader(), dec = new TextDecoder();
      for (let buf = ''; ;) {
        const { done, value } = await reader.read();
        if (done) break;
        const lines = (buf + dec.decode(value, { stream: true })).split('\n');
        buf = lines.pop();
        for (const l of lines) take(t, JSON.parse(l));
        if (isOpen()) paint();
      }
      if (t.status === 'asking') throw new Error('The answer was cut off');
    } catch (e) {
      if (t.status === 'asking') fail(t, { kind: 'failed', title: e instanceof TypeError ? 'Lost connection to Hunt' : e.message, hint: 'Nothing on your Mac was changed.' });
    }
    ready = !isOpen() && t.status !== 'stopped' && turns.includes(t);
    if (isOpen()) panel.querySelector('.orb-live').textContent = t.status === 'done' ? 'Answer ready' : t.error?.title || '';
    paint(); paintMoon();
  }
  function take(t, m) {
    if (t.status !== 'asking') return;
    if (m.t === 'facts') { t.facts = m.facts; t.note = m.note; if (m.sent) { t.rounds++; Object.assign(t, { sent: m.sent, system: m.system, to: m.to, adds: m.adds }); } }
    else if (m.t === 'look') { const l = t.looks.find(x => x.id === m.id); if (l) Object.assign(l, m); else t.looks.push(m); }
    else if (m.t === 'text') t.text = m.text;
    else if (m.t === 'done') Object.assign(t, { status: 'done', text: m.text, acts: m.acts, next: m.next, landed: true });
    else if (m.t === 'error') { fail(t, m); if (m.kind === 'none' || m.kind === 'consent') check(); }
  }
  const fail = (t, error) => Object.assign(t, { status: 'error', error });
  function cancel() {
    const t = asking();
    if (t) { t.status = 'stopped'; t.ctl.abort(); } // the server kills the agent when this closes
    paint(); input.focus();
  }

  async function previewWith(areas) {
    const q = input.value.trim();
    if (!q) return;
    // held from the first click: nothing goes until this is on screen
    const byHand = !!areas, mine = review = { id: null, q, byHand, areas: areas || [], text: areas ? review?.text || '' : 'Getting the facts together' };
    paintReview();
    const res = await post('preview', { q, history: history(), to: agent.key, ...(areas && { areas }) }).catch(() => null);
    const v = res?.ok && await res.json().catch(() => null);
    if (review !== mine) return; // typed, toggled or closed since
    if (!v) { review = { ...mine, again: true, text: 'Hunt could not get the facts together. Ask to try again, or press Esc to stop reviewing.' }; return paintReview(); }
    review = { id: v.review, q, byHand, areas: areas || v.areas, text: v.text };
    paintReview();
  }

  // ── what the buttons do ────────────────────────────────────────────
  function show(s) {
    close();
    if (s.tab === 'home') { setTab('home'); if (!document.querySelector(`#homeView .hvital.is-open[data-metric="${s.key}"]`)) HuntViews.vitals?.tile(s.key); return; }
    if (s.tab !== 'machines') return s.key ? revealRow(s.tab, s.key) : setTab(s.tab);
    setTab('machines');
    if (!Hunt.sourceData.machines?.machines?.some(m => m.id === s.machine)) return showToast('That machine is no longer in Hunt', 'warn');
    HuntViews.machines.open(s.machine);
    if (s.sub === 'agents') HuntViews.machines.showAgent(s.key.slice(2));
    else if (s.key) HuntViews.machines.showIssue(s.sub, s.key);
    else if (s.sub) HuntViews.machines.tab(s.sub);
  }
  function halt(a) {
    if (a.kind === 'container') return HuntViews.home.stopContainer(a.id, a.name);
    HuntViews.home.stop(`${a.kind === 'agent' ? 'a' : 's'}${a.pid}${a.startedAt == null ? '' : `:${a.startedAt}`}`); // asks first
  }
  function jump(a) {
    if (HuntViews.coding.canJump(a.pid)) return HuntViews.coding.jump(a.pid);
    showToast('That agent has no window to jump to', 'warn');
  }
  async function allow() {
    const orbAllowed = [...new Set([...(currentSettings.orbAllowed || []), agent.key])];
    if (!await putSettings({ orbAllowed })) return showToast('Could not save that. Try again.', 'warn');
    currentSettings.orbAllowed = orbAllowed;
    await check(); input.focus();
  }

  function onClick(e) {
    const el = e.target.closest('button'), t = turns[[...thread.children].indexOf(e.target.closest('.orb-turn'))];
    if (!el) return;
    if (el.dataset.q) return ask(el.dataset.q);
    if (el.dataset.area) {
      const on = review.areas.includes(el.dataset.area);
      return void previewWith(Object.keys(AREAS).filter(a => a === el.dataset.area ? !on : review.areas.includes(a)));
    }
    const f = (t ? t.facts : dials)?.find(x => x.id === el.closest('[data-fact]')?.dataset.fact);
    switch (el.dataset.do) {
      case 'close': return close();
      case 'fold': t.open = !t.open; return paint();
      case 'looks': t.showLooks = !t.showLooks; return paint();
      case 'fresh': cancel(); turns = []; review = null; input.value = ''; thread.replaceChildren(); paintReview(); grow(); check(); return input.focus();
      case 'review': input.focus(); return void previewWith();
      case 'allow': return void allow();
      case 'retry': turns = turns.filter(x => x !== t); paint();
        // it was reviewed: show it again rather than send something newer unseen
        if (t.areas) { input.value = t.q; grow(); return void check().then(() => previewWith(t.areas)); }
        return void check().then(() => ask(t.q));
      case 'login': return openSession({ login: t.error.agent }, `Sign in to ${agent?.label || 'your agent'}`, 'orb');
      case 'settings': close(); return void openSettings().then(() => showPane('agents'));
      case 'show': return show(f.show);
      case 'halt': return void halt(f.acts.find(a => a.do === 'stop'));
      case 'jump': return jump(f.acts.find(a => a.do === 'jump'));
    }
  }

  // ── open and close ─────────────────────────────────────────────────
  /** Which agent would answer: asked on every open, so Settings and installs show up */
  async function check() {
    const s = await fetch('/api/orb').then(r => r.ok ? r.json() : null).catch(() => null);
    if (!s) return showToast('Lost connection to Hunt', 'warn');
    if (review && s.agent?.key !== agent?.key) { review = null; paintReview(); } // it was made for the other one
    agent = s.agent; checked = true;
    paint();
  }
  function open() {
    if (currentSettings.orb === false) return showToast('Ask Hunt is off. Turn it on in Settings, Agents.', 'info');
    // the menu's ⌘K still arrives under a dialog, where this panel would open out of sight
    if ([...document.querySelectorAll('.modal-overlay')].some(m => m.firstElementChild?.offsetParent)) return;
    if (!panel) build();
    if (!isOpen()) returnTo = document.activeElement;
    closeAllMenus(); HuntAgents.minimize?.();
    panel.hidden = false; ready = false;
    btn().setAttribute('aria-expanded', 'true');
    paint(); check().then(() => { if (isOpen()) (agent?.allowed ? input : panel.querySelector('[data-do="allow"], .orb-thread button') || thread).focus({ preventScroll: true }); });
  }
  function close() {
    if (!isOpen()) return;
    const inside = panel.contains(document.activeElement);
    panel.hidden = true;
    btn().setAttribute('aria-expanded', 'false');
    if (inside) (returnTo?.isConnected && returnTo !== document.body ? returnTo : btn()).focus({ preventScroll: true });
  }
  /** Settings, Agents: hidden means gone, and nothing keeps running */
  function apply() {
    const off = currentSettings.orb === false;
    btn().hidden = off;
    if (off) { if (asking()) cancel(); close(); turns = []; }
  }
  function init() {
    btn().addEventListener('click', () => isOpen() ? close() : open());
    // the tabs already carry what's wrong; no timer, no work until one changes
    new MutationObserver(paintMoon).observe($('tabs'), { subtree: true, attributeFilter: ['data-alert', 'hidden'] });
    paintMoon();
  }
  return { suggest, evidence, answerHTML, headline, charts, factsHTML, phase, init, apply, check, toggle: () => isOpen() ? close() : open() };
})();
if (typeof module !== 'undefined') module.exports = HuntOrb;
else (globalThis.HuntOrb = HuntOrb).init();
