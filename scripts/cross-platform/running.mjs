// Storage's Clean and a program that runs in the project, in the page, the same on Linux and Windows. Node closes a
// script once it has read it: only the folder it works in says that it needs the packages.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { openPage } from './browser.mjs';

const sleep = ms => new Promise(r => setTimeout(r, ms));
const until = async (what, ms = 20000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(200)) { const v = await what(); if (v) return v; } return null; };

/** `project` is a new folder where Hunt looks, `id` its node_modules in the list, `name` says what a program is called */
export async function running({ act, base, headers, link, shots, project, id, name, check }) {
  const same = (what, hunt, theirs) => check(what, hunt, theirs, 'expected', hunt === theirs);
  const packages = join(project, 'node_modules'), there = () => existsSync(packages) ? 'there' : 'gone';
  const install = () => { mkdirSync(join(packages, 'dep'), { recursive: true }); writeFileSync(join(packages, 'dep/a'), Buffer.alloc(24 << 20, 1)); };
  install();
  execFileSync('git', ['init', '-q', project]);
  writeFileSync(join(project, 'package.json'), '{}');
  writeFileSync(join(project, 'server.js'), 'setInterval(() => {}, 1000)');
  const then = new Date(Date.now() - 40 * 86400e3);
  for (const p of [...readdirSync(project, { recursive: true }), '.']) utimesSync(join(project, p), then, then);
  await fetch(`${base}/api/settings`, { method: 'PUT', headers, body: '{"onboarded":true,"hiddenTabs":[]}' });
  await act('scan');
  const row = async () => (await act('clean')).items?.find(i => i.id === id);
  await until(row, 300000);
  same('a project nobody touched for 40 days', (await row())?.pick, true);
  let node, called;
  const start = async () => { node = spawn(process.execPath, ['server.js'], { cwd: project, stdio: 'ignore' }); await sleep(1000); called = name(node.pid); };
  const stop = () => new Promise(r => { node.on('exit', r); node.kill(); });
  const page = await openPage(link, shots), box = `#stClean input[data-pick="${id}"]`;
  const said = () => page.run(`(b => b ? (b.checked ? 'ticked' : 'not ticked') + ', ' + ([...b.closest('.st-item').querySelector('.st-item-after').childNodes].filter(n => n.nodeType === 3).map(n => n.data).join('').match(/(\\S+) is running in this project/)?.[1] ?? 'nothing') + ' runs' : 'no row')(document.querySelector(${JSON.stringify(box)}))`);
  const becomes = async (what, want) => { await until(async () => await said() === want, 15000); same(what, await said(), want); };
  const clean = async before => {
    await page.click('#stFoot [data-act="review"]', 1000);
    same('what goes', await page.run(`[...document.querySelectorAll('.st-plan li')].map(l => l.dataset.id).join(' ')`), id);
    await before?.();
    await page.click('#stRvGo');
    await until(() => page.run(`!!document.getElementById('stRvDone')`), 60000);
    const why = await page.run(`document.querySelector('.st-plan li.failed .st-plan-reason')?.innerText ?? 'cleaned'`);
    await page.click('#stRvDone', 1500);
    return `${why?.split(',')[0]}, ${there()}`;
  };
  try {
    for (const s of ['#tabs [data-tab="storage"]', '#stPanes [data-v="clean"]', '#stClean [data-act="group"][data-v="builds"]']) await page.click(s, 2500);
    await becomes('its row', 'ticked, nothing runs');
    await page.click(box);
    await page.click(box);
    await start();
    await becomes('ticked by hand, then Node starts there', `not ticked, ${called} runs`);
    await page.picture('storage-running');
    await stop();
    await becomes('Node is gone again', 'not ticked, nothing runs');
    await page.click(box);
    same('Node starts at the last moment', await clean(start), `${called} is running in this project, there`);
    await becomes('its row after that', `not ticked, ${called} runs`);
    await page.click(box);
    same('ticked by hand now that the row says so', await clean(), 'cleaned, gone');
    await stop();
    // installed again: the tick was for the one that went
    install();
    const at = () => page.run('Hunt.sourceData.storage?.scan?.at'), last = await at();
    await act('scan');
    await until(async () => await at() !== last, 300000);
    await sleep(3000);
    await becomes('installed again', 'not ticked, nothing runs');
    const took = [];
    for (let n = 0; n < 5; n++) { const t = performance.now(); await act('clean'); took.push(Math.round(performance.now() - t)); }
    console.log(`The Clean list took ${took.join(', ')} ms`);
    same('script errors in the page', page.errors.join(' | '), '');
  } finally { node?.kill(); await page.close(); }
}
