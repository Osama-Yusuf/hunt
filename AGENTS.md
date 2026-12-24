# Working on Hunt

## Repo map

- `src-tauri/src/app.rs` starts the desktop app. `server.rs` in the same directory serves the dashboard, API and WebSocket.
- `src-tauri/src/sources/` holds the data and actions for each source. The disk walker lives in `src-tauri/src/walk.rs`.
- `src-tauri/src/linux/`, `windows/` and `other/` (both) hold what replaces the Mac's modules on those systems, picked in `lib.rs`. `other/page.rs` leaves out of the dashboard what isn't ready there.
- `public/index.html`, `public/css/` and `public/js/` make up the dashboard. Tab views live in `public/js/views/`. `views/` holds the lock and history pages.
- `agent/` is the Go program for remote machines. `native/hunt-key.swift` is the native helper.
- `tests/` and `test/` hold Node tests. Rust tests live beside the Rust code. Go tests live in `agent/`.
- `scripts/` holds picker generation, release packaging and the performance checks. CI runs from `.github/workflows/`.

## Build

Use macOS with Rust and Cargo, Node and npm, and Xcode Command Line Tools. CI uses Node 22. For the remote agent, use Go 1.23 or later and run `go build .` in `agent/`.

From the repo root, run `npm ci` and then `npm start`. Startup builds the Swift helper, build metadata and picker data before launching the app. To package the app and disk image, run the following commands.

```sh
cargo install tauri-cli --version '^2' --locked
npm run build:mac
```

The bundles land in `src-tauri/target/release/bundle/`.

## Tests and local data

Storage tests must use a disposable fixture. Resolve its physical path first so no parent is a symlink. Set the test process's `HOME` to a fake home inside it and `HUNT_STORAGE_ROOT` to the fixture root. Stub external cleanup tools. Never run cleans against real data. See the isolated child process in `src-tauri/src/sources/storage/clean_tests.rs`.

For screenshots or a manual UI check, run this from the prepared repo root. Open the link it prints. Use browser serve mode only with demo data.

```sh
(cd src-tauri && HUNT_DATA="$(mktemp -d)" HUNT_DEMO=1 HUNT_PORT=4010 cargo run -- serve)
```

Run the desktop and agent tests from the repo root.

```sh
npm run build:prep
npm test
(cd agent && go test ./...)
```

`npm test` runs the Node tests followed by Cargo tests. Before a PR that touches the dashboard or runtime, run `npm run perfcheck -- --quick` (about 12 minutes). It compares against the merge base with `origin/main`, so in a fork, pass `--base upstream/main` after fetching upstream.

For the UI smoke test and the memory gate, follow [docs/memory-gate.md](docs/memory-gate.md).

## Code and commits

Follow the surrounding module. Rust uses snake_case for functions and modules. Source actions return `ApiResult`. Dashboard scripts use plain JavaScript, camelCase functions and two-space indentation. Register tab views in `HuntViews` and use `esc` when inserting text into HTML. Format Go with `gofmt`.

Use Conventional Commits with a subject of 72 characters or fewer, such as `fix(storage): refresh the map after cleanup`. Keep each commit focused on one change.
