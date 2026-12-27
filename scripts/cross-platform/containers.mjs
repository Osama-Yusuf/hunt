// The Containers tab against the docker and podman commands. For CI's throwaway machines only: it stops, removes and prunes.
//   node scripts/cross-platform/containers.mjs <hunt binary> [folder for screenshots]
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { cpus, homedir, release, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { openPage } from './browser.mjs';
import { check, near, report, sh, sleep, start, until, win } from './hunt.mjs';

if (!process.env.CI) throw new Error('This removes containers and volumes: CI only');
const [bin, shots = 'shots'] = process.argv.slice(2).map(p => resolve(p));
mkdirSync(shots, { recursive: true });
const image = !win ? 'docker.io/library/alpine:3.20' : `mcr.microsoft.com/windows/nanoserver:ltsc${+release().split('.')[2] >= 26100 ? 2025 : 2022}`;
// a loop that never ends, and a quiet program that holds a port open
const busy = win ? ['cmd', '/c', 'for /L %i in (0,0,1) do @rem'] : ['sh', '-c', 'while :; do :; done'];
const quiet = win ? ['ping', '-t', '127.0.0.1'] : ['sleep', '100000'];
const MB = { B: 1 / 1048576, kB: 1e3 / 1048576, KiB: 1 / 1024, MB: 1e6 / 1048576, MiB: 1, GB: 1e9 / 1048576, GiB: 1024 };
const inMB = s => { const [, n, u] = s.match(/([\d.]+)\s*(\w+)/); return n * MB[u]; };

async function tour(cli, port, env, page) {
  const run = (...a) => sh(cli, ...(cli === 'podman' ? ['--url', env.DOCKER_HOST] : []), ...a), by = what => `${cli} ${what}`;
  run('pull', image);
  run('run', '-d', '--name', 'hc-busy', image, ...busy);
  run('run', '-d', '--name', 'hc-quiet', '-p', '18081:80', '-v', win ? 'hc-data:C:\\data' : 'hc-data:/data', image, ...quiet);
  run('run', '-d', '--name', 'hc-done', image, ...(win ? ['cmd', '/c', 'exit 3'] : ['sh', '-c', 'exit 3']));
  run('wait', 'hc-done');
  const hunt = await start(bin, port, env);
  try {
    const now = () => hunt.latest.containers;
    const named = n => now()?.containers?.find(c => c.name === n);
    await until(`Hunt to list ${cli}'s containers`, () => { if (now()?.available === false) throw new Error(now().reason); return named('hc-busy')?.stats && now(); }).catch(e => { throw new Error(`${e.message}; the last it said: ${JSON.stringify(now())?.slice(0, 3000)}`); });
    const list = f => run('ps', '-a', '--no-trunc', '--format', f).split('\n').map(l => l.trim()).sort().join(' ');
    check(`${cli}: every container and its state`, now().containers.map(c => `${c.id.slice(0, 12)}:${c.state}`).sort().join(' '), list('{{.ID}}:{{.State}}').replace(/([0-9a-f]{12})[0-9a-f]*/g, '$1'), by('ps -a'));
    check(`${cli}: a published port`, named('hc-quiet').ports.join(), run('port', 'hc-quiet').match(/:(\d+)/)[1], by('port'));
    check(`${cli}: when one stopped`, Math.abs(named('hc-done').lastUsed - Date.parse(run('inspect', '-f', '{{json .State.FinishedAt}}', 'hc-done').replaceAll('"', ''))) < 1000, true, by('inspect'));
    // the same seconds, both ways
    const cpu = [];
    const mine = (async () => { for (let i = 0; i < 4; i++) { await sleep(5000); cpu.push(named('hc-busy').stats.cpu); } })();
    const theirs = [];
    for (let i = 0; i < 4; i++) { theirs.push(run('stats', '--no-stream', '--format', '{{.CPUPerc}}#{{.MemUsage}}', 'hc-busy').split('#')); await sleep(2000); }
    await mine;
    const mean = a => a.reduce((x, y) => x + y, 0) / a.length;
    near(`${cli}: CPU of a busy one, % of one core`, mean(cpu), mean(theirs.map(t => parseFloat(t[0]))) * (win ? cpus().length : 1), by('stats'), 20);
    near(`${cli}: its memory, MB`, named('hc-busy').stats.mem, inMB(theirs.at(-1)[1]), by('stats'), 6);
    const im = now().images.find(i => i.tags.some(t => t.endsWith(image.split('/').pop())));
    const listed = run('images', '--format', '{{.Size}}', win ? image : 'alpine:3.20'); // three digits of it
    check(`${cli}: the image's size, MB`, im && +(im.size / 1e6).toPrecision(3), parseFloat(listed) * (/G/.test(listed) ? 1e3 : 1), by('images'));
    check(`${cli}: containers using the image`, im?.containers, run('ps', '-aq').split('\n').length, by('ps -a'));
    check(`${cli}: volumes`, now().volumes.map(v => v.name).sort().join(' '), run('volume', 'ls', '-q').split(/\s+/).sort().join(' '), by('volume ls'));

    // what must be refused, and what must work
    const act = (name, body) => hunt.act('containers', name, body);
    const state = n => run('inspect', '-f', '{{.State.Status}}', n);
    check(`${cli}: removing a running one`, `${(await act('removeContainer', { id: named('hc-quiet').id })).status >= 400}, ${state('hc-quiet')}`, 'true, running', 'expected');
    check(`${cli}: removing a volume in use`, `${(await act('removeVolume', { name: 'hc-data' })).status >= 400}, ${run('volume', 'ls', '-q').includes('hc-data')}`, 'true, true', 'expected');
    check(`${cli}: an id Hunt never listed`, (await act('stop', { id: '../../etc' })).status, 404, 'expected');
    check(`${cli}: stop`, `${(await act('stop', { id: named('hc-busy').id })).status} ${state('hc-busy')}`, '200 exited', by('inspect'));
    check(`${cli}: start`, `${(await act('start', { id: named('hc-busy').id })).status} ${state('hc-busy')}`, '200 running', by('inspect'));
    const began = run('inspect', '-f', '{{.State.StartedAt}}', 'hc-busy');
    check(`${cli}: restart`, `${(await act('restart', { id: named('hc-busy').id })).status} ${run('inspect', '-f', '{{.State.StartedAt}}', 'hc-busy') !== began}`, '200 true', by('inspect'));

    const id = named('hc-quiet').id, can = await act('canShell', { id });
    check(`${cli}: a shell in it`, can.body?.ok, !win, win ? 'this image has no sh' : 'expected');
    if (!win) {
      const t = hunt.terminal('containers', { kind: 'shell', id });
      await sleep(1500);
      t.type('echo in-$((6*7))-$(hostname)\r');
      await until('the shell to answer', () => t.out.includes(`in-42-${id.slice(0, 12)}`), 20).catch(e => console.log(e.message, JSON.stringify(t.out), t.exit));
      check(`${cli}: typing in it`, t.out.includes(`in-42-${id.slice(0, 12)}`), true, 'its own host name');
      t.type('exit\r');
      check(`${cli}: leaving it`, (await until('the shell to end', () => t.exit, 20)).reason, 'Detached', 'expected');
    }

    // a Compose project, where its provider is there
    let compose = true;
    try { run('compose', 'version'); } catch { compose = false; }
    if (cli === 'docker') check('Docker Compose is here to test with', compose, true, 'docker compose version');
    const project = realpathSync.native(mkdtempSync(join(win ? homedir() : tmpdir(), 'hunt-stack-')));
    const file = join(project, 'compose.yaml');
    const service = c => `    image: ${image}\n    command: ${JSON.stringify(c)}\n    stop_grace_period: 1s\n`;
    writeFileSync(file, `name: hc-stack\nservices:\n  one:\n${service(quiet)}  two:\n${service(quiet)}`);
    if (compose) {
      run('compose', '-f', file, 'up', '-d');
      const stack = () => now()?.stacks?.find(s => s.name === 'hc-stack');
      const live = () => run('ps', '-q', '--filter', 'label=com.docker.compose.project=hc-stack').split('\n').filter(Boolean).length;
      const s = await until('the stack', () => stack()?.running === 2 && stack());
      check(`${cli}: a stack`, `${s.services.map(x => x.name)} ${s.running}/${s.total} ${s.filesFound}`, `one,two 2/2 ${file}`, 'its compose.yaml');
      for (const [op, n] of [['stop', 0], ['start', 2], ['restart', 2]]) { const r = await act('stack', { stack: 'hc-stack', op }); check(`${cli}: ${op} the stack`, `${r.status} ${live()} running`, `200 ${n} running`, by('ps')); }
      writeFileSync(file, `name: hc-stack\nservices:\n  one:\n${service(quiet)}  two:\n${service(quiet)}    labels: [changed]\n`);
      await act('canShell', { id }); // a fresh scan
      const t = hunt.terminal('containers', { kind: 'update', stack: 'hc-stack' });
      const end = await until('the update to end', () => t.exit, 180).catch(e => ({ reason: e.message + JSON.stringify(t.out) }));
      check(`${cli}: update the stack in a terminal`, `${end.reason} ${end.code}, ${run('ps', '-q', '--filter', 'label=changed').split('\n').filter(Boolean).length} recreated`, 'Ended 0, 1 recreated', by('ps'));
      const down = await act('stack', { stack: 'hc-stack', op: 'down' });
      check(`${cli}: take the stack down`, `${down.status} ${run('ps', '-aq', '--filter', 'label=com.docker.compose.project=hc-stack') || 'none'}`, '200 none', by('ps -a'));
    }
    rmSync(project, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });

    if (page) {
      const p = await openPage(hunt.link, shots);
      for (let i = 0; i < 3; i++) await p.click('.ob-next', 1200);
      await p.click('#tabs [data-tab="containers"]', 2500);
      for (const t of ['containers', 'stacks', 'images', 'volumes', 'build']) {
        await p.click(`#containersView .subtabs [onclick*="setTab('${t}')"]`, 800);
        await p.picture(`containers-${t}`);
        if (t === 'containers') check('the page lists them', await p.run(`['hc-busy','hc-quiet','hc-done'].every(n => document.querySelector('#containersView').innerText.includes(n))`), true, 'expected');
      }
      await p.click('.cleanup-btn', 500);
      await p.picture('containers-cleanup');
      const seen = await p.run(`document.querySelector('#containersView').innerText + document.querySelector('#viewTools').innerText`);
      check('nothing on it that is not ready', /Browse apps|OrbStack|\bMac\b/.exec(seen)?.[0] ?? 'nothing', 'nothing', 'expected');
      check('script errors on it', p.errors.join(' ; ') || 'none', 'none', 'expected');
      await p.close();
    }

    const pruned = await act('prune', { kinds: ['containers'] });
    check(`${cli}: clean up stopped containers`, `${pruned.status} ${run('ps', '-a', '--format', '{{.Names}}').split(/\s+/).filter(n => n.startsWith('hc-')).sort()}`, '200 hc-busy,hc-quiet', by('ps -a'));
    for (const n of ['hc-busy', 'hc-quiet']) run('rm', '-f', n);
    const vol = await act('prune', { kinds: ['volumes'] });
    check(`${cli}: clean up unused volumes`, `${vol.status} ${run('volume', 'ls', '-q') || 'none'}`, '200 none', by('volume ls'));
  } finally {
    await hunt.stop();
    try { run('rm', '-f', 'hc-busy', 'hc-quiet', 'hc-done'); } catch {}
  }
}

/// Docker stopped the way people stop it: its socket stays open, and systemd starts Docker for whoever connects
async function stopped() {
  const docker = () => spawnSync('systemctl', ['is-active', 'docker.service'], { encoding: 'utf8' }).stdout.trim();
  const says = 'Neither Docker nor Podman is running';
  const kept = sh('docker', 'run', '-d', '--restart', 'always', image, ...quiet);
  const hunt = await start(bin, 4607);
  try {
    await until('Docker', () => hunt.latest.containers?.available);
    sh('sudo', 'systemctl', 'stop', 'docker.service');
    await sleep(15000);
    check('Docker stopped while Hunt looks', `${docker()}, ${hunt.latest.containers.reason}`, `inactive, ${says}`, 'systemctl is-active docker.service, its socket still on');
  } finally { await hunt.stop(); }
  const again = await start(bin, 4607);
  try {
    const seen = await until('an answer', () => again.latest.containers);
    await sleep(12000);
    check('opening Hunt while Docker is stopped', `${docker()}, ${seen.reason}`, `inactive, ${says}`, 'systemctl is-active docker.service');
    check('its socket all that time', sh('systemctl', 'is-active', 'docker.socket'), 'active', 'systemctl');
    sh('docker', 'ps'); // one call, as Hunt would have made
    check('and a call would have started it', docker(), 'active', 'docker ps, then systemctl');
    check('Hunt sees it start', await until('Docker', () => again.latest.containers.available, 30).catch(() => false), true, 'expected');
  } finally { await again.stop(); sh('docker', 'rm', '-f', kept); }
}

/// Podman's own socket unit: its service runs only while someone asks, so asking is how anyone sees its containers
async function podmanUnit() {
  const mine = { XDG_RUNTIME_DIR: `/run/user/${process.getuid()}` }, user = (...a) => spawnSync('systemctl', ['--user', ...a], { encoding: 'utf8', env: { ...process.env, ...mine } });
  sh('sudo', 'loginctl', 'enable-linger', String(process.getuid()));
  await sleep(2000);
  const on = user('start', 'podman.socket');
  if (on.status) return console.log(`No podman.socket for a user here, so it isn't checked: ${on.stderr}`);
  const kept = sh('podman', 'run', '-d', '--restart', 'always', image, ...quiet);
  sh('podman', 'stop', '-t', '1', kept);
  check('Podman, before Hunt: its service', user('is-active', 'podman.service').stdout.trim(), 'inactive', 'systemctl --user is-active');
  const hunt = await start(bin, 4608, mine);
  try {
    const state = () => hunt.latest.containers?.containers?.find(c => c.id.startsWith(kept.slice(0, 12)))?.state;
    check("Podman's containers through its socket unit", await until('the list', state, 30).catch(e => e.message), 'exited', 'podman ps -a');
    await sleep(12000);
    check('and looking starts none', `${state()} ${sh('podman', 'inspect', '-f', '{{.State.Status}}', kept)}`, 'exited exited', 'podman inspect');
  } finally { await hunt.stop(); sh('podman', 'rm', '-f', kept); }
  await sleep(8000);
  check('Podman, after Hunt: its service', user('is-active', 'podman.service').stdout.trim(), 'inactive', 'systemctl --user is-active');
  user('stop', 'podman.socket');
}

/// What the tab says when there is nothing to talk to
async function without(what, expected) {
  const hunt = await start(bin, 4606);
  try { check(what, (await until('an answer', () => hunt.latest.containers)).reason, expected, 'expected'); } finally { await hunt.stop(); }
}

try {
  if (win) { // now and then the runner's Docker isn't up
    sh('powershell', '-NoProfile', '-Command', 'Start-Service docker');
    await until("the runner's Docker", () => { try { return sh('docker', 'version'); } catch {} }, 60);
  }
  await tour('docker', 4604, {}, true);
  if (!win) {
    const socket = join(tmpdir(), 'hc-podman.sock');
    const service = spawn('podman', ['system', 'service', '--time=0', `unix://${socket}`], { stdio: 'inherit' });
    await until('podman to answer', () => existsSync(socket), 30);
    try { await tour('podman', 4605, { DOCKER_HOST: `unix://${socket}` }, false); } finally { service.kill(); }
    sh('sudo', 'chmod', '600', '/var/run/docker.sock'); // as it is for someone outside the docker group
    await without('a user Docker turns away', "Your user isn't allowed to use Docker");
    sh('sudo', 'chmod', '660', '/var/run/docker.sock');
    await stopped();
    sh('sudo', 'systemctl', 'stop', 'docker.socket', 'docker');
    await podmanUnit();
  } else sh('powershell', '-NoProfile', '-Command', 'Stop-Service docker -Force');
  await without('Docker stopped', 'Neither Docker nor Podman is running');
} catch (e) {
  check('the check itself', e.stack, 'no error', '');
} finally {
  report('Containers');
}
process.exit();
