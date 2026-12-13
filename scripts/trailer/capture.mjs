// Every PNG is a sample of the running dashboard. UI animation time advances by 1/60 s
// between samples regardless of how long Chrome takes to produce a Retina PNG.
import { execFileSync } from 'node:child_process';
import { copyFile, mkdir, mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { EPOCH, fixedSeed, freezeDemo } from './demo.mjs';
import { gallery } from './gallery.mjs';
import { runCapture } from './session.mjs';

const size = { width: 1280, height: 800, deviceScaleFactor: 2 };
const field = '#searchInput';
const row = '#tableBody tr[data-key="41388:3000"]';
const group = '#tableBody .group-name';
const chip = row + ' .agent-ico, ' + row + ' .chip-agent';
const session = '#sessionsView tr[data-key="tmux:storefront"]';
const sessionName = session + ' .link-btn';
const cpu = '#homeView .hcard:has([data-key="41388:"])';
const stop = cpu + ' .danger';
const memory = '#homeView .hcard:has([data-key="41530:"])';
const waiting = '#homeView .hcard.sev-needs-you';
const build = '.st-item:has([data-pick="build:2"])';
const machine = '.mcard.online[onclick*="b2c3d4e5f6a1"]';
const el = selector => 'document.querySelector(' + JSON.stringify(selector) + ')';

// Chrome needs its compositor running to paint screenshots and xterm. Sample
// native CSS transitions via Web Animations while input, layout and paint run.
function installAnimationClock() {
  const starts = new WeakMap();
  window.sampleTrailerFrame = async frame => {
    for (const animation of document.getAnimations()) {
      if (animation.playState === 'finished') continue;
      if (!starts.has(animation)) {
        starts.set(animation, frame);
        animation.pause();
      }
      const time = (frame - starts.get(animation)) * 1000 / 60;
      if (time >= animation.effect.getComputedTiming().endTime) animation.finish();
      else animation.currentTime = time;
    }
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  };
}

// Test the captured pixels as well as the DOM. An empty compositor surface
// can still report perfectly valid bounds and text for every cell.
function verifyOwnerPixels(file, boxes) {
  for (const key of ['port', 'group', 'branch']) {
    const {x,y,w,h} = boxes[key];
    const pixels = [w,h,x,y].map(n => Math.round(n * size.deviceScaleFactor));
    const gray = execFileSync('ffmpeg', ['-nostdin','-v','error','-i',file,'-vf',
      'crop=' + pixels.join(':') + ',format=gray','-frames:v','1','-f','rawvideo','pipe:1']);
    let dark = 255, light = 0;
    for (const value of gray) {
      dark = Math.min(dark,value);
      light = Math.max(light,value);
    }
    if (!gray.length || light-dark < 45) throw Error('Owner still has no readable pixels in ' + key);
  }
}

async function capture(run) {
  const { cdp, js, png, root, home, auth, signal } = run;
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
  async function center(selector) {
    await visible(selector);
    await js(el(selector) + ".scrollIntoView({block:'center', behavior:'instant'})");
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
  if (process.argv.includes('--screenshots')) {
    await gallery(run);
    await cdp('Emulation.setDeviceMetricsOverride', { ...size, mobile:false });
  }
  await js("document.documentElement.classList.add('film')");
  await activate('#tabs [data-tab="servers"]');
  await activate('#groupTabs [data-g="session"]');
  await center(field);
  await js('document.fonts.ready.then(() => true)');
  await js('(' + installAnimationClock + ')()');

  const dir = join(root, 'scripts/trailer/remotion/public/clips');
  await mkdir(dir, { recursive: true });
  // Isolate reruns. Swap the manifest only after every shot passes its checks.
  const take = await mkdtemp(join(dir, 'take-'));
  const manifest = { viewport: size, fps: 60, take: take.slice(dir.length + 1), shots: {} };
  let frameNumber = 0;
  let shot;
  let mouse = { x: 2, y: 2 };
  async function box(selector, words = []) {
    const rect = await js(`(() => {
      const e = ${el(selector)};
      if (!e?.checkVisibility({checkOpacity:true})) return null;
      const {x,y,width:w,height:h} = e.getBoundingClientRect();
      const text = e.innerText || e.value || '';
      if (!${JSON.stringify(words)}.every(word => text.toLowerCase().includes(word.toLowerCase()))) return null;
      if (w <= 0 || h <= 0 || x < -1 || y < -1 || x+w > innerWidth+1 || y+h > innerHeight+1) return null;
      return {x,y,w,h};
    })()`);
    if (!rect) throw Error('Missing or clipped target in ' + (shot?.name || 'setup') + ': ' + selector + ' ' + words.join(', '));
    return rect;
  }
  async function mark(name, selector, words) {
    shot.boxes[name] = await box(selector, words);
    return shot.boxes[name];
  }
  async function move(x, y) {
    mouse = { x, y };
    await cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', ...mouse });
  }
  function travel(from, to, first, duration, frame) {
    const t = (frame - first) / duration;
    if (t < 0 || t > 1) return;
    const k = t*t*(3 - 2*t);
    return move(from.x + (to.x + to.w*.78 - from.x)*k, from.y + (to.y + to.h*.64 - from.y)*k);
  }
  async function press(selector) {
    const hit = await js(el(selector) + '.contains(document.elementFromPoint(' + mouse.x + ',' + mouse.y + '))');
    if (!hit) throw Error('Pointer missed ' + selector);
    for (const type of ['mousePressed', 'mouseReleased']) {
      await cdp('Input.dispatchMouseEvent', { type, button:'left', clickCount:1, ...mouse });
    }
  }
  async function record(name, frames, setup, action) {
    console.log('Recording ' + name);
    shot = { name, frames, boxes:{}, pointer:[] };
    manifest.shots[name] = shot;
    const path = join(take, name);
    await mkdir(path);
    await move(2, 2);
    await setup();
    for (let f = 0; f < frames; f++) {
      await action(f, shot.boxes);
      await js('window.sampleTrailerFrame(' + frameNumber++ + ')');
      const image = await png();
      if (image.readUInt32BE(16) !== 2560 || image.readUInt32BE(20) !== 1600) throw Error('Expected a Retina frame');
      await writeFile(join(path, f + '.png'), image);
      shot.pointer.push({ ...mouse });
    }
    await copyFile(join(path, (frames - 1) + '.png'), join(path, 'hold.png'));
  }

  try {
    await record('search', 72, async () => {
      await mark('field', field);
    }, async (f, b) => {
      await travel({x:b.field.x+40, y:b.field.y+65}, b.field, 0, 13, f);
      if (f === 17) await press(field);
      if ([26,32,38,44].includes(f)) await cdp('Input.insertText', {text:'3000'[(f-26)/6]});
      if (f === 60) {
        await mark('port', row + ' .port-link', ['3000']);
        if (!await js(el(field) + ".value === '3000' && document.querySelectorAll('#tableBody .port-link').length === 1"))
          throw Error('Ports did not filter to exactly one listener');
      }
    });
    await center(row);
    await record('owner', 48, async () => {
      await mark('row', row);
      await mark('port', row + ' .port-link', ['3000']);
      await mark('group', group, ['Claude Code', 'storefront']);
      await mark('branch', row + ' .br', ['feat/checkout']);
      if (!await js(el(row + ' .br .trunc') + '.scrollWidth <= ' + el(row + ' .br .trunc') + '.clientWidth + 1'))
        throw Error('Branch text is truncated');
      await mark('chip', chip);
    }, async (f, b) => {
      await travel({x:b.chip.x+36, y:b.chip.y+28}, b.chip, 0, 17, f);
      if (f === 40) await mark('tooltip', '.tip.show', ['storefront']);
    });

    verifyOwnerPixels(join(take, 'owner/hold.png'), shot.boxes);

    await activate('#tabs [data-tab="sessions"]');
    await center(session);
    await record('terminal', 105, async () => {
      await mark('session', sessionName, ['storefront']);
      await mark('port', session + ' .port-link', ['3000']);
    }, async (f, b) => {
      await travel({x:b.session.x+115, y:b.session.y+48}, b.session, 14, 20, f);
      if (f === 39) await press(sessionName);
      if (f === 67) {
        await until('window.transcriptReady', 'rendered terminal output');
        await mark('terminal', '.term-modal', ['tmux · storefront']);
      }
    });
    await activate('#termClose');
    await activate('#tabs [data-tab="home"]');
    await center(cpu);
    await record('stop', 184, async () => {
      await mark('cpu', cpu, ['Runaway CPU','246', '3000']);
      await mark('stop', stop, ['Stop']);
    }, async (f, b) => {
      await travel({x:b.stop.x+90, y:b.stop.y+38}, b.stop, 20, 22, f);
      if (f === 47) await press(stop);
      if (f === 65) {
        await mark('confirm', '.confirm-modal', ['Stop server 41388?']);
        await mark('yes', '#confirmYes', ['Stop']);
      }
      if (f >= 84) await travel({x:b.yes.x-56, y:b.yes.y+32}, b.yes, 84, 18, f);
      if (f === 108) {
        await press('#confirmYes');
        await until(el('.toast-success') + "?.textContent === 'Stopped server 41388'", 'native success toast');
        await js(`(() => {
          clearTimeout(document.querySelector('.toast-success')._timer);
          const data = DevDock.sourceData.home;
          handleSourceData({id:'home', data:{...data, items:data.items.filter(i => i.id !== 'cpu:p41388')}});
        })()`);
      }
      if (f === 135) await mark('toast', '.toast-success', ['Stopped server 41388']);
    });

    await js("document.querySelector('.toast-success').remove()");

    async function detail(name, selector, words, hover, clickAt) {
      await center(selector);
      const landing = await js('scrollY');
      const start = Math.max(0, landing - 16);
      await record(name, 48, async () => {
        await mark('focus', selector, words);
        await mark('control', hover);
      }, async (f, b) => {
        if (f <= 12) {
          const y = landing - (landing-start)*(1-f/12)**3;
          await js("window.scrollTo({top:" + y + ",behavior:'instant'})");
        }
        await travel({x:b.control.x+32, y:b.control.y+28}, b.control, 12, 12, f);
        if (f === clickAt) await press(hover);
        if (f === 47) await mark('focus', selector, words);
      });
    }
    await detail('memory', memory, ['Memory leak','storybook'], memory + ' .hspark');
    await detail('waiting', waiting, ['Jump to it','payments','feat/payments'], waiting + ' .hbtn.primary');
    await activate('#tabs [data-tab="storage"]');
    await activate('[data-act="pane"][data-v="clean"]');
    if (!await js(el(build) + '?.getBoundingClientRect().height > 0'))
      await activate('[data-act="group"][data-v="builds"]');
    await detail('storage', build, ['mobile-api/target','17.8 GB','cargo build'], build + ' input', 28);
    await activate('#tabs [data-tab="machines"]');
    await detail('machine', machine, ['Home NAS','Online','CPU','Memory'], machine + ' .mring');

    await copyFile(join(root, 'assets/icon.svg'), join(take, 'icon.svg'));
    const manifestFile = join(take, 'manifest.json');
    await writeFile(manifestFile, JSON.stringify(manifest));
    await rename(manifestFile, join(dir, 'manifest.json'));
    console.log('Ready for Remotion · ' + manifest.take);
  } catch (error) {
    await rm(take, { recursive:true, force:true });
    throw error;
  }
}

await runCapture(capture).catch(error => {
  console.error(error.message);
  process.exitCode ||= 1;
});
