// Gallery stills retained for the legacy README capture entry point.
import {copyFile, mkdtemp, rename, rm, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';

const ready = {
  home: '#homeView .hcard', servers: '#tableBody .port-link', sessions: '#sessionsView tr[data-key]',
  containers: '#containersView tr[data-key]', apps: '#appsView .app-twisty', coding: '#codingView tr[data-key]',
  machines: '#machinesView .mcard', storage: '#stList .st-row, #storageView .st-row[data-path]', jobs: '#jobsView tr[data-key]',
};

const build = '.st-item:has([data-pick="build:2"])';

export async function gallery({cdp, js, png, root, tmp, signal}) {
  const names = [];
  const q = selector => 'document.querySelector(' + JSON.stringify(selector) + ')';
  async function until(condition, label) {
    for (let i = 0; i < 200; i++) {
      if (await js(condition)) return;
      await sleep(100, undefined, { signal });
    }
    throw Error('Demo never reached ' + label);
  }
  const visible = sel => until(q(sel) + '?.getBoundingClientRect().height > 0', sel);
  async function click(sel) { await visible(sel); await js(q(sel) + '.click()'); }
  async function tab(id) {
    await click('#tabs [data-tab="' + id + '"]');
    await visible(ready[id]);
    await js('window.scrollTo(0,0)');
  }
  async function settle() {
    await js(`(async () => {
      await document.fonts.ready;
      await Promise.all([...document.images].filter(i => i.offsetWidth && i.src).map(i => i.decode().catch(() => {})));
      await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    })()`);
  }
  async function still(name) {
    await settle();
    const file = name + '.png';
    await writeFile(join(tmp, file), await png());
    names.push(file);
  }
  await cdp('Emulation.setDeviceMetricsOverride', {width:1440, height:900, deviceScaleFactor:1, mobile:false});
  await js('(' + galleryChrome + ')()');
  await tab('home');
  await still('home');
  await js("applyAppearance('light', 'hunt')");
  await still('hero');
  await js("applyAppearance('dark', 'hunt')");
  await js('Onboarding.open(currentSettings)');
  await visible('.ob-ready');
  await still('onboarding');
  await click('.ob-skip');
  await until("!document.querySelector('#onboarding')", 'dismissed onboarding');

  for (const [id, name] of Object.entries({ servers:'ports', sessions:'sessions', coding:'agents', apps:'apps',
    jobs:'jobs', machines:'machines', containers:'containers' })) {
    await tab(id);
    await still(name);
  }
  await js("DevDockViews.containers.setMode('k8s')");
  const pod = 'api-7c9d5-x2k4p';
  await visible('[data-kname="' + pod + '"]');
  await js("DevDockViews.containers.openDetail('pods'," + JSON.stringify(pod) + ",'logs')");
  await until(q('.k8s-pre') + "?.textContent.includes('/api/orders/')", 'seeded pod logs');
  await still('k8s-logs');
  await js("DevDockViews.containers.closeDetail(); DevDockViews.containers.setKind('jobs')");
  await visible('[data-kname="db-migrate-29881"]');
  await still('k8s-jobs');
  await js("DevDockViews.containers.pickContext()");
  await js(`[...document.querySelectorAll('.ssel-pop [role=option]')].find(e => e.textContent.trim() === 'demo-error-auth')
    .dispatchEvent(new MouseEvent('mousedown', { bubbles:true }))`);
  await until("document.body.innerText.includes(\"Couldn't sign in to demo-error-auth\")", 'demo sign-in error');
  await still('k8s-error');
  await tab('storage');
  await still('storage');
  await click('[data-act="pane"][data-v="clean"]');
  await click('[data-act="group"][data-v="builds"]');
  await visible(build);
  await still('storage-clean');

  await js("document.documentElement.classList.remove('app'); document.querySelector('#galleryStyle').remove()");
  const docs = join(root, 'docs');
  const stage = await mkdtemp(join(docs, '.trailer-'));
  try {
    for (const file of names) await copyFile(join(tmp, file), join(stage, file));
    for (const file of names) await rename(join(stage, file), join(docs, file));
  } finally {
    await rm(stage, {recursive:true, force:true});
  }
}

function galleryChrome() {
  const style = document.createElement('style');
  style.id = 'galleryStyle';
  style.textContent = `
    *, *::before, *::after { animation: none !important; transition: none !important; scroll-behavior:auto !important; caret-color:transparent !important }
    html.app .titlebar { display:flex; align-items:center; justify-content:center; gap:6px; font:600 13px system-ui; color:var(--text-muted) }
    .titlebar img { border-radius:4px }
    .titlebar i { position:absolute; left:16px; top:13px; width:12px; height:12px; background:#ed7068; border-radius:50%; box-shadow:20px 0 #e6bd60,40px 0 #65ba80 }
    html:not(.app) .titlebar { display:none }
  `;
  document.head.append(style);
  document.querySelector('.titlebar').innerHTML = '<i></i><img src="/lock/icon.png" width="18" height="18" alt="">Hunt';
  document.documentElement.classList.add('app');
}
