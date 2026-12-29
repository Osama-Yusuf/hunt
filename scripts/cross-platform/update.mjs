// Linux and Windows: a newer version is offered on the page, as something to download.
//   node scripts/cross-platform/update.mjs <hunt binary> [folder for screenshots]
import { mkdirSync } from 'node:fs';
import { createServer } from 'node:http';
import { resolve } from 'node:path';
import { openPage } from './browser.mjs';
import { check, report, sleep, start, until } from './hunt.mjs';

const [bin, shots = 'shots'] = process.argv.slice(2).map(p => resolve(p));
mkdirSync(shots, { recursive: true });
let says = null; // what the latest release has for this system: nothing, or a version
const releases = createServer((q, r) => { r.statusCode = says ? 200 : 404; r.end(says && JSON.stringify({ version: says })); }).listen(0, '127.0.0.1');
await new Promise(r => releases.once('listening', r));
const hunt = await start(bin, 4612, { HUNT_UPDATE_URL: `http://127.0.0.1:${releases.address().port}/latest-desktop.json` });
try {
  const p = await openPage(hunt.link, shots);
  const pill = `(e => getComputedStyle(e).display === 'none' ? 'hidden' : e.textContent)(document.querySelector('#updateBadge'))`;
  for (let i = 0; i < 3; i++) await p.click('.ob-next', 1200);
  const ask = async v => {
    says = v;
    await p.run(`window.got = null, fetch('/api/update').then(r => r.json()).then(u => { got = [u.available, u.canInstall, u.error, u.url.split('/releases/')[1]].join(); }), 0`);
    return until('an answer', () => p.run('got'), 20);
  };
  check('a release with nothing for this system', await ask(null), 'false,false,,latest', 'expected');
  check('its badge', await p.run(pill), 'hidden', 'expected');
  check('a version that isn’t one', await ask('9.0.0/../../evil'), 'false,false,,latest', 'expected');
  check('a newer version', await ask('99.0.0'), 'true,false,,tag/v99.0.0', 'expected');
  await sleep(1000);
  check('its badge', await p.run(pill), 'Hunt 99.0.0 is out', 'expected');
  await p.run(`huntCommand('update')`);
  await sleep(2500);
  check('Settings', await p.run(`document.querySelector('#updateStatus').textContent.trim() + ' ' + document.querySelector('#updateCheck').textContent`), '· 99.0.0 is out. Download it Check for updates', 'expected');
  await p.picture('update');
  check('script errors', p.errors.join(' ; ') || 'none', 'none', 'expected');
  await p.close();
} catch (e) {
  check('the check itself', e.stack, 'no error', '');
} finally {
  await hunt.stop();
  releases.close();
  report('Updates');
}
process.exit();
