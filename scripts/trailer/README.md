# Hunt desktop trailer

The camera stays on one 1400 × 850 point desktop window. The recorder clicks Home’s memory-leak card, searches for port 3000 and kills it, closes a tmux session, stops a container, quits Zed, stops a coding agent, stops a remote container, cleans selected storage and runs a scheduled job. Each action uses the dashboard and its normal confirmation when one exists.

## Build and launch

Use macOS, Node 22+, Xcode Command Line Tools, the Tauri 2 CLI, Google Chrome in Applications and FFmpeg with AVFoundation, libx264 and ffprobe on PATH. In the repo root:

```sh
npm ci
npm run build:prep
cargo build --manifest-path src-tauri/Cargo.toml
(cd src-tauri && cargo tauri build --debug --bundles app --no-sign \
  --config '{"identifier":"com.hunt.trailer","bundle":{"createUpdaterArtifacts":false}}')
```

Quit any previous **trailer instance**. Run this launch block for **each take**, including retries. The fresh data directory resets settings and the fresh local origin gives the webview default filters and selections. Port notifications are off so they leave action results visible.

```sh
trailer_data=$(mktemp -d)
trailer_port=$(node -p "require('node:crypto').randomInt(20000, 30000)")
printf '%s\n' '{"notifications":false,"theme":"dark","palette":"hunt"}' > "$trailer_data/devdock-settings.json"
open -n --env DEVDOCK_DEMO=1 --env "DEVDOCK_DATA=$trailer_data" \
  --env "DEVDOCK_PORT=$trailer_port" src-tauri/target/debug/bundle/macos/Hunt.app
```

Unlock Hunt with Touch ID. Place its entire window on the primary 2× Retina display. The recorder expects 1400 × 850 points at the default page zoom. Set the window size with:

```sh
osascript -e 'tell application "System Events" to set size of front window of (first application process whose bundle identifier is "com.hunt.trailer") to {1400, 850}'
```

## Record and render

Grant the recording terminal Accessibility and Screen Recording access. To list display devices, run `ffmpeg -hide_banner -f avfoundation -list_devices true -i ""`. From the repo root, substitute the primary display’s device name if it differs:

```sh
node scripts/trailer/live/live-take.mjs "Capture screen 0"
./scripts/trailer/render.sh
```

Leave Hunt visible and stationary. The recorder activates the demo bundle, checks its PID and drives real CGEvents. An independent demo server and headless Chrome mirror receive the same inputs. The driver checks native controls and success messages through Accessibility. A failed check stops the recording. Restart the trailer instance before retrying.

The default output directory is `scripts/trailer/remotion/public/live/`. Pass a new directory as the recorder’s second argument to keep alternative takes. For rendering, put the three matching files together in `public/live/`:

- `take.mp4` contains the whole native window and cursor at 2× resolution.
- `beats.json` records each caption as `{name, t, caption}`, with `t` in raw video seconds.
- `travel.json` records the measured duration and cursor travel intervals. The film targets 42 seconds including the end card, accelerating cursor travel up to 1.5×. Actual duration follows the take.

The renderer installs its dependencies on first use and loads Latin Inter from Google Fonts. It writes the silent 1920 × 1200, 60 fps film to `docs/hero.mp4`, a still to `docs/hero-poster.png` and a looping GIF to `docs/hero.gif`. Scrub the film in Remotion Studio with `npx --no-install remotion studio src/index.jsx` from `scripts/trailer/remotion`. To also refresh the independent README screenshot gallery, use `./scripts/trailer/render.sh --screenshots`.
