# Hunt desktop trailer

## Render an existing take

From the repository root on macOS, with Node 22+, Google Chrome in Applications and FFmpeg with libx264 on PATH, run:

```sh
./scripts/trailer/render.sh
```

The renderer reads `scripts/trailer/remotion/public/live/take.mp4` and `beats.json`. Both are local recording inputs and the entire `public/live/` directory is gitignored. The first render installs the trailer's npm dependencies. Remotion uses Chrome to composite the film and loads Latin Inter from Google Fonts.

| Export | Format |
| --- | --- |
| `docs/hero.mp4` | Silent H.264, 1920 × 1200, 60 fps, 22 seconds, faststart |
| `docs/hero-poster.png` | 1920 × 1200, frame 326, with the storefront tooltip over the filtered port 3000 row |
| `docs/hero.gif` | Looping GIF, up to 1000 px wide. The encoder reduces dimensions, cadence and palette as needed to fit the 5 MB commit limit. |

Each cue records seconds into the take and a target rectangle in 1400 × 850 window points. Each point spans two source pixels. The edit in `remotion/src/edit.mjs` trims relative to the cues and accelerates the tail of each shot. The source window carries its own 10-point corner mask through the camera moves. To scrub the timeline, run `npx --no-install remotion studio src/index.jsx` from `scripts/trailer/remotion`.

## Record the desktop window

1. Prepare the app assets and build a debug app with its own bundle identifier. Run these commands from the repo root with the Tauri 2 CLI and Xcode Command Line Tools installed.

   ```sh
   npm ci
   npm run build:prep
   cargo tauri build --debug --bundles app --no-sign --config '{"identifier":"com.hunt.trailer","bundle":{"createUpdaterArtifacts":false}}'
   ```

2. Launch that bundle with a fresh demo data directory and its own port. If the trailer instance is already running, quit that instance before launching the new one.

   ```sh
   trailer_data=$(mktemp -d)
   open -n -g --env DEVDOCK_DEMO=1 --env "DEVDOCK_DATA=$trailer_data" \
     --env DEVDOCK_PORT=4011 src-tauri/target/debug/bundle/macos/Hunt.app
   ```

3. Bring the demo app forward, unlock it with Touch ID and dismiss onboarding. Use Hunt's dark appearance and the flat Ports table. Put the entire window on the primary 2× Retina display at 1400 × 850 points. To set the exact size from Terminal:

   ```sh
   osascript -e 'tell application "System Events" to set size of front window of (first application process whose bundle identifier is "com.hunt.trailer") to {1400, 850}'
   ```

4. Grant the recording terminal Screen Recording and Accessibility access in macOS System Settings. List AVFoundation devices and run the recorder, passing the name or index of the primary display. FFmpeg prints the device list to stderr.

   ```sh
   ffmpeg -hide_banner -f avfoundation -list_devices true -i ""
   node scripts/trailer/live/live-take.mjs "Capture screen 0"
   ```

   The recorder compiles `live/input.swift`, locates the trailer window and drives its real cursor and keyboard. A separate demo server and Chrome mirror provide the control coordinates. FFmpeg records the display with the cursor included and crops to the window. Leave the window visible, stationary and focused until the recorder exits.

   A completed recording replaces the two files in `remotion/public/live/`. To keep the current take, pass a fresh output directory as the second argument and copy the selected pair into `public/live/` before rendering. Review the first frame, the owner tooltip and the disk-map cut if the window layout or tab timing changes.

The independent README screenshot gallery still uses the demo dashboard. To refresh it alongside the film, run `./scripts/trailer/render.sh --screenshots`.
