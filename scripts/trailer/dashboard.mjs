// Capture the real dashboard before composing the film. Geometry stays in CSS pixels.
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const ready = {
  home: '#homeView .hcard', servers: '#tableBody .port-link', sessions: '#sessionsView tr[data-key]',
  containers: '#containersView tr[data-key]', apps: '#appsView .app-twisty', coding: '#codingView tr[data-key]',
  machines: '#machinesView .mcard', storage: '#stList .st-row, #storageView .st-row[data-path]', jobs: '#jobsView tr[data-key]',
};

const row = '#tableBody tr[data-key="41388:3000"]';
const session = '#sessionsView tr[data-key="tmux:storefront"]';
const cpu = '#homeView .hcard:has([data-key="41388:"])';
const memory = '#homeView .hcard:has([data-key="41530:"])';
const waiting = '#homeView .hcard.sev-needs-you';
const build = '.st-item:has([data-pick="build:2"])';
const machine = '.mcard.online[onclick*="b2c3d4e5f6a1"]';
const field = '#searchInput';
export const SOURCE = { width: 1080, height: 620 };

// The server normally advances the fixture's epoch on every push. Rebase the same
// seed once and use the dashboard's normal data handlers for fixed ages and graphs.
export const EPOCH = Date.UTC(2026, 11, 7, 12);
export function fixedSeed(key, value) {
  if (typeof value === 'string') return value.replaceAll('/HOME', '/Users/demo');
  if (['start', 'finishedAt'].includes(key) && Math.abs(value * 1000 - 4e12) < 1e11)
    return (value * 1000 - 4e12 + EPOCH) / 1000;
  if (typeof value === 'number' && Math.abs(value - 4e12) < 1e11) return value - 4e12 + EPOCH;
  return value;
}

function freezeDemo(seed, epoch, home) {
  if (!DevDock.sourceData.storage?.demo || !DevDock.sourceData.k8s?.demo || currentSettings.home !== home)
    throw Error('Expected the isolated Hunt demo');
  ws.onmessage = null;
  const RealDate = Date;
  window.Date = class extends RealDate {
    constructor(...values) { super(...(values.length ? values : [epoch])); }
    static now() { return epoch; }
  };
  // Source actions such as Storage tree/clean still come from the demo server.
  const json = Response.prototype.json;
  Response.prototype.json = async function () {
    const body = await json.call(this);
    if (body && this.url.endsWith('/api/sources/k8s/fetch')) body.at = epoch;
    return JSON.parse(JSON.stringify(body).replaceAll(home, '/Users/demo'));
  };
  currentSettings.home = '/Users/demo';
  DevDock.applyTabs([]);
  const ports = seed.ports.map(p => {
    const def = allPorts.find(row => row.pid === p.pid && row.port === p.port);
    if (!def) throw Error('Seed and demo binary disagree on port ' + p.port);
    return { ...p, runtimeName: def.runtimeName, runtimeColor: def.runtimeColor, runtimeIcon: def.runtimeIcon, health: p._health };
  });
  handlePortsData({ ports, transient: seed.transient }, false);
  for (const id of ['home', 'sessions', 'coding', 'machines', 'containers', 'apps', 'storage', 'jobs']) {
    handleSourceData({ id, data: { ...DevDock.sourceData[id], ...seed[id] } });
  }
  setTheme('dark');
  document.querySelectorAll('.toast').forEach(el => el.remove());
  const style = document.createElement('style');
  style.textContent = `
    *, *::before, *::after { animation: none !important; transition: none !important; scroll-behavior:auto !important; caret-color:transparent !important }
    html.app .titlebar { display:flex; align-items:center; justify-content:center; gap:6px; font:600 13px system-ui; color:var(--text-muted) }
    .titlebar img { border-radius:4px }
    .titlebar i { position:absolute; left:16px; top:13px; width:12px; height:12px; background:#ed7068; border-radius:50%; box-shadow:20px 0 #e6bd60,40px 0 #65ba80 }
    html:not(.app) .titlebar { display:none }
    html.film #tableBody .br, html.film #tableBody .path-chip { flex-shrink:0 }
    html.film #stClean { max-width:680px; margin-inline:auto }
    html.film #searchInput:focus { color:#85e3d3 }
    html.film #termModal .term-modal { width:740px; height:300px }
    html.film .xterm-cursor-layer, html.film .xterm-cursor { visibility:hidden !important }
  `;
  document.head.append(style);
  document.querySelector('.titlebar').innerHTML = '<i></i><img src="/lock/icon.png" width="18" height="18" alt="">Hunt';
  document.documentElement.classList.add('app');
  // Only the two illustrated actions get fixtures. Neither can reach a process or PTY.
  window.signalPort = async (action, pid) => {
    if (action !== 'kill' || String(pid) !== '41388') throw Error('Unexpected signal target');
    return new Response('{}', { status: 200 });
  };
  const toast = window.showToast;
  window.showToast = (message, ...args) => {
    toast(message, ...args);
    if (message === 'Stopped server 41388') {
      const el = [...document.querySelectorAll('.toast-success')].find(el => el.textContent === message);
      clearTimeout(el._timer); // Keep the real toast available until its plate has been collected.
    }
  };
  connection.send = msg => {
    if (msg.type === 'term-open') {
      if (msg.params.mux !== 'tmux' || msg.params.id !== 'storefront') throw Error('Unexpected terminal');
      term.options.cursorBlink = false;
      term.options.disableStdin = true;
      term.write('\x1b[38;5;79mstorefront\x1b[0m  \x1b[90mfeat/checkout\x1b[0m\r\n$ npm run dev\r\n\r\n  Local:   http://localhost:3000\r\n  Ready', () => { window.transcriptReady = true; });
    }
  };
}

export async function dashboard({ cdp, js, png, root, tmp, home, auth, signal }) {
  const plates = {}, stills = [];
  const metrics = (width, height, deviceScaleFactor) => cdp('Emulation.setDeviceMetricsOverride',
    { width, height, deviceScaleFactor, mobile: false });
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
    stills.push(file);
  }
  async function plate(name, selectors, words, scroll) {
    for (const sel of Object.values(selectors).flat()) await visible(sel);
    if (scroll) await js(q(scroll) + ".scrollIntoView({block:'center',behavior:'instant'})");
    await settle();
    const boxes = await js(`(() => {
      const out = {};
      for (const [key, selectors] of Object.entries(${JSON.stringify(selectors)})) {
        const rects = [selectors].flat().map(s => document.querySelector(s).getBoundingClientRect());
        const x = Math.min(...rects.map(r => r.left)), y = Math.min(...rects.map(r => r.top));
        out[key] = { x, y, w: Math.max(...rects.map(r => r.right)) - x, h: Math.max(...rects.map(r => r.bottom)) - y };
        const r = out[key];
        if (r.x < -1 || r.y < -1 || r.x+r.w > innerWidth+1 || r.y+r.h > innerHeight+1)
          throw Error('Outside viewport: ' + key + ' in ' + ${JSON.stringify(name)} + ' ' + JSON.stringify(r));
      }
      return out;
    })()`);
    for (const word of words) {
      if (!await js('document.body.innerText.toLowerCase().includes(' + JSON.stringify(word.toLowerCase()) + ')')) throw Error(name + ' missing ' + word);
    }
    plates[name] = { boxes, data: (await png()).toString('base64') };
  }

  await metrics(1440, 900, 1);
  await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
  await cdp('Emulation.setTimezoneOverride', { timezoneId: 'UTC' });
  await cdp('Page.navigate', { url: auth });
  await until("window.DevDock?.sourceData?.storage?.demo && typeof allPorts !== 'undefined' && allPorts.length === 8", 'demo fixtures');
  await js("sourceAction('k8s','probe',{})");
  await until("DevDock.sourceData.k8s?.demo", 'seeded Kubernetes contexts');
  const seed = JSON.parse(await readFile(join(root, 'src-tauri/src/demo.json'), 'utf8'), fixedSeed);
  await js('(' + freezeDemo + ')(' + [seed, EPOCH, home].map(x => JSON.stringify(x)).join(',') + ')');
  await js("document.querySelector('#dashboardHeader img[alt=Hunt]').decode()");
  await tab('home');
  await still('home');
  await js("setTheme('light')");
  await still('hero');
  await js("setTheme('dark')");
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

  await metrics(SOURCE.width, SOURCE.height, 2);
  await js("document.documentElement.classList.remove('app'); document.documentElement.classList.add('film')");
  await plate('storage', { focus:build }, ['mobile-api/target', '17.8 GB', 'cargo build'], build);
  await tab('machines');
  await plate('machine', { focus:machine }, ['Home NAS', 'Online'], machine);
  await tab('servers');
  await click('[data-g="session"]');
  await plate('ports', { field }, ['Claude Code', 'storefront']);
  await js(q(field) + '.focus()');
  for (let n = 0; n <= 4; n++) {
    if (n) await cdp('Input.insertText', { text: '3000'[n-1] });
    const selectors = { field };
    if (n === 4) {
      await until("document.querySelectorAll('#tableBody .port-link').length === 1", 'filtered port 3000');
      selectors.focus = ['#tableBody .group-name', row + ' .port-link', row + ' .br'];
    }
    await plate('input' + n, selectors, ['storefront', 'feat/checkout']);
  }
  await tab('sessions');
  const name = session + ' .link-btn[data-key="tmux:storefront"]';
  await plate('session', { focus:[name, session + ' .port-link'], name }, ['storefront', '3000'], session);
  await click(session + ' .actions-trigger');
  const open = '#floatingMenu.open button[data-key="tmux:storefront"]:first-child';
  await plate('menu', { crop:'#floatingMenu.open', open }, ['Open here']);
  await click(open);
  await until("window.transcriptReady && document.querySelector('#termTitle').innerText === 'tmux · storefront'", 'seeded terminal');
  await plate('terminal', { crop:'.term-modal' }, ['tmux · storefront']);
  await click('#termClose');
  await tab('home');
  await plate('memory', { focus:memory }, ['Memory leak', 'storybook'], memory);
  await plate('waiting', { focus:waiting }, ['payments', 'feat/payments', 'Jump to it'], waiting);
  const stop = cpu + ' .danger';
  await plate('cpu', { focus:cpu, stop }, ['Runaway CPU', '246'], cpu);
  await click(stop);
  await plate('confirm', { crop:'.confirm-modal', yes:'#confirmYes' }, ['Stop server 41388?']);
  await click('#confirmYes');
  await until("document.querySelector('.toast-success')?.innerText === 'Stopped server 41388'", 'Stop success');
  await plate('toast', { crop:'.toast-success' }, ['Stopped server 41388']);
  await js(`document.querySelector('.toast-success').remove();
    const d = DevDock.sourceData.home;
    handleSourceData({id:'home', data:{...d, items:d.items.filter(i => i.id !== 'cpu:p41388')}})`);
  await plate('stopped', { focus:memory }, ['Memory leak'], memory);
  const server = seed.ports.find(p => p.pid === '41388');
  return { plates, stills, owner:[String(server.port), server.launcher.cwd.split('/').pop(), server.branch] };
}
