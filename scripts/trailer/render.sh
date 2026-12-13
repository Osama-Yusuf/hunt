#!/bin/bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
project="$root/scripts/trailer/remotion"
cd "$root"

if [[ ! -x native/devdock-key || ! -f build.json || ! -f public/vendor/icons.json.gz || ! -f public/vendor/emoji.json.gz ]]; then
  npm ci --ignore-scripts
  npm run build:prep
fi
cargo build --manifest-path src-tauri/Cargo.toml
if [[ ! -f "$project/package-lock.json" ]]; then
  npm --prefix "$project" install --package-lock-only --ignore-scripts --no-audit --no-fund --before=2026-11-28
fi
npm --prefix "$project" ci --no-audit --no-fund
node scripts/trailer/capture.mjs "$@"

# Keep the previous exports available until all three replacements are ready.
stage=$(mktemp -d "$root/docs/.trailer-XXXXXX")
trap 'rm -rf "$stage"' EXIT
cd "$project"
chrome='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
cli=(npx --prefix "$project" --no-install remotion)
flags=(--browser-executable="$chrome" --concurrency=2)
"${cli[@]}" render src/index.jsx Hunt "$stage/master.mp4" --codec=h264 --crf=20 --pixel-format=yuv420p "${flags[@]}"
"${cli[@]}" still src/index.jsx Hunt "$stage/hero-poster.png" --frame=360 --image-format=png --browser-executable="$chrome"

ffmpeg -nostdin -loglevel error -i "$stage/master.mp4" -map 0:v:0 -c copy -movflags +faststart "$stage/hero.mp4"
gif="$stage/hero.gif"
for profile in '15 256' '15 128' '15 64' '25/2 48' '25/2 32'; do
  read -r fps colors <<< "$profile"
  sample="fps=$fps,scale=1000:625:flags=lanczos"
  ffmpeg -nostdin -loglevel error -y -i "$stage/hero.mp4" -vf "$sample,palettegen=max_colors=$colors:stats_mode=diff" \
    -frames:v 1 -update 1 "$stage/palette.png"
  ffmpeg -nostdin -loglevel error -y -i "$stage/hero.mp4" -i "$stage/palette.png" \
    -filter_complex "[0:v]${sample}[v];[v][1:v]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle" -loop 0 "$gif"
  bytes=$(wc -c < "$gif")
  if (( bytes <= 10000000 )); then break; fi
done
if (( bytes > 10000000 )); then
  echo 'GIF exceeds 10 MB at 1000 px wide.' >&2
  exit 1
fi
for file in hero.mp4 hero-poster.png hero.gif; do
  mv "$stage/$file" "$root/docs/$file"
done
echo "Rendered docs/hero.mp4, docs/hero-poster.png and docs/hero.gif ($bytes bytes)."
