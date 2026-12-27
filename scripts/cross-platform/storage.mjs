// Linux: the Storage tab against find and df, on the machine's own disk and on a Btrfs one made here.
// It mounts things, so it only runs on GitHub's machines. Hunt itself reads sizes and nothing else.
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync } from 'node:fs';
import { join } from 'node:path';

const sleep = ms => new Promise(r => setTimeout(r, ms));
const run = (cmd, ...args) => execFileSync(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 1 << 28 }).toString().trim();
const until = async (what, ms = 20000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(200)) { const v = await what(); if (v) return v; } return null; };
const gb = n => n == null ? 'nothing' : `${(n / 1e9).toFixed(2)} GB`;
/** files and bytes on disk under a folder, what may not be read left out as Hunt does. What has several names counts once, and
    not at all when one of them is outside the folder: Hunt counts that further up, since deleting the folder wouldn't free it */
const find = dir => execFileSync('sh', ['-c', `find "$1" -xdev ! -type d -printf '%D:%i %y %b %n\\n' 2>/dev/null | sort | uniq -c | awk '$1 >= $5 || all { s += $4 * 512; n += $3 == "f" } END { printf "%d %.0f", n, s }' all=${dir === '/' ? 1 : 0}`, 'sh', dir]).toString().split(' ').map(Number);

export async function storage({ api, check, project, url, headers, page }) {
  if (!process.env.CI) throw new Error('This mounts disks: only on a CI machine');
  let now = null;
  const ws = new WebSocket(url, { headers });
  ws.onmessage = e => { const m = JSON.parse(e.data); if (m.type === 'source' && m.id === 'storage') now = m.data; };
  const act = (name, body = {}) => api(`/api/sources/storage/${name}`, body);
  const no = async (name, body) => { try { await act(name, body); return 'done'; } catch (e) { return e.message.match(/: (\d+) /)?.[1] ?? e.message; } };
  const folder = async (path, volume) => { const t = await act('tree', { path, depth: 1, volume }); return [t.f, t.s]; };
  const img = join(project, 'disk.img'), at = join(project, 'a disk'), part = join(project, 'part');
  let mounted = false;
  try {
    // things in the way: a memory disk, a folder of this disk mounted a second time, a link
    const odd = join(project, 'odd');
    for (const d of ['ram', 'again', 'real']) mkdirSync(join(odd, d), { recursive: true });
    run('sh', '-c', 'head -c 5000000 /dev/zero > "$1/real/five"; ln -s real "$1/link"', 'sh', odd);
    run('sudo', 'mount', '-t', 'tmpfs', 'tmpfs', join(odd, 'ram'));
    run('sudo', 'mount', '--bind', join(odd, 'real'), join(odd, 'again'));
    mounted = true;
    run('sudo', 'sh', '-c', 'head -c 9000000 /dev/zero > "$1/ram/nine"', 'sh', odd);

    await act('scan');
    await until(() => now?.scan.running && now.scan.files > 100, 30000);
    await act('stop');
    await until(() => now && !now.scan.running);
    check('a scan stopped halfway', `at ${now?.scan.at}, ${await no('tree', { path: '/' })}`, 'at 0, 404', 'expected', now?.scan.at === 0 && await no('tree', { path: '/' }) === '404');
    await act('scan');
    await until(() => now?.scan.at && !now.scan.running, 600000);
    const [size, avail, used] = run('df', '-B1', '--output=size,avail,used', '/').split('\n')[1].trim().split(/\s+/).map(Number), d = now.disk ?? {};
    check('the disk: size, free, used', [d.total, d.free, d.data].map(gb).join(', '), [size, avail, used].map(gb).join(', '), 'df', d.total === size && Math.abs(d.free - avail) < 3e8 && Math.abs(d.data - used) < 3e8);
    const [files, bytes] = find('/');
    const whole = await folder('/');
    check(`every folder together, in ${(now.scan.took / 1000).toFixed(1)} s`, `${whole[0]} files, ${gb(whole[1])}`, `${files} files, ${gb(bytes)}`, 'find', Math.abs(whole[0] - files) < files * 0.002 && Math.abs(whole[1] - bytes) < bytes * 0.005);
    for (const dir of ['/usr/share', '/usr/lib', '/opt']) {
      const mine = await folder(dir), theirs = find(dir);
      check(dir, `${mine[0]} files, ${mine[1]} bytes`, `${theirs[0]} files, ${theirs[1]} bytes`, 'find', Math.abs(mine[0] - theirs[0]) <= 2 && Math.abs(mine[1] - theirs[1]) <= theirs[1] * 0.001);
    }
    const o = await act('tree', { path: odd, depth: 2 }), kid = n => o.kids.find(k => k.n === n);
    check('mounted folders and links', `${o.s} bytes in ${o.f} file, ${['ram', 'again'].map(n => `${n} ${kid(n)?.closed ? 'closed' : kid(n)?.s ?? 'too small'}`).join(', ')}`, `${find(odd)[1]} bytes in 1 file`, 'find', o.f === 1 && o.s === find(odd)[1]);
    const names = (await act('volumes')).list.map(v => v.path);
    const refused = [await no('scan', { volume: join(odd, 'ram') }), await no('scan', { volume: '/etc' }), await no('reveal', { path: '/etc/../etc' }), await no('trash', { path: odd }), await no('run', { id: 'x' })].join(' ');
    check('what it refuses', refused, '404 404 404 404 404', 'expected', refused === '404 404 404 404 404');

    // Btrfs: / and /home as subvolumes of one disk, as Fedora has them, and a snapshot nothing mounted
    run('truncate', '-s', '400M', img);
    run('mkfs.btrfs', '-q', img);
    mkdirSync(at); mkdirSync(part);
    run('sudo', 'sh', '-ec', `mount -o loop "$1" "$2"; cd "$2"; btrfs subvolume create @; btrfs subvolume create @home; btrfs subvolume create @part; mkdir @/home; chown -R ${process.getuid()} @ @home
      head -c 30000000 /dev/urandom > @/root.bin; head -c 50000000 /dev/urandom > @home/home.bin; btrfs subvolume snapshot @ @/snap; sync; cd /; umount "$2"
      mount -o loop,subvol=@ "$1" "$2"; mount -o subvol=@home "$(findmnt -nvo SOURCE "$2")" "$2/home"; mount -o subvol=@part "$(findmnt -nvo SOURCE "$2")" "$3"`, 'sh', img, at, part);
    const vols = await until(async () => { const { list: v } = await act('volumes'); return v.some(x => x.path === at) && v; }) ?? [];
    check('the disks to pick from', vols.filter(v => !names.includes(v.path)).map(v => `${v.path} with ${v.with.join()}`).join(', '), `${at} with ${part}, ${part} with ${at}`, 'just mounted: one disk in two places, and one more inside the first', vols.filter(v => !names.includes(v.path)).map(v => `${v.path}:${v.with}`).join() === `${at}:${part},${part}:${at}`);
    await act('scan', { volume: at });
    await until(() => now?.vol?.path === at && now.vol.scan.at && !now.vol.scan.running, 60000);
    const b = await act('tree', { path: '/', depth: 2, volume: at }).catch(() => null);
    const want = +run('sh', '-c', 'echo $(( $(stat -c %b "$1/root.bin") * 512 + $(stat -c %b "$1/home/home.bin") * 512 ))', 'sh', at);
    check('a Btrfs disk with two subvolumes', `${b?.f} files, ${b?.s} bytes, ${b?.path}`, `2 files, ${want} bytes, ${at}`, 'stat', b?.f === 2 && b.s === want && b.path === at);
    check('the first disk is still there', gb((await folder('/'))[1]), gb(whole[1]), 'its scan', (await folder('/'))[1] === whole[1]);

    await page.click('#tabs [data-tab="storage"]', 2500);
    await page.picture('storage');
    const text = await page.run(`document.getElementById('storageView').innerText`);
    check('in the page: the map', ['usr', 'opt', 'home'].filter(n => new RegExp(`^${n}$`, 'm').test(text)).join(' '), 'usr opt', 'expected', /^usr$/m.test(text) && /^opt$/m.test(text));
    await page.run(`(() => { const s = document.getElementById('stVol'); s.value = ${JSON.stringify(at)}; s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(2500);
    await page.picture('storage-other-disk');
    const other = await page.run(`document.getElementById('storageView').innerText`);
    check('in the page: the other disk', /home/.test(other) && /root\.bin/.test(other) ? 'its files' : other.slice(0, 200), 'its files', 'expected', /home/.test(other) && /root\.bin/.test(other));
    check('in the page: what the two share', `${/Used on the whole disk/.test(other)} ${await page.run(`document.getElementById('stVol').selectedOptions[0].text`)}`, `true ${at} · Shares its disk with ${part}`, 'expected', /Used on the whole disk/.test(other) && (await page.run(`document.getElementById('stVol').selectedOptions[0].text`)).endsWith(`Shares its disk with ${part}`));
    const { errors } = page;
    check('script errors in the Storage tab', errors.join(' | ') || 'none', 'none', 'expected', !errors.length);
  } finally {
    ws.close();
    if (mounted) execFileSync('sudo', ['sh', '-c', 'umount "$3" "$2/home" "$2" "$1/ram" "$1/again" 2>/dev/null; true', 'sh', join(project, 'odd'), at, part]);
    rmSync(img, { force: true });
  }
}
