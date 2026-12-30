// The Machines tab with a real agent: the released one, installed over SSH by Hunt itself. For CI only.
// Linux pairs with the runner. Windows' runner pairs with an Alpine in WSL, so the machine is another one there.
//   node scripts/cross-platform/machines.mjs <hunt binary> [folder for screenshots]
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir, userInfo } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { openPage } from './browser.mjs';
import { check, near, next, report, sh, sleep, start, until, win } from './hunt.mjs';

if (!process.env.CI) throw new Error('This installs an agent as root and opens SSH: CI only');
const [bin, shots = 'shots'] = process.argv.slice(2).map(p => resolve(p));
mkdirSync(shots, { recursive: true });
const DISTRO = 'hunt-machine';
if (win) { process.env.WSL_UTF8 = '1'; process.env.PATH = `C:\\Windows\\System32\\OpenSSH;${process.env.PATH}`; } // Windows' own ssh, not the one in Git's shell
const wsl = (...a) => sh('wsl.exe', '-d', DISTRO, '--exec', ...a);
const ssh = join(homedir(), '.ssh'), key = join(ssh, 'hunt-check');
let sshd, host = '127.0.0.1', port = 22, user = userInfo().username;

/// A machine that takes our key, reachable from here
async function machine() {
  mkdirSync(ssh, { recursive: true, mode: 0o700 });
  sh('ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', key);
  const ours = readFileSync(`${key}.pub`, 'utf8').trim();
  if (win) {
    const dir = mkdtempSync(join(tmpdir(), 'hunt-wsl-')), file = join(dir, 'alpine.tar.gz');
    const pack = Buffer.from(await (await fetch('https://dl-cdn.alpinelinux.org/alpine/v3.25/releases/x86_64/alpine-minirootfs-3.25.1-x86_64.tar.gz')).arrayBuffer());
    if (createHash('sha256').update(pack).digest('hex') !== 'b1382140c8e6c1b83d2aa7a1e2f1ea96d049110e9e75f79ea64af63ec0fa5a53') throw new Error('Another Alpine than expected');
    writeFileSync(file, pack);
    if (spawnSync('wsl.exe', ['--import', DISTRO, join(dir, 'disk'), file, '--version', '2'], { stdio: 'inherit', timeout: 180_000 }).status) sh('wsl.exe', '--import', DISTRO, join(dir, 'disk'), file, '--version', '1');
    wsl('/sbin/apk', 'add', '--no-cache', 'openssh', 'openrc', 'curl', 'tmux', 'iproute2');
    // OpenRC runs services once it believes the machine has started
    wsl('/bin/sh', '-c', `mkdir -p /root/.ssh /run/openrc && touch /run/openrc/softlevel && echo 'rc_provide="loopback net"' >> /etc/rc.conf && echo '${ours}' > /root/.ssh/authorized_keys && chmod 700 /root/.ssh && chmod 600 /root/.ssh/authorized_keys && passwd -u root; ssh-keygen -A`);
    sshd = spawn('wsl.exe', ['-d', DISTRO, '--exec', '/usr/sbin/sshd', '-D', '-p', '2222'], { stdio: 'ignore' });
    host = wsl('/bin/sh', '-c', "ip -4 -o addr show eth0 2>/dev/null | sed 's/.*inet \\([0-9.]*\\).*/\\1/'") || host;
    port = 2222;
    user = 'root';
  } else {
    appendFileSync(join(ssh, 'authorized_keys'), `${ours}\n`, { mode: 0o600 });
    sh('sudo', 'systemctl', 'start', 'ssh');
    sh('sudo', 'chmod', '755', '/usr/local/bin'); // anyone may write there on this runner, and the agent's update refuses that
    spawnSync('chmod', ['go-w', homedir()]);
  }
  appendFileSync(join(ssh, 'config'), `\nHost hunt-self\n  HostName ${host}\n  Port ${port}\n  User ${user}\n  IdentityFile ${key.replaceAll('\\', '/')}\n  StrictHostKeyChecking accept-new\n  ConnectTimeout 10\n  ServerAliveInterval 5\n`, { mode: 0o600 });
}
const there = cmd => sh('ssh', '-o', 'BatchMode=yes', 'hunt-self', cmd);

let hunt;
try {
  await machine();
  next('The machine is ready');
  await until('SSH to answer', () => { try { return there('echo yes'); } catch (e) { console.log(String(e.stderr)); } }, 60);
  // the pull request that raises the version runs before that release exists: the latest one's installer then, still checked against ours
  const from = 'https://github.com/Osama-Yusuf/hunt/releases', { version } = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url)));
  const out = (await fetch(`${from}/download/v${version}/install-agent.sh`, { method: 'HEAD' })).status !== 404;
  if (!out) console.log(`v${version} isn't out yet: the latest release's installer`);
  hunt = await start(bin, 4609, out ? {} : { HUNT_INSTALL_URL: `${from}/latest/download/install-agent.sh` });
  const act = (name, body) => hunt.act('machines', name, body);
  const first = await until('Machines', () => hunt.latest.machines);
  check('a key of its own', /^[0-9a-f]{64}$/.test(first.masterFp), true, 'expected');
  check('machines in the SSH config', (await act('nearby')).body.found?.some(f => f.host === host && f.name === 'hunt-self'), true, '~/.ssh/config');
  check('asking to act on it', (await act('add', { host, scope: { system: true, actions: true } })).body.error, "Hunt can't sign actions on this system yet", 'expected');
  const { id } = (await act('add', { host, name: 'self', scope: { system: true, processes: true, ports: true } })).body;
  const m = () => hunt.latest.machines.machines.find(x => x.id === id);
  await until('it to be listed', () => m());
  check('before the install', m().status, 'pending', 'expected');
  // the installer the build put beside the program, which is what the desktop app reads
  const installer = join(dirname(bin), 'agent', 'migration', 'v2', 'install-agent.sh');
  check('the hash it sends for the installer', m().command.match(/grep -q "\^([0-9a-f]*) "/)?.[1], createHash('sha256').update(readFileSync(installer)).digest('hex'), installer);
  check('who SSH goes to', (await act('sshTarget', { id })).body.target, 'hunt-self', '~/.ssh/config');
  check('SSH looks open', String((await act('sshCheck', { id })).body.reason), 'null', 'it answers');

  // "Run it for me": the installer over SSH, in Hunt's terminal, with the pairing code typed in
  let t = hunt.terminal('machines', { id });
  const done = await until('the install to end', () => t.exit, 180).catch(e => ({ reason: e.message }));
  const plain = t.out.replace(/\x1b\][^\x07]*\x07|\x1b\[[0-9;?]*[a-zA-Z]/g, '');
  const printed = plain.match(/Agent key: ([0-9A-F]{4}(?: [0-9A-F]{4})+)/)?.[1];
  check('installing it over SSH', `${done.reason} ${done.code}`, 'Ended 0', 'the installer');
  if (!printed) console.log(plain);
  check('the pairing code stays off the screen', /[0-9a-f]{64}/.test(plain.replace(/--master [0-9a-f]+/g, '')), false, 'expected');
  const waiting = await until('the agent to answer', () => m().status === 'confirm' && m(), 60);
  check('its key', waiting.keyCode, printed, 'what the install printed');
  check('nothing is read before you compare it', waiting.snap ?? 'nothing', 'nothing', 'expected');
  check('confirming another key', (await act('confirm', { id, matches: true, keyCode: '0000 0000 0000 0000' })).status, 400, 'expected');
  await act('confirm', { id, matches: true, keyCode: waiting.keyCode });
  const on = await until('it to be online', () => m().status === 'online' && m().snap?.processes?.length && m(), 60);

  next('It is paired');
  const s = on.snap;
  check('its name', s.host.hostname, there('hostname'), 'hostname');
  check('its cores', s.host.cores, there('nproc'), 'nproc');
  near('its memory, MB', s.host.memTotal / 1048576, there('grep MemTotal /proc/meminfo').match(/\d+/)[0] / 1024, '/proc/meminfo', 1);
  near('memory in use, MB', m().snap.mem.used / 1048576, there("awk '/MemTotal/{t=$2}/MemAvailable/{a=$2}END{print (t-a)/1024}' /proc/meminfo") * 1, '/proc/meminfo', 150);
  const listed = there('ss -Hltn').split('\n').map(l => +l.trim().split(/\s+/)[3].split(':').pop());
  check('SSH and the agent among its ports', [port, 7337].map(p => s.ports.some(x => x.proto === 'tcp' && x.port === p)).join(), [port, 7337].map(p => listed.includes(p)).join(), 'ss');
  check('a TLS port that is not Hunt', spawnSync('curl', ['-ksS', '--max-time', '5', `https://${host}:7337/v1/snapshot`], { stdio: 'pipe' }).status !== 0, true, 'curl with no key is turned away');

  there('tmux new-session -d -s "from-check"');
  check('its tmux sessions', (await act('sessions', { id })).body.sessions?.map(x => x.name).join(), 'from-check', 'what was started');
  t = hunt.terminal('machines', { id, mux: 'tmux', session: 'from-check' });
  if (win) check('attaching to one', (await until('a refusal', () => t.exit, 20).catch(e => ({ reason: e.message }))).reason, "Hunt can't attach to a machine's sessions from Windows yet", 'expected');
  else {
    await until('tmux', () => t.out.includes('[from-check]'), 20).catch(() => {}); // its own status line: the window's title can hold the name before SSH is in
    t.type('echo in-$((6*7))\r');
    check('typing in one', await until('the answer', () => t.out.includes('in-42'), 20).catch(() => false), true, 'expected');
  }
  t = hunt.terminal('machines', { id });
  await sleep(3000);
  t.type('echo shell-$((6*7)); exit\r');
  const left = await until('the shell to end', () => t.exit, 30).catch(e => ({ reason: e.message }));
  check('a shell there', `${t.out.includes('shell-42')} ${left.reason}`, 'true Detached', 'expected');
  // closed in the middle of what it prints: Hunt goes on answering and nothing stays behind
  t = hunt.terminal('machines', { id });
  await sleep(3000);
  t.type('yes from-check\r');
  await sleep(2000);
  t.close();
  const sshes = () => win ? sh('tasklist', '/NH', '/FO', 'CSV', '/FI', 'IMAGENAME eq ssh.exe').split('\n').filter(l => l.startsWith('"ssh.exe"')).length : sh('ps', '-eo', 'comm=').split('\n').filter(l => l.trim() === 'ssh').length;
  check('closing a shell that keeps printing', `${t.out.includes('from-check\r\nfrom-check')}, ${await until('ssh to go', () => !sshes(), 15).then(() => 0).catch(sshes)} ssh left, ${(await act('sshTarget', { id })).body.target}`, 'true, 0 ssh left, hunt-self', win ? 'tasklist' : 'ps');
  next('Its terminals work');

  // what fills its disk, read over the same SSH login
  const big = `${there('mkdir -p "$HOME/from check" && dd if=/dev/zero of="$HOME/from check/big one.bin" bs=1048576 count=200 2>/dev/null; cd && pwd -P')}/from check/big one.bin`;
  const { mount } = m().snap.disks.filter(d => big.startsWith(d.mount.replace(/\/?$/, '/'))).sort((a, b) => b.mount.length - a.mount.length)[0] ?? {};
  check('the disk its home is on', mount, there(`df -P "$HOME" | awk 'NR==2{print $6}'`), 'df');
  await act('diskScan', { id, mount });
  const disk = await until('its disk to be read', async () => { const d = (await act('disk', { id })).body; return d.running === false && d; }, 180);
  const found = big.slice(mount.length).split('/').filter(Boolean).reduce((at, n) => at?.kids?.find(k => k.n === n), disk.tree);
  check('reading its disk', disk.error ?? 'read', 'read', 'expected');
  near('a file on it, MB', found && found.s / 1048576, there(`du -k '${big}'`).split(/\s/)[0] / 1024, 'du', 1);
  t = hunt.terminal('machines', { id, kind: 'agent-update' });
  const update = await until('the update to end', () => t.exit, 120).catch(e => ({ reason: e.message }));
  check('updating the agent', `${update.reason} ${update.code}`, 'Ended 0', t.out.replace(/\x1b\][^\x07]*\x07|\x1b\[[0-9;?]*[a-zA-Z]/g, '').trim().split(/\r?\n/).pop());
  await until('it to be online again', () => m().status === 'online', 60);
  check('an action on it', (await act('act', { id, action: 'process-stop', target: '1' })).status, 403, 'expected');

  const p = await openPage(hunt.link, shots);
  await p.click('.ob-next', 1200);
  await p.click('[data-pick="machines"]', 300);
  for (let i = 0; i < 2; i++) await p.click('.ob-next', 1200);
  await p.click('#tabs [data-tab="machines"]', 2500);
  await p.picture('machines');
  await p.run(`HuntViews.machines.open('${id}')`);
  let onTab = '', onStorage = '';
  for (const tab of ['overview', 'ports', 'sessions', 'processes', 'storage', 'settings']) { await p.run(`HuntViews.machines.tab('${tab}')`); await sleep(2500); await p.picture(`machine-${tab}`); if (tab === 'storage') onStorage = await p.run(`document.querySelector('#machinesView').innerText`) ?? ''; if (tab === 'sessions') await until('its sessions', async () => (onTab = await p.run(`document.querySelector('#machinesView').innerText`) ?? '').includes('from-check'), 15).catch(() => {}); }
  const seen = await p.run(`document.querySelector('#machinesView').innerText`) ?? '';
  check('its disk on the page', ['free of', 'Read again'].map(x => onStorage.includes(x)).join(), 'true,true', 'expected');
  check('its session on the page', ['from-check', 'Attach ›', "can't attach"].map(x => onTab.includes(x)).join(), win ? 'true,false,true' : 'true,true,false', 'listed, a button, a note');
  check('its page', seen.includes('self'), true, 'expected');
  await p.run('HuntViews.machines.back()');
  await p.run('HuntViews.machines.openAdd()');
  await p.run(`HuntViews.machines.set('host', 'nas.local'); HuntViews.machines.next()`);
  await sleep(1000);
  await p.picture('machines-add');
  const wizard = await p.run(`document.querySelector('#maddSheet')?.innerText`) ?? 'no sheet';
  check('nothing on them that is not ready', /Watch and act|Touch ID|Secure Enclave|\bMac\b|no sheet/.exec(seen + wizard)?.[0] ?? 'nothing', 'nothing', 'expected');
  check('script errors on them', p.errors.join(' ; ') || 'none', 'none', 'expected');
  await p.close();

  there(user === 'root' ? 'rc-service hunt-agent stop' : 'sudo systemctl stop hunt-agent');
  check('once its agent stops', await until('it to go offline', () => m().status !== 'online' && m().status, 60).catch(e => e.message), 'offline', 'expected');
  check('removing it', `${(await act('remove', { id })).status} ${await until('the list', () => !m(), 15).catch(() => false)}`, '200 true', 'expected');
  renameSync(installer, `${installer}.away`);
  try {
    const r = await act('add', { host, name: 'self', scope: { system: true } });
    // on Linux a package may be replaced under a running Hunt, which goes on with the installer it started with
    if (process.platform === 'linux') check('adding one with the installer gone since Hunt started', `${r.status}, with its hash: ${r.body.command?.includes(createHash('sha256').update(readFileSync(`${installer}.away`)).digest('hex'))}`, '200, with its hash: true', 'expected');
    else check('adding one without the installer', `${r.body.error}, ${hunt.latest.machines.machines.length} listed`, "This copy of Hunt is missing the agent's installer. Install Hunt again, then retry., 0 listed", 'expected');
  } finally { renameSync(`${installer}.away`, installer); }
} catch (e) {
  check('the check itself', e.stack + (e.stderr ?? ''), 'no error', '');
} finally {
  await hunt?.stop();
  try { there(user === 'root' ? '/usr/local/bin/hunt-agent uninstall' : 'sudo /usr/local/bin/hunt-agent uninstall; tmux kill-session -t from-check'); } catch {}
  sshd?.kill();
  if (win) spawnSync('wsl.exe', ['--unregister', DISTRO], { timeout: 60_000 });
  report('Machines');
}
process.exit();
