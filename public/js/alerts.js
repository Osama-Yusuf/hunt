// Dashboard globals: $, confirmDialog, currentSettings, esc, showToast, viewIcon.
// Settings, Alerts: what Hunt tells you about, and where (src-tauri/src/alerts.rs).
const HuntAlerts = (() => {
  const KINDS = [
    ['offline', 'Machine offline', 'One of your machines stops answering, and when it is back'],
    ['ports', 'Pinned port down', 'A port you pinned in Ports or on a machine closes, and when it is back'],
    ['machines', 'Machine problems', 'On your machines: high CPU, memory or a disk filling up, a container that keeps restarting'],
    ['cpu', 'High CPU or memory', 'A server or agent on this Mac runs away with the CPU, or keeps taking memory'],
    ['disk', 'Disk almost full', 'This Mac\'s disk, at the size set in Storage'],
    ['limits', 'Plan limits', 'Under 20% of a Claude Code or Codex limit is left'],
  ];
  const ALL = KINDS.map(k => k[0]);
  const logo = d => `<svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="${d}"/></svg>`;
  // ntfy, Discord and Uptime Kuma from Simple Icons (CC0)
  const SERVICES = {
    ntfy: { name: 'ntfy', tint: '#338574', icon: logo('M12.597 13.693v2.156h6.205v-2.156ZM5.183 6.549v2.363l3.591 1.901.023.01-.023.009-3.591 1.901v2.35l.386-.211 5.456-2.969V9.729ZM3.659 2.037C1.915 2.037.42 3.41.42 5.154v.002L.438 18.73 0 21.963l5.956-1.583h14.806c1.744 0 3.238-1.374 3.238-3.118V5.154c0-1.744-1.493-3.116-3.237-3.117h-.001zm0 2.2h17.104c.613.001 1.037.447 1.037.917v12.108c0 .47-.424.916-1.038.916H5.633l-3.026.915.031-.179-.017-13.76c0-.47.424-.917 1.038-.917z'), field: 'Topic address', placeholder: 'https://ntfy.sh/your-topic', token: true,
      hint: 'Anyone who knows a topic\'s name can read it, so pick a long, odd one. Your own server works too.' },
    discord: { name: 'Discord', tint: '#5865F2', icon: logo('M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z'), field: 'Webhook URL', placeholder: 'https://discord.com/api/webhooks/\u2026',
      hint: 'In Discord, open the channel\'s settings, then Integrations, Webhooks, and copy the webhook\'s URL.' },
    slack: { name: 'Slack', tint: '#E01E5A', icon: viewIcon('<path d="M10 3 8 21M16 3l-2 18M4 8.5h17M3 15.5h17"/>', 18, ' aria-hidden="true"', 2.4), field: 'Webhook URL', placeholder: 'https://hooks.slack.com/services/\u2026',
      hint: 'In your Slack app\'s settings, turn on Incoming Webhooks, add one to a channel and copy its URL.' },
    webhook: { name: 'Webhook', tint: 'var(--accent)', icon: viewIcon('<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>', 18, ' aria-hidden="true"'), field: 'Address', placeholder: 'https://example.com/hook', token: true,
      hint: 'Hunt posts JSON there: a title, a message and the list of events.' },
    kuma: { name: 'Uptime Kuma', tint: '#5CDD8B', icon: logo('M11.759.955c-4.071 0-7.93 2.265-10.06 5.774l-.16.263-.116.284c-1.81 4.44-2.188 9.118.621 12.459 2.67 3.174 6.221 3.328 9.477 3.308 3.256-.02 6.323-.482 8.995-2.032C22.75 19.714 24 16.917 24 14.53c0-2.388-.724-4.698-1.882-7.343l-.112-.257-.148-.238C19.683 3.2 15.83.955 11.758.955Zm0 3.868c2.919 0 5.19 1.305 6.816 3.914 2.076 4.747 2.076 7.724 0 8.929-3.116 1.808-11.234 2.359-13.57-.42-1.558-1.853-1.558-4.69 0-8.51 1.584-2.608 3.835-3.913 6.754-3.913z'), field: 'Push URL', placeholder: 'https://kuma.example.com/api/push/\u2026',
      hint: 'Add a Push monitor and give it a heartbeat interval of 120 seconds or more. It hears from Hunt every minute, so it also goes down when this Mac sleeps or Hunt quits.' },
  };
  const BELL = viewIcon('<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>', 18, ' aria-hidden="true"');

  let data = null, adding = null;

  function ago(ms) {
    const m = Math.floor(ms / 60000);
    return m < 1 ? 'just now' : m < 60 ? `${m} min ago` : m < 2880 ? `${Math.floor(m / 60)} h ago` : `${Math.floor(m / 1440)} days ago`;
  }
  const chips = (who, on) => `<fieldset class="al-chips"><legend>What it gets</legend>${KINDS.map(([id, name, about]) =>
    `<label class="al-chip" title="${esc(about)}"><input type="checkbox" data-kind="${id}" data-of="${esc(who)}" ${on.includes(id) ? 'checked' : ''}><span>${name}</span></label>`).join('')}</fieldset>`;

  function statusHTML(c, now = Date.now()) {
    if (c.error) return `<div class="al-error" role="alert">${esc(c.error)}.</div>`;
    return c.sent ? `<div class="al-ok" role="status">${c.service === 'kuma' ? 'Last heard from Hunt' : 'Last message'} ${ago(now - c.sent)}</div>` : '';
  }
  function card(c, now) {
    const s = SERVICES[c.service];
    return `<div class="settings-list al-card" data-channel="${esc(c.id)}" style="--tint:${s.tint}">
      <div class="settings-row"><span class="al-ico">${s.icon}</span>
        <div class="al-who"><b class="trunc">${esc(c.name)}</b><div class="sub trunc">${c.name === s.name ? '' : `${s.name} \u00B7 `}${esc(c.address)}${c.token ? ' \u00B7 with a token' : ''}</div></div>
        <button type="button" class="hbtn" data-test="${esc(c.id)}">Send test</button>
        <button type="button" class="hbtn danger" data-remove="${esc(c.id)}" aria-label="Remove ${esc(c.name)}">Remove</button></div>
      ${chips(c.id, c.events)}<div class="al-status">${statusHTML(c, now)}</div></div>`;
  }
  // the same news from two switches would come twice, so Hunt sends it once: say where from
  function macNote(events, settings) {
    const by = [events.includes('ports') && settings.notifications !== false && 'this Mac\'s ports, from Desktop notifications in General',
      events.includes('disk') && settings.diskLowAlert === true && 'the full disk, from Storage'].filter(Boolean);
    return by.length ? `You already get ${by.join(', and ')}. You won't get those twice.` : '';
  }
  function macCard(mac, settings) {
    return `<div class="settings-list al-card" data-channel="mac" style="--tint:var(--brand)">
      <div class="settings-row"><span class="al-ico">${BELL}</span>
        <div class="al-who"><b>This Mac</b><div class="sub">Notifications, with Hunt's window closed too</div></div>
        <button type="button" class="hbtn" data-test="mac">Send test</button></div>
      ${chips('mac', mac.events)}<div class="al-status"><div class="al-note">${macNote(mac.events, settings)}</div></div></div>`;
  }
  function form(service) {
    const s = SERVICES[service];
    return `<form class="settings-list al-form" id="alertForm" autocomplete="off" novalidate style="--tint:${s.tint}">
      <p class="al-hint">${s.hint}</p>
      <label>${s.field}<input name="url" class="al-input" type="text" inputmode="url" spellcheck="false" autocapitalize="off" autocomplete="off" placeholder="${s.placeholder}" aria-describedby="alertFormError"></label>
      <div class="al-pair"><label><span>Name <small>optional</small></span><input name="name" class="al-input" type="text" maxlength="40" autocomplete="off" placeholder="${s.name}"></label>
      ${s.token ? '<label><span>Access token <small>optional</small></span><input name="token" class="al-input" type="password" autocomplete="new-password" spellcheck="false"></label>' : ''}</div>
      ${chips('new', ALL)}
      <div class="al-error" id="alertFormError" role="alert"></div>
      <div class="al-form-foot"><button type="button" class="hbtn" data-cancel>Cancel</button><button type="submit" class="hbtn al-add">Add ${s.name}</button></div></form>`;
  }
  function html(d, settings, now = Date.now()) {
    const picks = Object.entries(SERVICES).map(([id, s]) => `<button type="button" class="agent-card ${adding === id ? 'on' : ''}" data-add="${id}" aria-expanded="${adding === id}" style="--ac:${s.tint}">
      <span class="agent-card-logo">${s.icon}</span><span class="agent-card-name">${s.name}</span></button>`).join('');
    return `${d.demo ? '<p class="al-demo">Demo: these channels are made up, and nothing is sent.</p>' : ''}
      ${d.unread ? `<p class="al-error al-unread" role="alert">${esc(d.unread)}.</p>` : ''}
      ${macCard(d.mac, settings)}${d.channels.map(c => card(c, now)).join('')}
      <div class="pane-subhead"><span>Add a channel</span></div>
      <p class="al-hint al-names">Alerts can name your machines, processes, containers, disks and project folders, and a channel sends those names off this Mac.</p>
      <div class="agent-cards al-picks">${picks}</div>${adding ? form(adding) : ''}`;
  }

  async function call(action, body) {
    const res = await fetch(action ? `/api/alerts/${action}` : '/api/alerts', action
      ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : undefined).catch(() => null);
    const out = await res?.json().catch(() => null);
    if (!res?.ok || !out) throw new Error(out?.error || 'Hunt stopped answering');
    return out;
  }
  function paint() { $('alertsBody').innerHTML = html(data, currentSettings); }
  const at = sel => $('alertsBody').querySelector(sel);

  async function load() {
    adding = null;
    try { data = await call(); paint(); }
    catch (e) { $('alertsBody').innerHTML = `<div class="al-error" role="alert">Couldn't load your alerts: ${esc(e.message)}.</div>`; }
  }

  // one after another, so two quick clicks can't land in the wrong order
  let saving = Promise.resolve();
  function setKinds(id, events) {
    const c = id === 'mac' ? data.mac : data.channels.find(x => x.id === id);
    c.saved ??= c.events; // what the file has: two failed saves in a row go back to it
    c.events = events;
    saving = saving.then(() => call('set', { id, events })).then(() => { c.saved = events; showToast('Saved', 'success', 'settings'); }, e => {
      showToast(`Could not save: ${e.message}`, 'warn', 'settings');
      if (c.events !== events) return;
      c.events = c.saved;
      // the boxes only: a form being filled in below stays as it is
      at(`[data-channel="${id}"]`)?.querySelectorAll('[data-kind]').forEach(i => { i.checked = c.saved.includes(i.dataset.kind); });
    });
    return saving;
  }

  async function test(id) {
    const find = () => at(`[data-test="${id}"]`);
    const b = find(), had = document.activeElement === b;
    b.disabled = true; b.textContent = 'Sending\u2026';
    let shown = '';
    try {
      await saving;
      const d = await call('test', { id });
      if (d.demo) showToast('Demo: nothing was sent');
      else if (id === 'mac') shown = '<div class="al-ok" role="status">Sent. Nothing showed up? Allow Hunt in System Settings, Notifications.</div>';
      else shown = noted(id, d.channels.find(c => c.id === id));
    } catch (e) { shown = noted(id, { error: e.message }); }
    // the pane may have been drawn again meanwhile, or the channel removed
    const now = find();
    if (!now) return;
    if (shown) now.closest('.al-card').querySelector('.al-status').innerHTML = shown;
    now.disabled = false; now.textContent = 'Send test';
    if (had && document.activeElement === document.body) now.focus();
  }
  function noted(id, { error, sent }) {
    const c = data.channels.find(x => x.id === id);
    if (!c) return statusHTML({ error });
    c.error = error;
    if (sent) c.sent = sent;
    return statusHTML(c);
  }

  async function add(f) {
    const go = f.querySelector('.al-add'), err = $('alertFormError');
    if (go.disabled) return;
    const url = f.elements.url.value.trim();
    err.textContent = '';
    go.disabled = true;
    try {
      await saving;
      const had = new Set(data.channels.map(c => c.id));
      data = await call('add', { service: adding, url, name: f.elements.name.value, token: f.elements.token?.value || '',
        events: [...f.querySelectorAll('[data-kind]:checked')].map(i => i.dataset.kind) });
      adding = null;
      paint();
      showToast('Channel added. Send a test to check it');
      const c = data.channels.find(x => !had.has(x.id));
      if (c) at(`[data-test="${c.id}"]`)?.focus();
    } catch (e) { err.textContent = `${e.message}.`; go.disabled = false; f.elements.url.focus(); }
  }

  async function remove(id) {
    const c = data.channels.find(x => x.id === id);
    if (!await confirmDialog(`Remove ${c.name}?`, 'Hunt forgets its address and stops sending there.', 'Remove', undefined, false)) return at(`[data-remove="${id}"]`)?.focus();
    try { await saving; data = await call('remove', { id }); at(`[data-channel="${id}"]`)?.remove(); showToast('Channel removed'); at('[data-add]')?.focus(); }
    catch (e) { showToast(`Could not remove it: ${e.message}`, 'warn'); }
  }

  /** The other switches are on other panes, so this one's note is made again whenever it's shown */
  function note() {
    const n = data && at('[data-channel="mac"] .al-note');
    if (n) n.textContent = macNote(data.mac.events, currentSettings);
  }

  function bind(root) {
    root.addEventListener('click', e => {
      const b = e.target.closest('button');
      if (!b) return;
      if (b.dataset.test) test(b.dataset.test);
      else if (b.dataset.remove) remove(b.dataset.remove);
      else if (b.dataset.add || 'cancel' in b.dataset) {
        const was = adding;
        adding = b.dataset.add === adding ? null : b.dataset.add || null;
        paint();
        const input = adding && at('[name="url"]');
        if (input) { input.focus({ preventScroll: true }); $('alertForm').scrollIntoView({ block: 'nearest' }); }
        else at(`[data-add="${was}"]`)?.focus();
      }
    });
    // the page's own save would run for every change inside Settings
    root.addEventListener('change', e => {
      e.stopPropagation();
      const of = e.target.dataset.of;
      if (!of || of === 'new') return;
      const card = e.target.closest('.al-card');
      setKinds(of, [...card.querySelectorAll('[data-kind]:checked')].map(i => i.dataset.kind));
      if (of === 'mac') card.querySelector('.al-status').innerHTML = `<div class="al-note">${macNote(data.mac.events, currentSettings)}</div>`;
    });
    root.addEventListener('submit', e => { e.preventDefault(); add(e.target); });
  }
  return { load, bind, note, html, statusHTML, macNote, KINDS, SERVICES };
})();
if (typeof module !== 'undefined') module.exports = HuntAlerts;
else HuntAlerts.bind($('alertsBody'));
