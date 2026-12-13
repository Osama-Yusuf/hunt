# Hunt launch film

From the repository root on macOS, run the following command.

```sh
./scripts/trailer/render.sh
```

Install Node 22+, Rust, Xcode Command Line Tools, Google Chrome in Applications, and FFmpeg with libx264 on PATH. The wrapper prepares the Hunt assets if needed, builds the debug demo server, installs the isolated Remotion package with npm ci, captures the UI, and renders all three exports. Allow several GB of temporary space, loopback for Hunt and Chrome, and network access for npm and the Latin Inter font. If the project lockfile is absent, the wrapper resolves it once using the exact direct pins and a November 28, 2026 registry cutoff.

| Output | Format |
| --- | --- |
| `docs/hero.mp4` | 1920 × 1200, 60 fps, 22.4 s, silent H.264, CRF 20, faststart |
| `docs/hero-poster.png` | Remotion still at frame 360, during the owner hold |
| `docs/hero.gif` | Looping 1000 × 625 palette GIF, 15 fps, ≤10,000,000 bytes. The encoder reduces the palette first, then tries 12.5 fps if needed. |

## Capture and edit

`capture.mjs` uses the temporary home, authenticated demo server, Chrome profile, and visible-path privacy check in `session.mjs`. Chrome paints a 1280 × 800 CSS viewport at device scale factor 2, yielding 2560 × 1600 source pixels. Each numbered PNG samples the real dashboard after the scheduled mouse or keyboard event. The capture steps native CSS transitions at 60 Hz and waits for paint. The final PNG of each clip doubles as its full-resolution reading hold.

The terminal and Stop shots use two page-local demo fixtures. Hunt opens its own xterm modal with seeded storefront output. Home runs its normal Stop confirmation and toast after a fixture acknowledges PID 41388. Storage selects the seeded build directory to preview its size. The capture checks the filtered row, group, branch, and native hover tooltip, then checks the owner PNG for contrast inside the label bounds.

`remotion/public/clips/manifest.json` points to the last successful take. It contains the CSS-pixel viewport, element boxes, and sampled pointer positions. The composition fits the complete subject inside the chrome and holds the camera on the owner from the end of the push through 7.2 seconds. The terminal and Stop payoffs each use their original on-screen position. The four montage cuts share a window and caption baseline. The final dissolve lands on the opening frame.

To edit after capture, open Studio from the project directory.

```sh
cd scripts/trailer/remotion
npx --no-install remotion studio src/index.jsx
```

For a quick poster check, run this in the same directory.

```sh
npx --no-install remotion still src/index.jsx Hunt /tmp/hunt-owner.png --frame=360 \
  --browser-executable="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
```

Review the owner at 600 px playback width. Check that the group and branch read clearly, the terminal shows its prompt, and the confirmation clears before the toast appears. To refresh the separate README screenshot gallery as well, use `./scripts/trailer/render.sh --screenshots` from the repo root. Captures, trailer exports, and node_modules are gitignored.
