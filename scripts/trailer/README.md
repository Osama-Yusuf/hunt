# Hunt README trailer

On macOS, install Node 22+, Rust, Xcode Command Line Tools, Google Chrome in Applications, and FFmpeg with libx264 on PATH. From the repository root, regenerate the trailer and all 15 dashboard screenshots with one command.

```sh
npm ci --ignore-scripts && npm run build:prep && cargo build --manifest-path src-tauri/Cargo.toml && node scripts/trailer/render.mjs
```

On a prepared checkout, run `node scripts/trailer/render.mjs`. The renderer starts its own authenticated loopback demo server and Chrome profile inside a temporary directory. Allow several GB of temporary space for the numbered PNGs. Ctrl-C stops the children and cleans up.

The 22.4-second silent master is `docs/hero.mp4` at 1600 × 1000, 60 fps. The GIF starts at 1120 × 700 and 12.5 fps. The encoder retries at smaller sizes if needed to meet 6 MB. Frame 360 is the full-resolution `docs/hero-poster.png`. The dashboard stills use their original 1440 × 900 framing with a Hunt title bar. A successful render replaces the media in `docs/` and removes the retired demo GIF if the README has dropped its reference.

## How the capture works

`dashboard.mjs` reads the repository's demo seed, fixes its dates, disables live updates and captures the real UI at each interaction. Each source image passes the private-path guard before entering the compositor. The renderer types into Ports and activates the storefront session's open action. Two page-local fixtures supply the terminal transcript and the successful Stop response. Storage opens Clean to display the estimate for `mobile-api/target`.

`timeline.mjs` specifies cuts and easing in integer frames. In a blank page with virtual time paused, `stage.mjs` positions the window, detail crops, pointer, spotlight and captions using each source element's measured bounds. Chrome screenshots every frame, including holds. Frame 1343 must match frame zero before encoding begins. Typography uses the local system sans and monospace fonts. The end card uses `assets/icon.svg`.

Run the offline checks with `node --test scripts/trailer/timeline.test.mjs`. For visual review, play the GIF at 600 px wide and pause at 6 seconds to check the port, project and branch. Play the MP4 through the terminal and Stop sequence, then watch the end card loop back to the opening question.

The README embeds the GIF in a relative `<picture>`, requests the owner poster for reduced motion and links to the repository MP4 for HD playback. GitHub documents picture and relative image support, GIF motion preferences, and a separate upload flow for video attachments. [README image support](https://docs.github.com/en/get-started/writing-on-github/getting-started-with-writing-and-formatting-on-github/basic-writing-and-formatting-syntax#the-picture-element) · [Motion preferences](https://docs.github.com/en/account-and-profile/how-tos/account-settings/managing-accessibility-settings#managing-motion) · [Video attachments](https://docs.github.com/en/get-started/writing-on-github/working-with-advanced-formatting/attaching-files)
