// native/hunt-media.swift against media made on the spot (fixtures/make-media.swift): what must
// survive a compress, and what must be refused. macOS only, like the helper.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn, spawnSync, execFileSync } = require('node:child_process');

const helper = path.join(__dirname, '../native/hunt-media');
const skip = process.platform !== 'darwin' && 'macOS only';
const dir = skip ? '' : fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'hunt-media-'));
const at = name => path.join(dir, name);
const lines = out => out.trim().split('\n').map(l => JSON.parse(l));
const run = (...args) => { const r = spawnSync(helper, args, { encoding: 'utf8', timeout: 180000 }); return { code: r.status, ...lines(r.stdout).at(-1) }; };

test.before(() => {
  if (skip) return;
  process.env.HOME = process.env.HUNT_STORAGE_ROOT = dir; // for the helpers it starts
  const make = at('make');
  execFileSync('swiftc', ['-suppress-warnings', path.join(__dirname, 'fixtures/make-media.swift'), '-o', make]);
  execFileSync(make, [dir], { timeout: 120000 });
  fs.utimesSync(at('clip.mov'), 1.5e9, 1.5e9);
  fs.chmodSync(at('clip.mov'), 0o600);
});
test.after(() => { if (dir) fs.rmSync(dir, { recursive: true, force: true }); });

// tracks a player offers as one choice share a number in their header
const choices = file => { const b = fs.readFileSync(file), all = []; for (let i = b.indexOf('tkhd'); i > 0; i = b.indexOf('tkhd', i + 4)) all.push(b.readUInt16BE(i + (b[i + 4] ? 50 : 38))); return all.filter(Boolean); };

test('a video keeps its shape, length, both sound tracks, dates and permissions', { skip }, () => {
  const was = run('probe', at('clip.mov'));
  assert.deepEqual([was.width, was.height, was.audio, was.duration], [360, 640, 2, 3], 'the turned picture is upright');
  for (const preset of ['smallest', 'share']) {
    const out = at(`${preset}.${was.presets[preset].ext}`), tried = run('try', at('clip.mov'), preset, dir);
    assert.ok(fs.statSync(tried.before).size && fs.statSync(tried.after).size);
    const made = run('compress', at('clip.mov'), out, preset);
    assert.equal(made.done, true, JSON.stringify(made));
    assert.deepEqual(made.lost, []);
    assert.ok(made.size < fs.statSync(at('clip.mov')).size * 0.8);
    assert.ok(Math.abs(tried.size / made.size - 1) < 0.25, `said ${tried.size}, made ${made.size}`);
    const now = run('probe', out);
    assert.deepEqual([now.width, now.height, now.audio, Math.round(now.duration), now.codec], [360, 640, 2, 3, preset === 'share' ? 'H.264' : 'HEVC']);
    const langs = choices(out);
    assert.ok(langs.length === 2 && langs[0] === langs[1], `the language menu: ${langs}`);
    const s = fs.statSync(out);
    assert.deepEqual([s.mtimeMs, s.mode & 0o777], [1.5e12, 0o600]);
  }
});

test('sound may outlast the picture, or start before it', { skip }, () => {
  for (const name of ['sound-longer', 'picture-late']) {
    const from = at(`${name}.mov`), out = at(`${name}-small.mov`), tried = run('try', from, 'smaller', dir), made = run('compress', from, out, 'smaller');
    assert.ok(tried.size > 0 && fs.statSync(tried.before).size, `${name}: ${JSON.stringify(tried)}`);
    assert.equal(made.done, true, `${name}: ${made.error}`);
    assert.ok(Math.abs(run('probe', out).duration - 6) < 0.15, name);
  }
});

test('a photo keeps its turn and colour profile', { skip }, () => {
  const ext = run('probe', at('photo.jpg')).presets.smaller.ext, out = at('photo-small.' + ext);
  assert.equal(run('compress', at('photo.jpg'), out, 'smaller').done, true);
  const now = run('probe', out);
  assert.deepEqual([now.width, now.height], [360, 640]);
  assert.match(execFileSync('sips', ['-g', 'profile', out], { encoding: 'utf8' }), /Display P3/);
});

// a WAV whose channels each play at half the level of the one before
function speakers(name, mask) {
  const n = mask.toString(2).replace(/0/g, '').length, frames = 48000, h = Buffer.alloc(68), d = Buffer.alloc(frames * n * 2);
  for (let f = 0; f < frames; f++) for (let c = 0; c < n; c++) d.writeInt16LE(Math.round(Math.sin(f / 85) * 28000 / 2 ** c), (f * n + c) * 2);
  h.write('RIFF'); h.writeUInt32LE(60 + d.length, 4); h.write('WAVEfmt ', 8); h.writeUInt32LE(40, 16);
  h.writeUInt16LE(0xfffe, 20); h.writeUInt16LE(n, 22); h.writeUInt32LE(48000, 24); h.writeUInt32LE(96000 * n, 28); h.writeUInt16LE(n * 2, 32); h.writeUInt16LE(16, 34);
  h.writeUInt16LE(22, 36); h.writeUInt16LE(16, 38); h.writeUInt32LE(mask, 40); Buffer.from('0100000000001000800000aa00389b71', 'hex').copy(h, 44);
  h.write('data', 60); h.writeUInt32LE(d.length, 64);
  fs.writeFileSync(at(name), Buffer.concat([h, d]));
  return n;
}
function levels(file, n) {
  const wav = at('levels.wav');
  execFileSync('afconvert', ['-f', 'WAVE', '-d', 'LEI16', file, wav]);
  const b = fs.readFileSync(wav), d = b.subarray(b.indexOf('data') + 8), top = Array(n).fill(0);
  for (let i = 24000 * n; i < 26000 * n; i++) top[i % n] = Math.max(top[i % n], d.readInt16LE(i * 2)); // mid-file
  return top;
}

test('surround sound keeps every speaker, or is refused', { skip }, () => {
  for (const [name, mask, preset, order] of [
    ['5.1', 0x3f, 'same', [2, 0, 1, 4, 5, 3]], ['5.1', 0x3f, 'smaller', [2, 0, 1, 4, 5, 3]], ['5.0', 0x37, 'smaller', [2, 0, 1, 3, 4]], ['4.0', 0x107, 'same', [2, 0, 1, 3]],
    // Apple's encoders take these and leave two speakers silent
    ['7.1', 0x63f, 'smaller'], ['7.1', 0x63f, 'same'], ['quad', 0x33, 'smaller'], ['4.0', 0x107, 'smaller'],
  ]) {
    const out = at(`${name}-${preset}.m4a`), n = speakers(name + '.wav', mask), r = run('compress', at(name + '.wav'), out, preset);
    if (!order) { assert.match(r.error || 'compressed', /speakers/, `${name} ${preset}`); assert.equal(fs.existsSync(out), false); continue; }
    assert.equal(r.done, true, `${name} ${preset}: ${r.error}`);
    levels(out, n).forEach((v, i) => assert.ok(Math.abs(v / (28000 / 2 ** order[i]) - 1) < 0.1, `${name} ${preset} speaker ${i}: ${v}`));
  }
});

test('what macOS cannot read is refused in words, and nothing is written', { skip }, () => {
  fs.writeFileSync(at('fake.mov'), 'not a video');
  const r = run('compress', at('fake.mov'), at('fake-out.mov'), 'smaller');
  assert.equal(r.code, 1);
  assert.ok(r.error);
  assert.equal(fs.existsSync(at('fake-out.mov')), false);
});

test('when Hunt goes away mid-video, both of the writer\'s files go', { skip }, async () => {
  const into = at('quit');
  fs.mkdirSync(into);
  const hunt = spawn(helper, ['compress', at('clip.mov'), path.join(into, 'new.mov'), 'same'], { stdio: ['ignore', 'pipe', 'ignore'] });
  hunt.stdout.destroy(); // as when the reader dies: the next progress line finds nobody
  assert.equal(await new Promise(r => hunt.on('exit', r)), 3);
  assert.deepEqual(fs.readdirSync(into), []);
});

test('when Hunt goes away the half file goes with it', { skip }, async () => {
  // the shell plays Hunt: it starts a tool through the helper, then dies
  const out = at('half.mkv'), hunt = spawn('/bin/sh', ['-c', `'${helper}' run '${out}' /bin/sh -c 'echo $$ > "$1"; exec sleep 60' _ '${out}' & wait`], { stdio: 'ignore' });
  for (let n = 0; !(fs.existsSync(out) && fs.readFileSync(out, 'utf8').trim()); n++) { assert.ok(n < 1000 && hunt.exitCode === null, 'the tool never started'); await new Promise(r => setTimeout(r, 20)); }
  const tool = Number(fs.readFileSync(out, 'utf8'));
  hunt.kill('SIGKILL');
  for (let n = 0; fs.existsSync(out) && n < 250; n++) await new Promise(r => setTimeout(r, 40));
  assert.equal(fs.existsSync(out), false);
  assert.throws(() => process.kill(tool, 0), { code: 'ESRCH' });
});
