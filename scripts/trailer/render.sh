#!/bin/bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
project="$root/scripts/trailer/remotion"
cd "$root"

case "${1:-}" in
  --screenshots)
    if [[ ! -x native/devdock-key || ! -f build.json || ! -f public/vendor/icons.json.gz || ! -f public/vendor/emoji.json.gz ]]; then
      npm ci --ignore-scripts
      npm run build:prep
    fi
    cargo build --manifest-path src-tauri/Cargo.toml
    node scripts/trailer/screenshots.mjs
    ;;
  "") ;;
  *) echo 'Usage: render.sh [--screenshots]' >&2; exit 2 ;;
esac

for file in take.mp4 beats.json travel.json; do
  if [[ ! -s "$project/public/live/$file" ]]; then
    echo "Missing live/$file. See scripts/trailer/README.md to record a take." >&2
    exit 1
  fi
done
if [[ ! -x "$project/node_modules/.bin/remotion" ]]; then
  npm --prefix "$project" install --no-audit --no-fund --before=2026-11-28
fi

# Keep the previous exports available until all three replacements are ready.
stage=$(mktemp -d "$root/docs/.trailer-XXXXXX")
trap 'rm -rf "$stage"' EXIT
cd "$project"
chrome='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
cli=("$project/node_modules/.bin/remotion")
flags=(--browser-executable="$chrome" --concurrency=2)
"${cli[@]}" render src/index.jsx Hunt "$stage/master.mp4" --codec=h264 --crf=20 --pixel-format=yuv420p "${flags[@]}"
"${cli[@]}" still src/index.jsx Hunt "$stage/hero-poster.png" --frame=326 --image-format=png --browser-executable="$chrome"

ffmpeg -nostdin -loglevel error -i "$stage/master.mp4" -map 0:v:0 -c copy -movflags +faststart "$stage/hero.mp4"
gif="$stage/hero.gif"
# The repository's commit hook limits individual files to 5 MB.
for profile in '1000 15 128' '896 15 96' '800 25/2 64' '800 25/2 48' '720 10 48'; do
  read -r width fps colors <<< "$profile"
  filter="fps=$fps,scale=$width:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=$colors:stats_mode=diff[p];[b][p]paletteuse=dither=none:diff_mode=rectangle"
  ffmpeg -nostdin -loglevel error -y -i "$stage/hero.mp4" -filter_complex "$filter" -loop 0 "$gif"
  bytes=$(wc -c < "$gif")
  if (( bytes <= 5000000 )); then break; fi
done
if (( bytes > 5000000 )); then
  echo 'GIF exceeds the repository file-size limit.' >&2
  exit 1
fi
for file in hero.mp4 hero-poster.png hero.gif; do
  mv "$stage/$file" "$root/docs/$file"
done
echo "Rendered docs/hero.mp4, docs/hero-poster.png and docs/hero.gif ($bytes bytes)."
