// The dashboard in headless Chrome with a profile of its own: script errors, and a picture of each part.
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const sleep = ms => new Promise(r => setTimeout(r, ms));

export async function openPage(link, out) {
  const bin = ['/usr/bin/google-chrome', 'C:/Program Files/Google/Chrome/Application/chrome.exe', 'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe'].find(existsSync);
  if (!bin) throw new Error('No Chrome here');
  const profile = mkdtempSync(join(tmpdir(), 'hunt-chrome-'));
  const chrome = spawn(bin, ['--headless=new', '--remote-debugging-port=0', '--no-first-run', `--user-data-dir=${profile}`, '--window-size=1400,900', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
  const socket = await new Promise((ok, no) => {
    let s = '';
    chrome.stderr.on('data', d => { s += d; const m = s.match(/ws:\/\/\S+/); if (m) ok(m[0]); });
    chrome.on('exit', () => no(new Error(`Chrome ended: ${s}`)));
  });
  const target = (await (await fetch(`http://${new URL(socket).host}/json`)).json()).find(t => t.type === 'page');
  const cdp = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise(r => { cdp.onopen = r; });
  const waiting = new Map(), errors = [];
  let id = 0;
  cdp.onmessage = e => {
    const m = JSON.parse(e.data);
    if (m.id) waiting.get(m.id)(m.result);
    else if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
  };
  const send = (method, params = {}) => new Promise(r => { waiting.set(++id, r); cdp.send(JSON.stringify({ id, method, params })); });
  const run = async expression => (await send('Runtime.evaluate', { expression, returnByValue: true }))?.result?.value;
  const picture = async name => writeFileSync(join(out, `${name}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  const click = async (selector, ms = 700) => { await run(`document.querySelector(${JSON.stringify(selector)})?.click()`); await sleep(ms); };
  await send('Runtime.enable');
  await send('Page.enable');
  // anything the page asks for that this system refuses comes up as a toast
  const refused = setInterval(async () => { if (await run(`document.body?.innerText.includes('Not available on this system')`) && !errors.includes('asked for something hidden')) errors.push('asked for something hidden'); }, 400);
  await send('Page.navigate', { url: link });
  await sleep(4000);
  // a key as the keyboard sends it; `mods` are ctrl, shift, alt
  const key = async (k, code, ...mods) => {
    const modifiers = mods.reduce((n, m) => n + { alt: 1, ctrl: 2, shift: 8 }[m], 0), text = k === 'Enter' ? '\r' : k.length === 1 && !mods.includes('ctrl') ? k : undefined;
    const e = { key: k, code: k === 'Enter' || k === '.' ? { Enter: 'Enter', '.': 'Period' }[k] : `Key${k.toUpperCase()}`, windowsVirtualKeyCode: code, modifiers };
    await send('Input.dispatchKeyEvent', { type: text ? 'keyDown' : 'rawKeyDown', ...e, ...(text && { text }) });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', ...e });
    await sleep(300);
  };
  return {
    run, click, picture, key, errors, type: text => send('Input.insertText', { text }),
    async tour() {
      for (const n of ['welcome', 'tabs', 'done']) { await picture(`onboarding-${n}`); await click('.ob-next', 1500); }
      await click('#tabs [data-tab="home"]', 3000);
      await picture('home');
      for (const m of await run(`[...document.querySelectorAll('#homeView .hvital[data-metric]')].map(t => t.dataset.metric)`) ?? []) {
        await click(`#homeView .hvital[data-metric="${m}"]`, 5000);
        await picture(`home-${m}`);
      }
      await send('Input.dispatchKeyEvent', { type: 'keyDown', key: '2', code: 'Digit2', modifiers: 2 }); // Ctrl 2
      await sleep(1500);
      await picture('ports');
      const ports = await run(`[...document.querySelectorAll('#tableBody tr[data-key]')].map(r => r.innerText)`) ?? [];
      await click('#tableBody .actions-trigger', 400);
      await picture('ports-menu');
      const focused = [];
      for (let i = 0; i < 3; i++) {
        await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'ArrowDown', code: 'ArrowDown' });
        focused.push(await run(`document.activeElement.closest('.actions-menu') ? document.activeElement.innerText.trim() : ''`));
      }
      await run('closeAllMenus()');
      await run(`huntCommand('settings')`);
      await sleep(1500);
      await picture('settings');
      await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'ArrowDown', code: 'ArrowDown' });
      const outline = await run(`document.activeElement.matches('#settingsNav button.active')`);
      const tabs = await run(`[...document.querySelectorAll('#tabs [data-tab]')].map(b => b.dataset.tab)`) ?? [];
      await run('document.querySelector("#settingsModal").style.display = "none"');
      await run(`fetch('/api/settings', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: '{"hiddenTabs":[]}' }); Hunt.applyTabs([])`); // Jobs starts turned off
      await sleep(3000);
      const text = {};
      for (const t of tabs.filter(t => t !== 'home' && t !== 'servers')) {
        await click(`#tabs [data-tab="${t}"]`, 2500);
        await picture(t);
        text[t] = await run(`document.querySelector('#${t}View').innerText`) ?? '';
      }
      return { tabs, text, ports, errors, arrows: outline && focused.every(Boolean) && new Set(focused).size === 3 };
    },
    async close() {
      clearInterval(refused);
      cdp.close();
      const gone = new Promise(r => { chrome.removeAllListeners('exit'); chrome.on('exit', r); });
      chrome.kill();
      await gone;
      await sleep(500);
      try { rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); } catch {} // Chrome's helpers may hold a file on Windows
    },
  };
}
