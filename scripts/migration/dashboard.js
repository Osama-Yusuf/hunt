// TODO: Remove the old script URL handlers after the next release.
// A navigation can receive its HTML before the swap and its scripts after it.
// Route that document back through the server to load one complete dashboard.
const fs = require('node:fs');
const path = require('node:path');
const root = path.resolve(__dirname, '../..');
const stage = path.join(root, 'build/dashboard-swap');

for (const template of ['public/index.html', 'views/history.html']) {
  const html = fs.readFileSync(path.join(root, template), 'utf8');
  const page = html.replace(/src="\/js\/([^"]+)"/g, (_, file) => {
    const previous = path.join(stage, 'public/js', file);
    fs.mkdirSync(path.dirname(previous), { recursive: true });
    fs.writeFileSync(previous, 'location.reload();\n');
    return `src="/ui/${file}"`;
  });
  const output = path.join(stage, template);
  fs.mkdirSync(path.dirname(output), { recursive: true });
  fs.writeFileSync(output, page);
}
