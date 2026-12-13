import { copyFile, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { FPS, POSTER } from './timeline.mjs';

export const numbered = frame => String(frame).padStart(6, '0') + '.png';

export async function encodeMedia({ encode, tmp }) {
  const sequence = ['-framerate', String(FPS), '-start_number', '0', '-i', 'frames/%06d.png'];
  const size = async name => (await stat(join(tmp, name))).size;
  await encode([...sequence, '-vf', 'scale=out_color_matrix=bt709:out_range=tv,format=yuv420p',
    '-an', '-c:v', 'libx264', '-preset', 'slow', '-crf', '18', '-maxrate', '2600k', '-bufsize', '4800k',
    '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'iec61966-2-1',
    '-movflags', '+faststart', 'hero.mp4']);
  if (await size('hero.mp4') >= 8_000_000) throw Error('MP4 exceeds 8 MB');
  await copyFile(join(tmp, 'frames', numbered(POSTER)), join(tmp, 'hero-poster.png'));
  // Both passes must sample exactly the same frames. Each GIF delay is an integer centisecond.
  for (const [width, fps, delay] of [[1120,'25/2',8], [960,'25/2',8], [960,'10',10], [800,'10',10]]) {
    const sample = 'fps=' + fps + ',scale=' + width + ':-1:flags=lanczos';
    await encode([...sequence, '-vf', sample + ',palettegen=stats_mode=diff', '-frames:v', '1', '-update', '1', 'palette.png']);
    await encode([...sequence, '-i', 'palette.png', '-filter_complex',
      '[0:v]' + sample + '[v];[v][1:v]paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle',
      '-loop', '0', '-final_delay', String(delay), 'hero.gif']);
    if (await size('hero.gif') <= 6_000_000) return;
  }
  throw Error('GIF exceeds the 6 MB delivery budget');
}
