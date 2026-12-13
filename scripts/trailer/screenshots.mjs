import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {EPOCH, fixedSeed, freezeDemo} from './demo.mjs';
import {gallery} from './gallery.mjs';
import {runCapture} from './session.mjs';

const el = selector => 'document.querySelector(' + JSON.stringify(selector) + ')';
const size = {width: 1440, height: 900, deviceScaleFactor: 1};

async function capture(run) {
  const { cdp, js, root, home, auth, signal } = run;
  async function until(condition, description) {
    for (let i = 0; i < 200; i++) {
      if (await js(condition)) return;
      await sleep(50, undefined, { signal });
    }
    throw Error('Dashboard never reached ' + description);
  }
  const visible = selector => until(el(selector) + '?.getBoundingClientRect().height > 0', selector);
  async function activate(selector) {
    await visible(selector);
    await js(el(selector) + '.click()');
  }
  await cdp('Emulation.setDeviceMetricsOverride', { ...size, mobile: false });
  await cdp('Emulation.setTimezoneOverride', { timezoneId: 'UTC' });
  await cdp('Page.navigate', { url: auth });
  await until("window.DevDock?.sourceData?.storage?.demo && typeof allPorts !== 'undefined' && allPorts.length === 8", 'demo ports');
  await js("sourceAction('k8s','probe',{})");
  await until('DevDock.sourceData.k8s?.demo && connection.isConnected()', 'connected isolated demo');
  const seed = JSON.parse(await readFile(join(root, 'src-tauri/src/demo.json'), 'utf8'), fixedSeed);
  await js('(' + freezeDemo + ')(' + [seed, EPOCH, home].map(v => JSON.stringify(v)).join(',') + ')');
  if (await js("!!document.querySelector('#onboarding')")) {
    await activate('.ob-skip');
    await until("!document.querySelector('#onboarding')", 'dismissed onboarding');
  }
  await gallery(run);
}

await runCapture(capture);
