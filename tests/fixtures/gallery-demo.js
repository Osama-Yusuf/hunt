// Made-up items for the shared gallery: every state it can show. Used by tests/gallery.test.js, and by hand:
// paste this file in the page's console, then GalleryDemo.open()
(function (g) {
  const wait = (ms, signal) => new Promise((ok, no) => {
    const t = setTimeout(ok, ms);
    signal?.addEventListener('abort', () => { clearTimeout(t); no(signal.reason); });
  });
  const ic = p => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${p}</svg>`;
  const I = {
    broom: ic('<path d="M19 4l-7 8M9 11l5 4-3 6H4c2-2 3-6 5-10z"/>'), box: ic('<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9"/>'),
    globe: ic('<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c5 5 5 13 0 18M12 3c-5 5-5 13 0 18"/>'), copy: ic('<path d="M4 7h16v12H4zM4 7l2-3h12l2 3M9 12h6"/>'),
    moon: ic('<path d="M20 14A8 8 0 1 1 10 4a7 7 0 0 0 10 10z"/>'),
  };
  const categories = [
    { id: 'clean', name: 'Clean up', blurb: 'Win back space without thinking about it.', icon: I.broom },
    { id: 'watch', name: 'Keep watch', blurb: 'Hear about it before anyone else does.', icon: I.globe },
    { id: 'safe', name: 'Back up', icon: I.copy },
  ];
  const items = [
    { id: 'folder', name: 'Clean a folder', blurb: 'Old files go to the Trash on your schedule.', category: 'clean', icon: I.broom, tint: '#ec7a58', tags: ['Any folder', 'Trash'] },
    { id: 'slow', name: 'Slow set up', blurb: 'Pulls for a while. Cancel it.', category: 'clean', icon: I.box, tint: '#3b82f6', tags: ['docker'] },
    { id: 'bad', name: 'Fails at the end', blurb: 'Shows what went wrong and offers a retry.', category: 'clean', icon: I.box, tint: '#ef4444' },
    { id: 'on', name: 'Already set up', blurb: 'Open it to change or remove it.', category: 'clean', icon: I.moon, tint: '#14b8a6', installed: true },
    { id: 'long', name: 'A name that goes on for much longer than any sensible name should', blurb: 'And a description that also does not know when to stop, so it wraps, and then it wraps again.', category: 'clean', icon: '', badge: 'New' },
    { id: 'site', name: 'Is my site up?', blurb: 'A check every few minutes, a notification when it fails.', category: 'watch', icon: I.globe, tint: '#22c55e', tags: ['http', 'uptime'] },
    { id: 'cert', name: 'Certificate expiry', blurb: 'Two weeks of warning.', category: 'watch', icon: I.moon, tint: '#000000', tags: ['tls'] },
    { id: 'broken', name: 'Cannot load', blurb: 'Its page fails to open.', category: 'watch', icon: I.globe },
    { id: 'docs', name: 'Back up a folder', blurb: 'A copy somewhere safe, every night.', category: 'safe', icon: I.copy, tint: '#f59e0b' },
  ];
  let shop;
  g.GalleryDemo = {
    open(o) { shop = g.HuntGallery.open({ ...g.GalleryDemo, ...o }); },
    title: 'Demo', items, categories, featured: ['folder', 'site', 'docs'],
    async onPick(item) {
      if (item.id === 'broken') { await wait(400); throw new Error('Could not read the recipe'); }
      if (item.id === 'slow') await wait(700);
      return {
        html: `<div class="gal-fields"><label class="gal-field">Folder<input name="dir" value="~/Downloads" required></label><label class="gal-field">Older than<select name="days"><option>30 days</option><option>90 days</option></select></label></div>
          <section class="gal-sec"><h4>What it runs</h4><pre class="gal-code"></pre></section>`,
        note: 'Runs every Sunday at 10:00', primary: { label: item.installed ? 'Save' : 'Create job', async run(form, progress, signal) {
          const slow = item.id === 'slow' ? 8 : 1;
          progress('Checking the folder'); await wait(300 * slow, signal);
          for (let i = 0; i <= 10; i++) { progress(`Downloading ${i * 10}%`, i / 10); await wait(60 * slow, signal); }
          progress('Loading it', 1); await wait(300 * slow, signal);
          if (item.id === 'bad') throw new Error('launchctl bootstrap failed: 5: Input/output error\nThe plist was removed again. Nothing was left behind.');
          items.find(i => i.id === item.id).installed = true;
          shop?.update({ items });
          return { title: 'It’s on the schedule', text: 'Next run: Sunday at 10:00.', actions: [{ label: 'Show in Jobs', run: () => g.HuntGallery.close() }],
            ...(item.id === 'site' && { main: { label: 'Open', href: 'https://example.com' } }) };
        } },
        actions: [{ label: 'Try it', run: async (f, ui) => { await wait(300); ui.note('Would move 214 items'); } }].concat(item.installed ? [{ label: 'Remove', danger: true, run: () => { throw new Error('Not in the demo'); } }] : []),
        mount(form, ui) {
          const paint = () => { form.querySelector('.gal-code').textContent = `clean ${form.dir.value} --older ${form.days.value}`; ui.ready(form.dir.value.trim() ? '' : 'Pick a folder'); };
          form.addEventListener('input', paint); paint();
        },
      };
    },
  };
})(typeof window !== 'undefined' ? window : globalThis);
