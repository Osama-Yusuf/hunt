<p align="center"><img src="assets/icon.png" width="128" alt="Hunt app icon: a listening dog"></p>

<h1 align="center">Hunt</h1>

Find which project or coding agent started a dev server on your Mac, then jump to its session or stop the server.

<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/hero-poster.png">
  <img src="docs/hero.gif" alt="Hunt traces port 3000 to Claude Code in storefront on feat/checkout, then shows the runaway CPU, memory leak, waiting agent, disk map, and remote machines in the desktop app." />
</picture>

[Install with Homebrew](#install) · [Download for macOS](https://github.com/Osama-Yusuf/hunt/releases/latest) · [Linux and Windows beta](#linux-and-windows-beta) · [Watch in HD](docs/hero.mp4) · [View the still image](docs/hero-poster.png)

## Port 3000 already in use?

Open **Ports** (⌘2), search for `3000` and group by agent session to see who started the server. In **Sessions** (⌘3), find the session listing that port and open it. If the server is pinning the CPU, its **Home** card has a **Stop** button.

## Install

With [Homebrew](https://brew.sh):

```sh
brew install --cask osama-yusuf/tap/hunt
```

Or download the `.dmg` from the [latest release](https://github.com/Osama-Yusuf/hunt/releases/latest) and drag Hunt to Applications. Official releases are signed and notarized.

Requires macOS 13 or later on Apple Silicon. Hunt checks GitHub for new releases and updates itself, whichever way you installed it.

**Already installed?** Update from the app as usual. Your data, settings and schedules carry over. Re-grant Full Disk Access and Automation once when prompted. If a remote machine needs a step, Machines shows the one command to run.

<p align="center"><img src="docs/onboarding.png" width="720" alt="First run: what Hunt already sees, then pick your tabs" /></p>

On first run Hunt shows what it already found on your Mac and lets you pick which tabs to keep. You can change that later in Settings. `⌘1` to `⌘9` follow the tabs you keep, so hiding one moves the rest up.

## Linux and Windows (beta)

Get the file for your system from the [latest release](https://github.com/Osama-Yusuf/hunt/releases/latest).

- **Windows 11, x64**: run `Hunt-…-windows-x64-setup.exe`. It needs no administrator. It isn't signed yet, so Windows warns about an unknown publisher: choose **More info**, then **Run anyway**.
- **Ubuntu 22.04 or later, Debian 12 or later**: `sudo apt install ./hunt-desktop_…_amd64.deb`, or `arm64`. The package is called `hunt-desktop` because `hunt` is another program there.
- **Other Linux**: `chmod +x` the `.AppImage` and open it. If your system has no FUSE, add `--appimage-extract-and-run`. The AppImage is tested on Kali. Fedora and Arch are untested.

All nine tabs are there. Not yet: Ask Hunt, alerts, app and cluster installs, starting servers or agents from Hunt, worktrees, uninstalling apps, large and duplicate files, jumping to a terminal window, and actions on remote machines, which you can only watch. On Windows, the Sessions tab shows tmux inside WSL, and is there only when WSL is installed.

Hunt says when a newer version is out and links to it. You install it yourself. Cleaning moves things to the Trash or the Recycle Bin, so look there first if something is missing. Found a problem? [Open an issue](https://github.com/Osama-Yusuf/hunt/issues) with your system's name and version.

## What's in each tab

<p align="center"><img src="docs/home.png" alt="Hunt Home tab" /></p>

- **Home** `⌘1`: only what needs you. Runaway CPU, memory leaks, crash loops, agents waiting on you, coding plans running low. Each card has its fix. [Screenshot](docs/home.png), [light mode](docs/hero.png)
- **Ports** `⌘2`: every listening port with its project, git branch, runtime, CPU and memory. Group by project or by the agent session that started it. Idle, orphaned and duplicate servers get flagged. **Start a server** runs a project's own script (package.json, Procfile or a command you type), keeps its log, and can restart it if it crashes. It keeps running after you quit Hunt. [Screenshot](docs/ports.png)
- **Sessions** `⌘3`: tmux, Zellij, screen, Herdr and Rex sessions with folders, branches and ports. Open one, rename it, close it, or jump to the Ghostty, iTerm2 or Terminal window it lives in. [Screenshot](docs/sessions.png)
- **Containers** `⌘4`: Docker containers, stacks, images, volumes and build cache, with cleanup. **Browse apps** installs databases, developer tools and media servers as Compose stacks you can edit. Switch to Kubernetes for pods, workloads, jobs and services, with Describe, YAML and Logs, or create a local cluster with kind, k3d, minikube or OrbStack. [Docker](docs/containers.png), [pod logs](docs/k8s-logs.png), [jobs](docs/k8s-jobs.png), [sign-in error](docs/k8s-error.png)
- **Apps** `⌘5`: running Mac apps, menu bar apps and background agents with every PID they own. Quit, force quit or kill one process. [Screenshot](docs/apps.png)
- **Agents** `⌘6`: Claude Code, Codex and OpenCode. What each one is doing, its folder and branch, what it started, and how much of your plan is left. Click one to jump to its terminal. [Screenshot](docs/agents.png)
- **Machines** `⌘7`: other Macs, Linux servers and homelab boxes running a small Hunt agent. CPU, memory, disk, network and their own problems, and a map of what fills each disk. Update an agent with one button. [Screenshot](docs/machines.png)
- **Storage** `⌘8`: what fills your disk as a map you can drill into, caches you can clean, apps to uninstall and duplicate files. **Large files** lists the biggest ones and compresses video, photos and audio, with a before and after preview. The original stays until you replace it, then goes to the Trash. Clean tells you what each item really frees, not just its size. Full Disk Access is optional. [Map](docs/storage.png), [Clean](docs/storage-clean.png)
- **Jobs** `⌘9`: launchd agents and cron entries with schedule, status and last exit. Create a job from a simple form, or start from a recipe: clean a folder, back one up, keep Homebrew current, check that a site is up. App and system jobs stay hidden unless you ask. [Screenshot](docs/jobs.png)

Claude Code reports its own state, so Hunt shows whether a session is working, waiting on a prompt or done. Codex and OpenCode don't, so they show no state. Handing work to an agent from Hunt uses tmux. If you don't have it, Hunt offers the Homebrew command to install it.

**Ask Hunt** `⌘K` answers questions about what's happening on your Mac, using the Claude Code, Codex or OpenCode you already have. It can't run anything itself. Any action it suggests waits for your click.

Also: alerts when a machine goes offline, a pinned port goes down or the disk fills up, on your Mac or through ntfy, Discord, Slack, Uptime Kuma or a webhook, a menu bar icon with a count, launch at login, history to restart stopped servers, and a QR code that opens a dev server on your phone over your local network.

## Adding a machine

In Machines, press `+` and enter its host. Hunt shows an install command to run on that machine with `sudo`. The script downloads the agent from this repo's releases, checks its signature against Hunt's release key, and refuses anything that doesn't match. Then you pair it from the app by checking the key the install printed. Linux and macOS, amd64 and arm64.

## Shortcuts

Hold `⌘`, `⌥` or `⌃` and every button shows its key. Press `?` for the full list.

| Keys | Does |
|---|---|
| `⌘1` to `⌘9` | Switch tab, in the order shown |
| `⌥1` to `⌥9` | Switch inside a tab (grouping, kind, state, Kubernetes resource) |
| `⌘F` | Search |
| `⌘K` | Ask Hunt |
| `⇧⌘G` | Next server grouping |
| `C` / `N` | Kubernetes context / namespace |
| `⌘,` / `⌘Y` | Settings / history |
| `⇧⌘L` | Light or dark |

## Privacy

Hunt runs locally. Its API listens on 127.0.0.1 only and needs a key the app holds, and the app locks behind Touch ID or your login password. There's no telemetry or analytics. It talks to:

- GitHub, for app and agent updates
- GitHub, when Worktrees scans a repository with multiple worktrees, a GitHub origin and the GitHub CLI (`gh`) installed. At most once every five minutes per repository, `gh` queries GitHub with the repository from `origin` and its base branch for up to 200 merged pull requests. Hunt compares the returned head branch names and commit IDs with local worktrees to recognize squash merges.
- Anthropic and OpenAI, only to read your Claude Code and Codex plan usage, with the logins those tools already have
- the provider behind your coding agent, only when you use Ask Hunt and after you allow it. It gets a short list of facts such as process names, CPU and memory. Anything that looks like a password or token is removed first, and you can read what was sent under each answer
- container registries and tool download sites, when you install an app or create a cluster
- the sites you name in a site or certificate recipe. The site recipe also asks captive.apple.com whether your Mac is online
- machines and Kubernetes clusters you add yourself
- ntfy, Discord, Slack, Uptime Kuma or a webhook, only if you add one under Settings, Alerts. It gets the alert's text, such as a machine, process or folder name and a number

## Build from source

Needs Rust, Node and Xcode's command line tools. Packaging with `npm run build:mac` also requires the Tauri CLI v2. Install it with `cargo install tauri-cli --version '^2' --locked`.

```bash
git clone https://github.com/Osama-Yusuf/hunt.git
cd hunt
npm install          # builds the icon and emoji pickers
npm start            # run the app
npm test             # node and cargo tests
npm run build:mac    # Hunt.app and the .dmg in src-tauri/target/release/bundle
```

### Building locally / unsigned builds

If Gatekeeper blocks an unsigned or unnotarized build you trust, use System Settings > Privacy & Security > Open Anyway. To clear quarantine for that copy in Applications, run `xattr -dr com.apple.quarantine /Applications/Hunt.app`.

The screenshots come from demo mode, which runs the real UI on seeded data: `HUNT_DATA="$(mktemp -d)" HUNT_DEMO=1 HUNT_PORT=4010 cargo run -- serve` in `src-tauri`, then open the link it prints. Use `serve` only for that: in a browser, every other server on 127.0.0.1 gets the key cookie too.

To regenerate the trailer, poster and screenshots, follow the [trailer capture instructions](scripts/trailer/README.md).

Run `npm run perfcheck` before a PR. It compares memory and CPU of your tree against `origin/main` in demo mode (`--quick` takes about 12 minutes; `--help` lists the rest).

Stack: a Rust backend (axum) in a Tauri shell, plain HTML, CSS and JavaScript on the front, and a Go agent for remote machines.

## License

[MIT](LICENSE)
