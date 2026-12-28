// Linux: Storage's Clean, in a home folder on a disk made for this and thrown away after, checked with the desktop's own tool (gio).
//   node scripts/cross-platform/clean.mjs <hunt binary> <folder for screenshots>
// It mounts things and makes files of another user on that disk, so it only runs on GitHub's machines.
import { execFileSync, spawn } from 'node:child_process';
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { openPage } from './browser.mjs';

if (!process.env.CI || process.platform !== 'linux') throw new Error('Only on a Linux CI machine');
const [bin, shots] = process.argv.slice(2).map(p => resolve(p));
const sleep = ms => new Promise(r => setTimeout(r, ms));
const until = async (what, ms = 20000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(200)) { const v = await what(); if (v) return v; } return null; };
const rows = [];
const check = (what, hunt, theirs, tool, ok = hunt === theirs) => { rows.push(`| ${[ok ? 'ok' : 'MISS', what, hunt, theirs, tool].join(' | ')} |`); if (!ok) process.exitCode = 1; };
const sudo = (...a) => execFileSync('sudo', a, { stdio: ['ignore', 'pipe', 'inherit'] }).toString();

// a small disk with a home on it: projects, two caches and things that must stay
const tmp = realpathSync(mkdtempSync(join(tmpdir(), 'hunt-clean-'))), root = join(tmp, 'disk'), img = join(tmp, 'disk.img');
mkdirSync(root);
execFileSync('truncate', ['-s', '700M', img]);
execFileSync('mkfs.ext4', ['-q', '-m', '0', img]);
sudo('mount', '-o', 'loop', img, root);
sudo('chown', String(process.getuid()), root);
const home = join(root, 'home/me'), out = join(root, 'outside'), trash = join(home, '.local/share/Trash');
const env = { ...process.env, HOME: home, HUNT_STORAGE_ROOT: root, HUNT_DATA: join(tmp, 'data') };
for (const k of Object.keys(env)) if (k.startsWith('XDG_') && k !== 'XDG_RUNTIME_DIR') delete env[k];
const file = (path, mb = 25) => { mkdirSync(dirname(path), { recursive: true }); writeFileSync(path, Buffer.alloc(mb * 1e6, 1)); return path; };
const project = name => { const p = join(home, 'code', name); file(join(p, 'node_modules/lib/index.js')); writeFileSync(join(p, 'package.json'), '{}'); execFileSync('git', ['init', '-q', p]); return join(p, 'node_modules'); };
mkdirSync(env.HUNT_DATA, { recursive: true });
file(join(out, 'keep'), 1);
file(join(home, 'Documents/film.mov'), 60);
const [good, mounted, bound, theirs, busy, last] = ['good', 'mounted', 'bound', 'theirs', 'busy', 'last'].map(project);
// as npm makes them, and two that lead to someone's own things
mkdirSync(join(good, '.bin'));
const links = { '.bin/lib': '../lib/index.js', docs: join(home, 'Documents'), keep: join(out, 'keep') };
for (const [at, to] of Object.entries(links)) symlinkSync(to, join(good, at));
file(join(home, '.cache/pip/http-v2/a'));
file(join(home, '.cache/someapp/a'));

const running = [];
/** a Hunt of its own, and how to ask its Storage for something */
async function serve(port, env) {
  const hunt = spawn(bin, ['serve'], { env: { ...env, HUNT_PORT: String(port) } }), gone = new Promise(r => hunt.on('exit', r));
  const stop = () => { hunt.kill(); return gone; };
  running.push(stop);
  hunt.stderr.on('data', d => process.stderr.write(d));
  const link = await new Promise((ok, no) => {
    let s = '';
    hunt.stdout.on('data', d => { s += d; const m = s.match(/http:\S+__auth\/\S+/); if (m) ok(m[0]); });
    gone.then(c => no(new Error(`hunt serve ended with ${c}: ${s}`)));
    setTimeout(() => no(new Error('hunt serve said nothing in 30 s')), 30000).unref();
  });
  const base = `http://127.0.0.1:${port}`, cookie = (await fetch(link, { redirect: 'manual' })).headers.getSetCookie().map(c => c.split(';')[0]).join('; ');
  const headers = { cookie, origin: base, 'content-type': 'application/json' };
  const act = async (name, body = {}) => { const r = await fetch(`${base}/api/sources/storage/${name}`, { method: 'POST', headers, body: JSON.stringify(body) }); return { status: r.status, ...await r.json() }; };
  return { act, base, headers, link, stop };
}
let worker, page;
try {
  const { act, base, headers, link } = await serve(4605, env);
  await fetch(`${base}/api/settings`, { method: 'PUT', headers, body: '{"onboarded":true,"hiddenTabs":[]}' });
  await act('scan');
  const list = (act, ms) => until(async () => { const { items } = await act('clean'); return items?.length && items; }, ms);
  const items = await list(act) ?? [];
  const id = p => `build:${p}`, short = l => l.map(i => i.replace(home, '~')).sort().join(' ');
  check('what it offers', short(items.map(i => i.path)), short([good, mounted, bound, theirs, busy, last, join(home, '.cache/pip')]), 'the folders made here');
  const size = execFileSync('find', [good, '!', '-type', 'd', '-printf', '%b\n']).toString().trim().split('\n').reduce((a, b) => a + b * 512, 0);
  check('the size of one with links to 61 MB', `${items.find(i => i.path === good)?.size}`, `${size}`, 'find, which follows none');

  // each refused by what only a real system has, and still there
  sudo('mount', '-t', 'tmpfs', 'tmpfs', join(mounted, 'lib'));
  sudo('mount', '--bind', out, join(bound, 'lib'));
  sudo('chown', 'root', join(theirs, 'lib/index.js'));
  worker = spawn('sleep', ['600'], { cwd: join(busy, 'lib') });
  await sleep(300);
  const refused = async (what, p, why, i = id(p)) => { const r = await act('run', { id: i, byHand: true }); check(what, `${r.status}, ${r.error?.includes(why) ? why : r.error}, ${existsSync(p) ? 'there' : 'gone'}`, `400, ${why}, there`, 'expected'); };
  await refused('a memory disk mounted in it', mounted, 'mounted');
  await refused('a folder of the same disk mounted in it', bound, 'mounted');
  await refused('a file of another user in it', theirs, "isn't yours");
  await refused('a program working in it', busy, 'sleep is using it');
  mkdirSync(trash, { recursive: true, mode: 0o700 });
  sudo('mount', '-t', 'tmpfs', '-o', `uid=${process.getuid()},mode=700`, 'tmpfs', trash);
  await refused('a Trash on another disk', last, 'Your Trash is on another disk');
  sudo('umount', trash);
  rmSync(trash, { recursive: true });
  symlinkSync(out, trash);
  await refused('a Trash that is a link', last, 'Your Trash is a link');
  rmSync(trash);
  // nothing but the list's own entries, whatever is asked for
  const odd = [];
  for (const x of [id(join(home, 'Documents')), id(`${good}/../../../../Documents`), join(home, 'Documents'), '../../Documents', '', out]) odd.push((await act('run', { id: x, path: join(home, 'Documents') })).status);
  check('anything that is not on the list', odd.join(' '), '404 404 404 404 404 404', 'expected');
  // the folder became a link since the scan
  renameSync(join(home, '.cache/pip'), join(root, 'pip'));
  symlinkSync(join(root, 'pip'), join(home, '.cache/pip'));
  await refused('a link where the folder was', join(root, 'pip/http-v2/a'), 'behind a link', '.cache/pip');

  // the real thing, from the page
  page = await openPage(link, shots);
  await page.click('#tabs [data-tab="storage"]', 2500);
  await page.click('#stPanes [data-v="clean"]', 1000);
  await page.click('#stClean [data-act="group"][data-v="builds"]', 800);
  await page.picture('clean');
  await page.click(`#stClean input[data-pick="${id(good)}"]`, 500);
  await page.click('#stFoot [data-act="review"]', 1000);
  await page.picture('clean-review');
  const plan = await page.run(`[...document.querySelectorAll('.st-plan li')].map(l => l.dataset.id).join(' ')`), said = await page.run(`document.querySelector('.st-plan')?.innerText`);
  check('in the page: what is picked', plan?.replace(home, '~'), id(good).replace(home, '~'), 'the one ticked');
  check('and where it goes', /Moved to the Trash/.test(said) ? 'the Trash' : said, 'the Trash', 'expected');
  if (plan === id(good)) await page.click('#stRvGo');
  await until(() => page.run(`!!document.getElementById('stRvDone')`));
  await page.picture('clean-done');
  check('it went', existsSync(good) ? 'still there' : 'gone', 'gone', 'the folder');
  const gio = (...a) => execFileSync('dbus-run-session', ['--', 'gio', 'trash', ...a], { env, cwd: home, stdio: ['ignore', 'pipe', 'inherit'] }).toString().trim();
  check('to the Trash', gio('--list').replace(/\s+/g, ' '), `trash:///node_modules ${good}`, 'gio trash --list');
  const kept = () => [[join(out, 'keep'), 1], [join(home, 'Documents/film.mov'), 60], [join(home, '.cache/someapp/a'), 25], [join(root, 'pip/http-v2/a'), 25]].filter(([f, mb]) => existsSync(f) && readFileSync(f).length === mb * 1e6).length;
  check('what its links lead to, and everything else', kept(), 4, 'the files');
  gio('--restore', 'trash:///node_modules');
  const back = existsSync(join(good, 'lib/index.js')) && readFileSync(join(good, 'lib/index.js')).length === 25e6;
  check('and back', `${back ? 'whole' : 'not whole'}, ${Object.keys(links).filter(l => { try { return readlinkSync(join(good, l)) === links[l]; } catch { return false; } }).length} links`, 'whole, 3 links', 'gio trash --restore');
  check('the rest is still the same', kept(), 4, 'the files');
  check('nothing else in the Trash', readdirSync(join(trash, 'files')).concat(readdirSync(join(trash, 'info'))).join(' ') || 'empty', 'empty', 'ls');

  // the whole computer, where this home is a disk of its own: its map is a second one, kept over a restart
  const { HUNT_STORAGE_ROOT, ...whole } = { ...env, HUNT_DATA: join(tmp, 'data2') };
  mkdirSync(whole.HUNT_DATA);
  let all = await serve(4607, whole);
  await all.act('scan');
  const want = short([good, theirs, busy, last]); // what is mounted in the two others leaves too little of them
  check('a home on a disk of its own', short((await list(all.act, 300000) ?? []).map(i => i.path)), want, 'the folders made here');
  await until(() => existsSync(join(whole.HUNT_DATA, 'storage-map-2.bin')), 60000);
  await all.stop();
  all = await serve(4608, whole);
  check('and after a restart', short((await list(all.act) ?? []).map(i => i.path)), want, 'the folders made here');
  const moved = await all.act('run', { id: id(good) });
  check('its folder moves too', `${moved.status}, ${existsSync(good) ? 'there' : 'gone'}, ${readdirSync(join(trash, 'files')).join(' ')}`, '200, gone, node_modules', 'ls');
  // Node closes a script once it has read it: only the folder it works in says that it needs the packages
  const bot = project('bot');
  writeFileSync(join(bot, '../server.js'), 'setInterval(() => {}, 1000)');
  execFileSync('find', [join(bot, '..'), '-exec', 'touch', '-h', '-d', '40 days ago', '{}', '+']);
  await all.act('scan');
  const row = async () => (await all.act('clean')).items?.find(i => i.path === bot), seen = r => r ? `${r.pick ? 'picked' : 'not picked'}, ${r.after.split('. ')[0]}` : 'not there';
  await until(row, 300000);
  check('a project nobody touched for 40 days', seen(await row()), 'picked, Installing or building the project again brings it back', 'expected');
  const node = spawn(process.execPath, ['server.js'], { cwd: join(bot, '..'), stdio: 'ignore' });
  await sleep(1000);
  const name = readFileSync(`/proc/${node.pid}/comm`, 'utf8').trim();
  const since = await all.act('run', { id: id(bot) });
  check('Node started there since', `${since.status}, ${since.error?.split(',')[0]}, ${existsSync(bot) ? 'there' : 'gone'}`, `400, ${name} is running in this project, there`, 'expected');
  check('its row now', seen(await row()), `not picked, ${name} is running in this project`, 'expected');
  const ticked = await all.act('run', { id: id(bot), byHand: true });
  check('ticked by hand it still goes', `${ticked.status}, ${existsSync(bot) ? 'there' : 'gone'}`, '200, gone', 'expected');
  node.kill();
  await all.stop();
  const notes = readdirSync(join(trash, 'info')).join(' ');

  // not a byte left for the note
// what was removed comes free a moment later, so until not even one byte fits, three times over
  execFileSync('sh', ['-c', `cat /dev/zero > "$1" 2>/dev/null; for n in 1 2 3; do sync; sleep 2; i=0; while [ $i -lt 9999 ] && printf x 2>/dev/null > "$1.$n.$i"; do i=$((i + 1)); done; done; true`, 'sh', join(root, 'fill')]);
  let fits = true;
  try { writeFileSync(join(root, 'one-more'), 'x'); } catch (e) { fits = e.code; }
  check('the disk is full', `${fits}`, 'ENOSPC', 'a file of one byte');
  await refused('a full disk', last, 'No space left on device');
  check('and no note of it', readdirSync(join(trash, 'info')).join(' '), notes, 'ls, before and after');
  const log = readFileSync(join(env.HUNT_DATA, 'storage-log.jsonl'), 'utf8').trim().split('\n').map(l => JSON.parse(l).status).join(' ');
  check('the log', log, 'failed failed failed failed failed failed failed done failed', 'storage-log.jsonl');
  check('script errors in the page', page.errors.join(' | ') || 'none', 'none', 'expected');
} finally {
  await page?.close();
  worker?.kill();
  for (const stop of running) await stop();
  // unmounted before the folder is taken away, or not at all
  try { sudo('umount', '-R', root); rmSync(tmp, { recursive: true, force: true }); } catch (e) { console.log(`Left ${tmp}: ${e.message}`); }
  const table = ['| | What | Hunt | Reference | From |', '| - | - | - | - | - |', ...rows].join('\n');
  console.log(table);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `### Clean on Linux\n\n${table}\n`);
}
process.exit();
