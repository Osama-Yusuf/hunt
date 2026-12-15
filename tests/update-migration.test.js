const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const tauri = path.join(__dirname, '../src-tauri');
const resources = require('../src-tauri/tauri.conf.json').bundle.resources;
const compat = require('../src-tauri/tauri.macos.conf.json').bundle.macOS.files;

test('a swapped bundle serves the same signed helper to both processes', () => {
  const source = Object.keys(resources).find(file => resources[file] === 'native/hunt-key');
  const previous = compat['Resources/native/devdock-key'];
  assert.equal(previous, source);
  const helper = path.resolve(tauri, previous);
  fs.accessSync(helper, fs.constants.X_OK);
  if (process.platform === 'darwin') execFileSync('codesign', ['--verify', '--strict', helper]);
});
