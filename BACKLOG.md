# Hunt backlog

Ordered by what should happen next. Score = impact (1-5) x urgency (1-5), with a note on why.
"Killer" marks features that could make people pick Hunt over alternatives.

## Now: in progress, finish first

| # | Item | Score | Why |
|---|------|-------|-----|
| 1b | Clean follow-ups from PR #79 round 4: rescan block lost if a scan overlaps the clean or the request drops; "free after" with remote Docker; legacy Docker history credits | 10 | Edge accounting only, nothing deleted wrongly |
| 2b | Jump follow-ups from PR #78 round 3: herdr desktop-only panes hide "Show in terminal"; tmux inside an hc terminal not raised; client-scoped tmux active-pane | 8 | Rare setups |
| 5 | Test every change visually and end to end before shipping (screenshots per screen, fake HOME for cleans) | 20 | Process rule, not a feature; the CI gate (#4) is done |

## Next: highest value

| # | Item | Score | Why |
|---|------|-------|-----|
| 11 | Alerts and notifications (Mac, ntfy, Discord, Slack, webhook, Uptime Kuma push), offline machine alerts, pinned port up/down | 15 | Milestone 3 |
| 28 | Create a 1280×640 social preview image | 12 | Show the port lookup when someone shares the repo |
| 29 | Post a Show HN launch | 12 | Introduce the app with the port 3000 demo |
| 30 | Submit to the r/macapps App Pile | 12 | Reach people looking for Mac utilities |
| 7 | Kubernetes part 2: create a local cluster (kind, minikube, k3d/k3s, Rancher Desktop) with sane defaults and optional custom config | 12 | Part 1 shipped |
| 12 | Machines parity step 3 part 2: Containers + Docker cleanup UI + Ports on remote machines; then part 3 Sessions over SSH | 12 | Agent data already shipped, UI missing |
| 31 | Open listing PRs for awesome-mac and open-source-mac-os-apps | 9 | Help people discover Hunt after launch |

## Later

| # | Item | Score | Why |
|---|------|-------|-----|
| 13 | **Killer:** Large media finder in Storage (video/audio/images by size and age) + strong compression with presets, research prior art first (HandBrake, ffmpeg presets, ImageOptim, Squoosh) and integrate, not reinvent | 12 | Big space wins for non-dev users too |
| 15 | Container marketplace (one-click common services) and cleaner Containers/k8s mode switch | 9 | After 7 |
| 16 | AI orb (Milestone 4) | 9 | Fun, not urgent |
| 17 | S.M.A.R.T. disk health, opt-in (agent sudo rule for smartctl only) | 8 | Homelab value |
| 18 | Remote Storage: Docker images/build cache clean, disk map via SSH `du -x`, apt/journal cleans | 8 | After 12 |
| 19 | Run dev servers per project (package.json scripts, Procfile), restart on crash, logs, port-conflict "stop and run" | 8 | From devdash ideas |
| 20 | API-equivalent cost from local Claude/Codex transcripts; usage % in the menu bar | 6 | Nice to have |
| 21 | Process details: children, connections, open files, env; resume ended agent sessions | 6 | Nice to have |
| 22 | Antivirus | ? | Needs a design talk first |
| 23 | Windows and Linux desktop support for the app itself | ? | Large; decide after 6 and 7 |
| 24 | **Marketplace:** one-click cron and automation recipes, storage cleanup presets, one-click self-hosted apps, one-click k8s clusters from Containers. Works out of the box; modern, distinctive design and layout with subtle animation | ? | One place to start anything Hunt can run |

## Done recently

| Backlog # | Item | PRs |
|---|------|-----|
| 27 | Homebrew tap: `brew install --cask osama-yusuf/tap/hunt` | [homebrew-tap](https://github.com/Osama-Yusuf/homebrew-tap) |
| 26 | Rename the app to Hunt and replace its icon | #155 |
| 25 | Demo GIF and README pitch | #154 |
| 4 | Unit tests in CI and a UI smoke test for each tab | #136, #139 |
| 8 | Accurate hardlink and clone sizes in Storage | #137 |
| 8 | Free-space total, fast first Storage pass and Kubernetes keyboard controls | #143 |
| 9 | README, screenshots and seeded demo storage | #144 |
| 10 | First-run tab picker with live counts | #141 |
| 2 | Jump to the right Rex tab and hint when Remote Control is off | #146, #148 |
| | Critical safety fixes for cleanup staging, static file containment and PID checks | #150 |
| | Split storage and dashboard code, add per-action refresh rules and typed request bodies | #151, #152 |
| 12c | Verify agent-manifest.json.sig before showing "Update available" | #133 |
| 6, 7 | Scheduled jobs tab and Kubernetes mode part 1 | #99 to #110 |
| | Clean run fixes, agent jumps in Rex/tmux/herdr and Apple apps in All | #79, #78, #81 |
| | WebView memory, keep-alive tabs and perfcheck | #82, #89, #88 |
| | Hidden by macOS breakdown, volume picker and sticky nav | #87, #93, #95, #91 |
| | SSH reachability hint on Open Shell | #96 |
| | Agent self-update from the app and daily auto-update in v1.9.0 | #75 |
| | Memory gate in CI (faster gate tracked in #77) | #74 |
| | Worktrees, phone QR and Ports on machines | #49, #53, #73 |
