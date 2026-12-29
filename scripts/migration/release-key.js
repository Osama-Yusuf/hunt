// Existing installations trust the original key.
const fs = require('fs'), os = require('os'), path = require('path');
const keyPath = dir => path.join(os.homedir(), '.config', dir, 'release-key.pem');
const KEY = process.env.HUNT_RELEASE_KEY ?? process.env.DEVDOCK_RELEASE_KEY ??
  (fs.existsSync(keyPath('hunt')) || !fs.existsSync(keyPath('devdock')) ? keyPath('hunt') : keyPath('devdock'));
const NS = 'hunt-release';
module.exports = { KEY, NS };
