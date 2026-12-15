const test = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

test('release seals and verifies the volume icon before signing and notarizing', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hunt-release-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const write = (file, body, mode) => {
    const dest = path.join(root, file);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, body, { mode });
  };
  const stub = (name, body) => write('bin/' + name, '#!/bin/sh\nset -eu\n' + body, 0o755);
  for (const script of ['scripts/release.sh', 'scripts/migration/release.sh']) {
    write(script, fs.readFileSync(require.resolve('../' + script)));
  }
  write('package.json', '{"version":"1"}');
  write('src-tauri/icons/icon.icns', 'fixture app icon');
  const bundle = 'src-tauri/target/release/bundle/';
  // The mocked bundler emits a placeholder. Check that the release runs
  // archive verification against the artifact that will be published.
  write('tests/update-migration.test.js', `
    const fs = require('node:fs');
    require('node:assert/strict').equal(fs.readFileSync(process.env.HUNT_TEST_ARCHIVE, 'utf8'), 'updater');
    fs.appendFileSync(process.env.LOG, 'verified updater\\n');
  `);
  write(bundle + 'macos/Hunt.app.tar.gz', 'updater');
  write(bundle + 'macos/Hunt.app.tar.gz.sig', 'signature');
  write(bundle + 'dmg/Hunt_1_aarch64.dmg', 'original layout');
  for (const tool of ['cargo', 'npm']) stub(tool, 'exit 0');
  stub('security', 'echo \'1) "Developer ID Application: Fixture"\'');
  stub('uname', 'echo arm64');
  stub('codesign', 'echo "codesign $*" >> "$LOG"');
  stub('xcrun', 'echo "$1 $2 $3" >> "$LOG"');
  stub('SetFile', '[ "$1 $2" = "-a C" ] && touch "$3/custom-icon"');
  stub('GetFileInfo', '[ "$1" = -aC ] && [ -f "$2/custom-icon" ] && echo 1');
  // Model each image as a file, with its volume contents archived on detach.
  stub('hdiutil', `
case "$1" in
  convert) [ "$3" = -format ] && [ "$5" = -o ]; cp "$2" "$6"; echo "$4" >> "$LOG" ;;
  attach)
    for mount in "$@"; do :; done
    if [ "$3" = -readonly ]; then tar -xf "$2" -C "$mount"; fi
    echo "$2" > "$TMPDIR/image"
    echo "$3" >> "$LOG" ;;
  detach)
    if [ -f "$2/.VolumeIcon.icns" ]; then
      tar -cf "$(cat "$TMPDIR/image")" -C "$2" .VolumeIcon.icns custom-icon
      rm "$2/.VolumeIcon.icns" "$2/custom-icon"
    fi ;;
  *) exit 1 ;;
esac`);
  const log = path.join(root, 'commands');
  execFileSync('/bin/sh', [path.join(root, 'scripts/release.sh')], { env: {
    PATH: path.join(root, 'bin') + ':' + path.dirname(process.execPath) + ':/usr/bin:/bin',
    HOME: root, TMPDIR: root, LOG: log, HUNT_SIGN_IDENTITY: 'Developer ID Application: Fixture',
    TAURI_SIGNING_PRIVATE_KEY: 'fixture', APPLE_API_KEY: 'fixture', APPLE_API_ISSUER: 'fixture', APPLE_API_KEY_PATH: 'fixture',
  } });
  const dmg = 'dist/app/Hunt-1-arm64.dmg';
  const commands = fs.readFileSync(log, 'utf8').trim().split('\n');
  assert.ok(commands.includes('verified updater'));
  assert.deepEqual(commands.slice(-8), ['UDRW', '-readwrite', 'UDZO', '-readonly',
    'codesign --force --timestamp -s Developer ID Application: Fixture ' + dmg,
    'codesign --verify ' + dmg, 'notarytool submit ' + dmg, 'stapler staple ' + dmg]);
  assert.equal(execFileSync('tar', ['-xOf', path.join(root, dmg), '.VolumeIcon.icns'], { encoding: 'utf8' }), 'fixture app icon');
});
