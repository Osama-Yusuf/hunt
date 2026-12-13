# Contributing to Hunt

Search [existing issues](https://github.com/Osama-Yusuf/devdock/issues) before opening one. For a bug, include the Hunt and OS versions, the shortest steps that reproduce it, and what you expected and saw. For a feature, describe the task you want to finish and where the current workflow falls short. Report vulnerabilities privately using [the security policy](SECURITY.md).

## Your first pull request

1. Fork the repo, clone your fork and create a branch from `main`. Follow [the build guide](AGENTS.md) to start the app.
2. Make one focused change. For a bug fix, add a regression test when existing tests miss the case. Use the storage fixtures described in the build guide for any cleanup test.
3. Run `npm test` from the prepared repo root and `go test ./...` in `agent/` for agent changes. For dashboard or runtime changes, run `npm run perfcheck -- --quick` before opening the PR. For dashboard or runtime changes, use the UI smoke and memory gate commands in [AGENTS.md](AGENTS.md).
4. Open a PR against `main`. Explain the change and list the checks you ran. For a visible UI change, include a demo screenshot free of personal data.

## How it fits together

**Storage scan.** Clicking Scan on the main disk in `public/js/views/storage.js` calls `sourceAction` in `public/js/view-helpers.js`. It posts to `/api/sources/storage/scan`. The route in `src-tauri/src/server.rs` reaches `src-tauri/src/sources/storage/mod.rs`. Its scan action starts a background task in `src-tauri/src/sources/storage/scan.rs`. That task walks the disk, builds the cleanup list, publishes the result and wakes the storage source.

**WebSocket update.** When a source snapshot changes, `src-tauri/src/sources/mod.rs` sends a message with type `source`, an ID and the data. The socket in `src-tauri/src/server.rs` forwards it. In the browser, `public/js/connection.js` calls the source handler wired in `public/js/dashboard.js`. That handler in `public/js/view-registry.js` stores the data by ID. If Storage is active, a storage update renders `public/js/views/storage.js` with the new snapshot.

**Cleaning a file.** Clicking Clean in the review dialog in `public/js/views/storage.js` posts each selected item ID to `/api/sources/storage/run`. In `src-tauri/src/sources/storage/cleanup.rs`, the backend looks up the ID in its scan list and rejects missing or blocked items. For deletion or Trash, `src-tauri/src/sources/storage/remove.rs` checks the path is inside the home directory, on the same disk and outside protected locations. A symlink in a parent directory also stops the action. Build folders get a fresh project-marker check before removal.

## Three uses of “agent”

- A **remote machine agent** is the Go service in `agent/`. It runs on a paired Mac or Linux machine and supplies data for Machines.
- A **detected coding agent** is an existing Claude Code, Codex or OpenCode process that `src-tauri/src/sources/coding.rs` identifies for the dashboard.
- A **Hunt-started agent** is a coding agent launched for a user selection. `src-tauri/src/sources/agents.rs` manages these headless runs in tmux and reads their events.
