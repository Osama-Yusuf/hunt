// Writes the data behind the machine icon picker and Browse apps into public/vendor/ (generated, not committed),
// gzipped: the server sends it as is with Content-Encoding: gzip, so the app ships 1/3 of the bytes.
//   icons.json.gz  [slug, title, hex, svg path, aka] for every Simple Icons brand (CC0)
//   app-icons.json.gz  [slug, svg path] for the brands in the Browse apps catalog only: that page
//                  would otherwise read all of them to draw a few
//   emoji.json.gz  [emoji, name, group] in Unicode order
const fs = require('fs');
const zlib = require('zlib');
const path = require('path');
const out = path.join(__dirname, '..', 'public', 'vendor');
const nm = path.join(__dirname, '..', 'node_modules'), si = path.join(nm, 'simple-icons');
const icons = JSON.parse(fs.readFileSync(path.join(si, 'data', 'simple-icons.json'), 'utf8')).map(i => {
  const svg = fs.readFileSync(path.join(si, 'icons', `${i.slug}.svg`), 'utf8');
  return [i.slug, i.title, i.hex, svg.match(/ d="([^"]+)"/)[1], (i.aliases?.aka || []).join(' ')];
});
const emoji = Object.entries(JSON.parse(fs.readFileSync(path.join(nm, 'unicode-emoji-json', 'data-by-emoji.json'), 'utf8'))).map(([e, d]) => [e, d.name, d.group]);
const wanted = new Set(JSON.parse(fs.readFileSync(path.join(__dirname, '..', 'src-tauri/src/sources/containers/apps/catalog.json'), 'utf8')).map(a => a.icon));
fs.mkdirSync(out, { recursive: true });
const gz = (name, data) => {
  fs.rmSync(path.join(out, name), { force: true }); // the old uncompressed copy
  fs.writeFileSync(path.join(out, `${name}.gz`), zlib.gzipSync(JSON.stringify(data), { level: 9 }));
};
gz('icons.json', icons);
gz('app-icons.json', icons.filter(i => wanted.has(i[0])).map(i => [i[0], i[3]]));
gz('emoji.json', emoji);
console.log(`pickers: ${icons.length} icons, ${emoji.length} emoji`);
