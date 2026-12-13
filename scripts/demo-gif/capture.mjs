// Preserve the original command for regenerating the trailer and README gallery.
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

const script = fileURLToPath(new URL('../trailer/render.sh', import.meta.url));
const result = spawnSync(script, ['--screenshots'], {stdio:'inherit'});
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
