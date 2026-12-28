// Storage → Large files → Compress (sources/storage/compress.rs): macOS's own encoders, a sample
// of your file first so the size and the picture are measured rather than promised, and a queue.
// The original stays put until you choose Replace, and then goes to the Trash.
(function () {
  const PRESETS = {
    same: { video: ['Looks the same', 'Full size, no difference you can see'], image: ['Looks the same', 'Full size, no difference you can see'], audio: ['Sounds the same', 'Lossless: every bit of the sound is kept'] },
    smaller: { video: ['Smaller', 'Full size, fine detail softens a little'], image: ['Smaller', 'Full size, fine detail softens a little'], audio: ['Smaller', 'AAC at 256 kbps, very hard to tell apart'] },
    smallest: { video: ['Smallest', 'Up to 1080p, for keeping rather than editing'], image: ['Smallest', 'Up to 2560 pixels, for looking rather than printing'], audio: ['Smallest', 'AAC at 128 kbps, best for speech'] },
    share: { video: ['Share', 'MP4 that plays on anything, up to 1080p'], image: ['Share', 'JPEG that opens anywhere, up to 2048 pixels'], audio: ['Share', 'AAC at 192 kbps, plays anywhere'] },
  };
  const IDS = Object.keys(PRESETS);
  const SHRINK = '<path d="M4 14h6v6M20 10h-6V4M14 10l7-7M3 21l7-7"/>';
  const icon = (d, n = 14) => viewIcon(d, n);
  const media = r => ['video', 'audio', 'image'].includes(r.kind);
  const jobs = () => Hunt.sourceData.storage?.compress || [];
  const active = j => ['waiting', 'working', 'checking'].includes(j.state);
  const jobOf = path => jobs().find(j => j.path === path && (active(j) || j.state === 'done'));
  const clock = s => { s = Math.round(s); const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60; return `${h ? h + ':' + String(m).padStart(2, '0') : m}:${String(s % 60).padStart(2, '0')}`; };
  const left = s => s == null ? '' : s < 60 ? 'under a minute left' : s < 3600 ? `${Math.round(s / 60)} min left` : `${(s / 3600).toFixed(1)} h left`;
  const pct = (was, now) => Math.max(0, Math.round((1 - now / was) * 100));

  // ── what a file is, asked once per version of it ──
  const known = new Map();
  let askTimer = null;
  const key = r => `${r.path}\0${r.mtime}\0${r.size}`;
  async function ask(r) {
    const k = key(r);
    if (known.has(k)) return known.get(k);
    const p = sourceAction('storage', 'mediaInfo', { path: r.path }, () => {}).then(v => {
      const failed = !v;
      known.set(k, v ||= { refuse: "Hunt couldn't read it" });
      if (failed || v.needs) setTimeout(() => known.delete(k), 15000); // back, or installed, by then
      return v;
    });
    known.set(k, p);
    if (known.size > 300) known.delete(known.keys().next().value);
    return p;
  }
  const info = r => { const v = known.get(key(r)); return v && !v.then ? v : null; };
  const picture = v => [v.duration && (v.width >= 3800 || v.height >= 3800) ? '4K' : '', v.width ? `${v.width} × ${v.height}` : ''].filter(Boolean).join(' · ');
  // the one reason nothing here can be done, when every preset gives it
  const refusal = v => v?.refuse || (v?.presets && IDS.every(p => v.presets[p].refuse) ? v.presets.smaller.refuse : '');
  function facts(r) {
    if (!media(r) || Hunt.sourceData.storage?.demo) return '';
    const v = info(r);
    if (!v) {
      if (!known.has(key(r))) { clearTimeout(askTimer); askTimer = setTimeout(() => ask(r).then(() => HuntLarge.repaint()), 160); }
      return '<dt>Details</dt><dd class="cx-wait"></dd>';
    }
    if (!v.codec) return '';
    const row = (t, d) => d ? `<dt>${t}</dt><dd>${esc(d)}</dd>` : '';
    return row('Length', v.duration ? clock(v.duration) : '') + row('Picture', v.width ? picture(v) + (v.fps ? ` · ${Math.round(v.fps)} fps` : '') : '')
      + row('Format', [v.codec, v.hdr, v.bitrate ? (v.bitrate >= 1e6 ? `${(v.bitrate / 1e6).toFixed(v.bitrate < 1e7 ? 1 : 0)} Mbps` : `${Math.round(v.bitrate / 1000)} kbps`) : ''].filter(Boolean).join(' · '))
      + row('Sound', v.audio ? `${v.audioCodec || ''}${v.audio > 1 ? ` · ${v.audio} tracks` : ''}${v.subtitles ? ` · ${v.subtitles} subtitles` : ''}` : '');
  }
  function action(r, off) {
    if (!media(r) || r.lock || r.shared) return ''; // the panel says why
    if (off) return `<button class="st-go" ${off}>${icon(SHRINK)}Compress…</button>`;
    const j = jobOf(r.path), v = info(r), why = refusal(v);
    if (j) return `<button class="st-go" disabled>${j.state === 'done' ? 'Compressed: choose above' : 'In the queue'}</button>`;
    if (v?.needs === 'ffmpeg') return `<div class="cx-ff"><p>macOS can't open this kind of video. With ffmpeg installed, Hunt can compress it.</p><button class="ehero-hint" onclick="copyText('brew install ffmpeg', 'Command')" title="Click to copy"><code>brew install ffmpeg</code></button></div>`;
    return `<button class="st-go" data-cx="open" ${!v || why ? 'disabled' : ''}>${icon(SHRINK)}Compress…</button>${why ? `<p class="lf-why cx-why">Can't compress it: ${esc(why)}.</p>` : ''}`;
  }
  const bulk = (rows, off) => { const n = rows.filter(r => media(r) && !r.lock && !r.shared && !jobOf(r.path)).length; return n ? `<button class="st-go cx-bulk" data-cx="bulk" ${off}>${icon(SHRINK)}Compress ${n}…</button>` : ''; };
  const tag = r => { const j = jobOf(r.path); return j ? `<em class="cx-tag">${j.state === 'done' ? 'Compressed' : j.state === 'waiting' ? 'Waiting' : `${Math.round(j.progress * 100)}%`}</em>` : ''; };

  // ── the queue, above the list ──
  function queue() {
    const all = jobs();
    if (!all.length) return '';
    const run = all.filter(active), saved = all.filter(j => ['done', 'kept', 'replaced'].includes(j.state)).reduce((a, j) => a + j.size - j.made, 0), over = all.some(j => !active(j) && j.state !== 'done');
    const order = j => j.state === 'done' ? 0 : ['working', 'checking'].includes(j.state) ? 1 : j.state === 'waiting' ? 2 : 3;
    return `<section class="st-list cx-queue" aria-label="Compressing"><div class="st-list-head lf-head"><span>${run.length ? `Compressing ${run.length} file${run.length === 1 ? '' : 's'}` : 'Compressed'}</span>${over ? '<button class="hbtn ghost" data-cx="clear">Clear finished</button>' : ''}${saved > 0 ? `<b>${fmtBytes(saved)} smaller</b>` : ''}</div>
      <div class="cx-jobs">${[...all].sort((a, b) => order(a) - order(b) || a.id - b.id).map(job).join('')}</div></section>`;
  }
  function job(j) {
    const name = PRESETS[j.preset]?.video[0] || '', busy = active(j), b = (c, label, cls = '', tip = '') => `<button class="${cls || 'hbtn'}" data-cx="${c}" data-id="${j.id}" ${tip ? `title="${tip}"` : ''}>${label}</button>`;
    const say = {
      waiting: `${name} · waiting its turn`, working: `${name} · ${Math.round(j.progress * 100)}%${j.left != null ? ` · ${left(j.left)}` : ''}`, checking: 'Checking it against the original',
      done: `${fmtBytes(j.size)} → <b>${fmtBytes(j.made)}</b> · ${pct(j.size, j.made)}% smaller`, kept: `Kept both · ${esc((j.out || '').split('/').pop())}`,
      replaced: `Replaced · ${fmtBytes(j.freed)} comes back when you empty the Trash`, skipped: esc(j.note), failed: esc(j.note), cancelled: esc(j.note || 'Cancelled. The original is untouched'),
    }[j.state];
    return `<div class="cx-job cx-${j.state}" data-key="job-${j.id}"><span class="cx-dot" aria-hidden="true"></span>
      <div class="cx-t"><b title="${esc(j.path)}">${esc(j.name)}</b><span role="status">${say}</span>${j.lost?.length ? `<span class="cx-lost">Not carried over: ${esc(j.lost.join(', '))}</span>` : ''}
        ${j.state === 'working' || j.state === 'checking' ? `<i class="cx-bar${j.state === 'checking' ? ' check' : ''}" role="progressbar" aria-valuenow="${Math.round(j.progress * 100)}" aria-valuemin="0" aria-valuemax="100"><i style="width:${(j.state === 'checking' ? 100 : j.progress * 100).toFixed(1)}%"></i></i>` : ''}</div>
      <div class="cx-btns">${busy ? b('cancel', 'Cancel') : j.state === 'done' ? b('look', 'Compare', 'hbtn ghost', 'Both in Quick Look: flip with the arrows') + b('discard', 'Discard', 'hbtn ghost', 'The compressed copy goes to the Trash') + b('keep', 'Keep both') + b('replace', 'Replace original', 'st-go', 'The original goes to the Trash and the new file takes its name')
        : ['kept', 'replaced'].includes(j.state) ? b('reveal', 'Show in Finder', 'hbtn ghost') : ''}</div></div>`;
  }
  const badge = () => { const run = jobs().filter(active), done = jobs().filter(j => j.state === 'done').length; const w = run.find(j => j.state !== 'waiting'); return run.length ? `${w ? Math.round(w.progress * 100) + '%' : '…'}` : done ? `${done} ready` : ''; };

  const pending = new Set();
  async function choose(id, choice) {
    if (pending.has(id)) return; // a second click while the first is on its way
    pending.add(id);
    try {
      const j = jobs().find(x => x.id === id);
      if (choice === 'replace' && !await confirmDialog('Replace the original?', `${j.name} (${fmtBytes(j.size)}) goes to the Trash, and the compressed file takes its name. Until you empty the Trash you can bring it back.${j.lost?.length ? ` Not carried over: ${j.lost.join(', ')}.` : ''}`, 'Replace original', null, true)) return;
      if (choice === 'look' || choice === 'reveal') return void await sourceAction('storage', choice === 'look' ? 'compressLook' : 'compressReveal', { id });
      await sourceAction('storage', 'compressChoose', { id, choice });
    } finally { pending.delete(id); }
  }

  // ── the sheet ──
  function open(rows) {
    rows = rows.filter(r => media(r) && !r.lock && !r.shared && !jobOf(r.path));
    if (!rows.length || sheetOpen()) return;
    const one = rows.length === 1 ? rows[0] : null, sheet = crypto.getRandomValues(new Uint32Array(3)).join('').slice(0, 30), back = document.activeElement;
    let split = 50, preset = 'same', closed = false, starting = false;
    try { preset = PRESETS[localStorage.getItem('hunt:compress-preset')] ? localStorage.getItem('hunt:compress-preset') : 'same'; } catch {}
    const infos = new Map(), tries = new Map(); // path+preset → { busy } | { size, … } | { error }
    const tk = (r, p) => `${r.path}\0${p}`, was = rows.reduce((a, r) => a + r.size, 0);
    const why = (r, p) => { const v = infos.get(r.path); return v && (v.refuse || v.presets?.[p]?.refuse) || ''; };
    const fits = p => rows.filter(r => infos.has(r.path) && !why(r, p) && tries.get(tk(r, p))?.worth !== false && !tries.get(tk(r, p))?.error);
    const ov = document.createElement('div');
    ov.className = 'st-review-ov';
    ov.innerHTML = `<div class="st-review cx-sheet" role="dialog" aria-modal="true" aria-label="Compress"><div class="cx-in"></div></div>`;
    const box = ov.querySelector('.cx-in');
    const close = () => { if (closed) return; closed = true; document.removeEventListener('keydown', onKey, true); ov.classList.remove('in'); setTimeout(() => ov.remove(), 200); sourceAction('storage', 'mediaDone', { sheet }, () => {}); back?.focus?.({ preventScroll: true }); };
    const onKey = e => {
      if (e.key === 'Tab') { // focus stays in the sheet
        const all = [...box.querySelectorAll('input:checked, input[type=range], button:not(:disabled)')], i = all.indexOf(document.activeElement);
        e.preventDefault(); all.at((i + (e.shiftKey ? -1 : 1)) % all.length)?.focus();
      } else if (e.key === 'Escape') { e.stopPropagation(); close(); } else if (e.key === 'Enter' && !e.target.closest?.('button')) { e.preventDefault(); go(); }
    };

    const total = p => { const f = fits(p), t = f.map(r => tries.get(tk(r, p))); return { n: f.length, was: f.reduce((a, r) => a + r.size, 0), now: t.reduce((a, x) => a + (x?.size || 0), 0), ready: t.length > 0 && t.every(x => x?.size) }; };
    function options() {
      const kind = one ? one.kind : rows.every(r => r.kind === rows[0].kind) ? rows[0].kind : 'video';
      return IDS.map(p => {
        const [name, text] = PRESETS[p][kind], t = total(p), x = one && tries.get(tk(one, p)), no = one && (why(one, p) || x?.error), poor = one && x?.worth === false;
        const size = no || poor ? '' : t.ready ? `<b>${x?.exact ? '' : 'about '}${fmtBytes(t.now)}</b><em>${pct(t.was, t.now)}% smaller</em>` : one || p === preset ? '<i class="cx-wait"></i>' : '';
        return `<label class="cx-opt${p === preset ? ' on' : ''}${no || poor ? ' no' : ''}"><input type="radio" name="cxPreset" value="${p}" ${p === preset ? 'checked' : ''}><span class="cx-ot"><b>${name}</b><span>${no ? esc(no) : poor ? 'Hardly any smaller: this file is already well compressed' : text}</span></span><span class="cx-os">${size}</span></label>`;
      }).join('');
    }
    function viewer() {
      const x = tries.get(tk(one, preset)), v = infos.get(one.path);
      if (one.kind === 'audio') return '';
      const no = why(one, preset) || x?.error;
      return `<div class="cx-view${x?.before ? ' ready' : ''}" style="--x:${split}%">
        ${x?.before ? `<img alt="The original" src="${x.before}"><img alt="Compressed" class="cx-after" src="${x.after}"><span class="cx-l">Original</span><span class="cx-r">${PRESETS[preset][one.kind][0]}</span><i class="cx-line"></i><input type="range" min="0" max="100" value="${split}" aria-label="Compare the original with the compressed one">`
    : no ? `<p>${esc(no)}</p>` : `<p><span class="un-spin"></span>${v ? (one.kind === 'video' ? 'Trying a few seconds of it' : 'Trying it') : 'Reading the file'}</p>`}</div>`;
    }
    function files() {
      return `<div class="st-plan cx-files"><ul>${rows.map(r => {
        const no = why(r, preset) || tries.get(tk(r, preset))?.error || (tries.get(tk(r, preset))?.worth === false ? 'Already well compressed' : ''), x = tries.get(tk(r, preset));
        return `<li class="${no ? 'no' : ''}" data-key="${esc(r.path)}"><span class="dp-rv"><b title="${esc(r.path)}">${esc(r.name)}</b>${no ? `<em>Skipped: ${esc(no)}</em>` : ''}</span><b class="dp-sz">${fmtBytes(r.size)}${!no && x?.size ? ` → ${fmtBytes(x.size)}` : !no && x?.busy ? ' <i class="cx-wait"></i>' : ''}</b></li>`;
      }).join('')}</ul></div>`;
    }
    function paint() {
      if (closed) return;
      const v = one && infos.get(one.path), t = total(preset), x = one && tries.get(tk(one, preset));
      // several files: whose warning it is, or how many share it
      const says = new Map();
      for (const r of one ? [one] : fits(preset)) for (const w of [...infos.get(r.path)?.presets?.[preset]?.warn || [], ...(tries.get(tk(r, preset))?.lost || []).map(l => `Not carried over: ${l}`)]) says.set(w, [...says.get(w) || [], r.name]);
      const warn = [...says].map(([w, names]) => one ? w : `${names.length > 1 ? `${names.length} files` : names[0]}: ${w}`);
      const sub = one ? [fmtBytes(one.size), v?.codec, v && picture(v), v?.hdr, v?.duration && clock(v.duration)].filter(Boolean).join(' · ') : `${fmtBytes(was)} together, one at a time`;
      const can = t.n > 0 && infos.size === rows.length && !starting, gain = t.was - t.now;
      const focus = document.activeElement;
      box.html = `<div class="un-rv-head cx-head"><span class="un-ico un-ico-none">${icon(SHRINK, 22)}</span><div><h3>${one ? 'Compress' : `Compress ${rows.length} files`}</h3><span title="${esc(one?.path || '')}">${one ? esc(one.name) : ''}</span></div><small>${esc(sub)}</small></div>
        ${one ? viewer() : files()}
        <div class="cx-opts" role="radiogroup" aria-label="How small">${options()}</div>
        ${warn.length ? `<ul class="cx-warn">${warn.slice(0, 5).map(w => `<li>${esc(w)}</li>`).join('')}</ul>` : ''}
        <div class="st-review-btns"><p class="st-fine cx-promise">${v?.engine === 'ffmpeg' ? 'Uses the ffmpeg on this Mac. ' : ''}${one?.kind === 'image' ? 'Dates, places and colours are' : one?.kind === 'audio' ? 'Dates, titles and channels are' : 'Dates, sound and details are'} kept. You get a new file beside the original, which stays until you say so.</p>
          <button class="hbtn" data-sh="close">Cancel</button><button class="st-go" data-sh="go" ${can ? '' : 'disabled'}>${starting ? 'Adding…' : `Compress${t.ready && gain > 0 ? ` · save ${x?.exact ? '' : 'about '}${fmtBytes(gain)}` : ''}`}</button></div>`;
      if (box.contains(focus) && document.activeElement !== focus) focus.focus({ preventScroll: true }); // a repaint blurs what it changes
    }
    // measure what's picked first, then (one file) the rest, so switching is instant
    let turn = 0;
    async function measure() {
      const n = ++turn;
      const list = one ? [preset, ...IDS.filter(p => p !== preset)].map(p => [one, p]) : rows.map(r => [r, preset]);
      // what each one is before any sample: Compress waits for this, so no file is left out unsaid
      for (const r of rows) {
        if (!infos.has(r.path)) { infos.set(r.path, await ask(r)); paint(); }
        if (closed || n !== turn) return;
      }
      for (const [r, p] of list) {
        if (closed || n !== turn) return;
        const k = tk(r, p);
        if (tries.has(k) || why(r, p)) continue;
        tries.set(k, { busy: true }); paint();
        let error = '';
        const x = await sourceAction('storage', 'mediaTry', { path: r.path, preset: p, sheet }, m => { error = m; });
        tries.set(k, x || { error: error || "Hunt couldn't try it" });
        paint();
      }
    }
    async function go() {
      const f = fits(preset);
      if (!f.length || infos.size < rows.length || starting || closed) return;
      starting = true; paint();
      const r = await sourceAction('storage', 'compress', { items: f.map(x => ({ path: x.path, preset, estimate: tries.get(tk(x, preset))?.size || 0 })) });
      starting = false;
      if (!r) return paint();
      if (r.refused.length) showToast(r.refused.length === 1 ? r.refused[0].error : `${r.refused.length} files were skipped: ${r.refused[0].error}`, 'warn');
      if (r.added.length) { try { localStorage.setItem('hunt:compress-preset', preset); } catch {} HuntLarge.unpick?.(); close(); window.scrollStarts?.(); window.scrollTo({ top: 0, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' }); } else paint();
    }
    ov.addEventListener('click', e => { const a = e.target.closest('[data-sh]')?.dataset.sh; if (e.target === ov || a === 'close') close(); else if (a === 'go') go(); });
    ov.addEventListener('change', e => { if (e.target.name === 'cxPreset') { preset = e.target.value; paint(); measure(); } });
    ov.addEventListener('input', e => { if (e.target.type === 'range') { split = e.target.value; e.target.parentNode.style.setProperty('--x', split + '%'); } });
    document.addEventListener('keydown', onKey, true);
    document.body.appendChild(ov);
    paint();
    requestAnimationFrame(() => { ov.classList.add('in'); ov.querySelector('input[name=cxPreset]:checked')?.focus({ preventScroll: true }); });
    measure();
  }

  window.HuntCompress = {
    facts, action, bulk, tag, queue, badge, open,
    click(e, current, picked) {
      const b = e.target.closest('[data-cx]');
      if (!b) return false;
      const { cx, id } = b.dataset;
      if (cx === 'open') current && open([current]);
      else if (cx === 'bulk') open(picked);
      else choose(Number(id || 0), cx);
      return true;
    },
  };
})();
