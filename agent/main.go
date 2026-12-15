// hunt-agent: a small, read-mostly exporter for Hunt. See README.md in this folder.
package main

import (
	"crypto/sha256"
	"crypto/tls"
	"encoding/hex"
	"flag"
	"fmt"
	"io"
	"log"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"syscall"
	"time"
)

var version = "dev" // set at build: -ldflags "-X main.version=1.0.0"

const usage = `hunt-agent %s — Hunt's agent for your servers

  install    set up this machine (Hunt gives you the full command)
  status     what this agent shares, whether it's paired, and how to reach it
  doctor     check the setup; --fix repairs what it safely can
  pair       a new pairing code, to pair with Hunt again
  update     install a newer signed release
  migrate    verify and retire a previous service installation
  uninstall  remove the agent, its service and its data
  run        start the agent (the service does this)
  version
`

func main() {
	log.SetFlags(0)
	if len(os.Args) < 2 {
		fmt.Printf(usage, version)
		os.Exit(2)
	}
	if err := command(os.Args[1], os.Args[2:]); err != nil {
		fmt.Fprintln(os.Stderr, "hunt-agent:", err)
		os.Exit(1)
	}
}

func command(cmd string, args []string) error {
	switch cmd {
	case "run":
		return run()
	case "install":
		return install(args)
	case "uninstall":
		return uninstall()
	case "pair":
		return repair()
	case "status":
		return status()
	case "doctor":
		fix := len(args) > 0 && args[0] == "--fix"
		os.Exit(doctor(fix))
	case "migrate":
		if len(args) != 0 {
			return fmt.Errorf("migrate takes no arguments")
		}
		return migrateCommand()
	case "install-updater":
		if len(args) != 0 {
			return fmt.Errorf("install-updater takes no arguments")
		}
		wasLegacy := paths().serviceName() == oldAgent
		if err := migrateCommand(); err != nil {
			return err
		}
		return installUpdater(!wasLegacy)
	case "update":
		return update(args)
	case "version", "--version", "-v":
		fmt.Println(version)
	default:
		fmt.Printf(usage, version)
		os.Exit(2)
	}
	return nil
}

func run() error {
	p := paths()
	cfg, err := loadConfig(p.Config)
	if err != nil {
		return err
	}
	// Installation creates the identity. A partial move must never mint a new one.
	cert, err := tls.LoadX509KeyPair(filepath.Join(p.State, "cert.pem"), filepath.Join(p.State, "key.pem"))
	if err != nil {
		return fmt.Errorf("identity: %w", err)
	}
	a := &Agent{cfg: cfg, p: p, cert: cert, agentFP: fingerprint(cert.Certificate[0]), collect: NewCollector(), started: time.Now()}
	return a.Serve()
}

func needRoot() error {
	if agentEnv("AGENT_HOME") == "" && os.Geteuid() != 0 {
		return fmt.Errorf("run this with sudo")
	}
	return nil
}

// commandHint formats a copyable command for this installation. Trial homes run unprivileged.
func (p Paths) commandHint(command string) string {
	quotePath := func(path string) string {
		if abs, err := filepath.Abs(path); err == nil {
			path = abs
		} else {
			path = "./" + path // cwd is unavailable; keep a relative executable off PATH
		}
		return "'" + strings.ReplaceAll(path, "'", `'\''`) + "'"
	}
	if home := agentEnv("AGENT_HOME"); home != "" {
		return "HUNT_AGENT_HOME=" + quotePath(home) + " " + quotePath(p.Bin) + " " + command
	}
	return "sudo " + quotePath(p.Bin) + " " + command
}

func parseScope(s string) (Scope, error) {
	if s == "" || s == "recommended" {
		return RecommendedScope(), nil
	}
	var sc Scope
	for _, k := range strings.Split(s, ",") {
		switch strings.TrimSpace(k) {
		case "system":
			sc.System = true
		case "processes":
			sc.Processes = true
		case "ports":
			sc.Ports = true
		case "containers":
			sc.Containers = true
		case "actions":
			sc.Actions = true
		case "terminal":
			sc.Terminal = true
		case "":
		default:
			return sc, fmt.Errorf("unknown scope %q (system, processes, ports, containers, actions, terminal)", k)
		}
	}
	return sc, nil
}

func install(args []string) error {
	fs := flag.NewFlagSet("install", flag.ContinueOnError)
	masterFP := fs.String("master", "", "SHA-256 fingerprint of Hunt's key (from the install command)")
	token := fs.String("token", "", "one-time pairing token; prefer $HUNT_TOKEN, which other users can't read")
	actionKey := fs.String("action-key", "", "Hunt's Touch ID key, needed for actions")
	scopeArg := fs.String("scope", "recommended", "what to share: system,processes,ports,containers")
	port := fs.Int("port", 7337, "port to listen on")
	networks := fs.String("networks", "private", "who may connect: private (LAN, Tailscale) or any")
	noService := fs.Bool("no-service", false, "write config only, don't install a service (containers, tests)")
	if err := fs.Parse(args); err != nil {
		return err
	}
	if fs.NArg() != 0 {
		return fmt.Errorf("unexpected install argument %q", fs.Arg(0))
	}
	if *port < 1 || *port > 65535 {
		return fmt.Errorf("--port must be between 1 and 65535")
	}
	if err := needRoot(); err != nil {
		return err
	}
	if *token == "" {
		*token = agentEnv("TOKEN")
	}
	if len(*masterFP) != 64 || len(*token) != 64 {
		return fmt.Errorf("--master and --token come from Hunt: Machines → Add machine")
	}
	if _, err := hex.DecodeString(*masterFP + *token); err != nil {
		return fmt.Errorf("--master and --token must be hex")
	}
	if *networks != "private" && *networks != "any" {
		return fmt.Errorf("--networks is private or any")
	}
	scope, err := parseScope(*scopeArg)
	if err != nil {
		return err
	}
	if scope.Terminal {
		return fmt.Errorf("the terminal arrives in a later version")
	}
	if scope.Actions {
		if _, err := parseActionKey(*actionKey); err != nil {
			return fmt.Errorf("actions need --action-key from Hunt: %v", err)
		}
	}
	// The handoff can retire the path this install command was launched from.
	self, err := os.Executable()
	if err != nil {
		return err
	}
	image, err := os.Open(self)
	if err != nil {
		return err
	}
	defer image.Close()
	cfg := &Config{Listen: ":" + strconv.Itoa(*port), MasterFP: strings.ToLower(*masterFP), Networks: *networks, Scope: scope, ActionKey: *actionKey}
	cfg.ServiceMode = "managed"
	if *noService {
		cfg.ServiceMode = "unmanaged"
	}
	pair := &Pairing{Token: strings.ToLower(*token), Expires: time.Now().Add(time.Hour)}
	p := defaultPaths()
	if agentEnv("AGENT_HOME") != "" {
		if err := checkTrial(agentEnv("AGENT_HOME")); err != nil {
			return err
		}
		p = paths()
	} else if *noService {
		for _, p := range []Paths{legacyPaths(), defaultPaths()} {
			managed, err := managedInstall(p)
			if err != nil {
				return err
			}
			if managed {
				return fmt.Errorf("--no-service cannot replace a managed installation")
			}
		}
		if err := requireNoLegacyInstall(legacyPaths()); err != nil {
			return err
		}
	} else if handled, err := migrateInstalled(cfg, pair, image); err != nil || handled {
		return err
	}
	svcUser := serviceUser(scope)
	preserved, err := present(filepath.Join(filepath.Dir(p.Config), preservedService))
	if err != nil {
		return err
	}
	if preserved {
		svcUser, err = installedUser(p, scope)
		if err != nil {
			return err
		}
		before, err := loadConfig(p.Config)
		if err != nil {
			return err
		}
		if !isDarwin() && (before.Scope.Actions != scope.Actions || before.Scope.Containers != scope.Containers) {
			return fmt.Errorf("review the migrated unit before changing its service privileges")
		}
	}
	fmt.Println("Setting up hunt-agent", version)
	step := func(what string, err error) error {
		if err != nil {
			fmt.Printf("  ✗ %s: %v\n", what, err)
			return err
		}
		fmt.Printf("  ✓ %s\n", what)
		return nil
	}
	if !*noService && !preserved {
		err := ensureUser(svcUser, scope)
		svcUser = serviceUser(scope) // the uid exists only now
		if err := step("service user "+svcUser.name, err); err != nil {
			return err
		}
	}
	if err := step("binary at "+p.Bin, copyBinary(image, p.Bin, true)); err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(p.Config), 0o755); err != nil {
		return err
	}

	if err := step("config (only root can change what's shared)", writeJSON(p.Config, cfg, 0o640)); err != nil {
		return err
	}
	if err := os.MkdirAll(p.State, 0o700); err != nil {
		return err
	}
	cert, err := loadOrCreateIdentity(p.State)
	if err := step("this machine's key", err); err != nil {
		return err
	}
	if err := step("pairing code (valid 1 hour)", savePairing(p.State, pair)); err != nil {
		return err
	}
	if !*noService {
		chown(p.Config, 0, svcUser.gid)
		chownR(p.State, svcUser.uid, svcUser.gid)
		if preserved {
			if serviceRunning(p) {
				if err := restartService(p); err != nil {
					return err
				}
			} else {
				fmt.Println("Saved settings for the stopped service.")
				return nil
			}
		} else if err := step("service started", installService(p, svcUser)); err != nil {
			return err
		}
		if err := installUpdater(false); err != nil {
			return err
		}
	}
	fmt.Printf("\nDone. Hunt will find this machine on port %d.\n\n  Agent key: %s\n\nHunt will show a key too: pair only if the two match.\n", *port, keyCode(fingerprint(cert.Certificate[0])))
	return nil
}

func requireNoLegacyInstall(old Paths) error {
	for _, path := range []string{old.Config, old.State, old.Bin} {
		found, err := present(path)
		if err != nil {
			return err
		}
		if found {
			return fmt.Errorf("legacy installation at %s; reinstall under its supervisor", path)
		}
	}
	return nil
}

// Older --no-service installs have no receipt. Check all supported unit locations
// even in a container where its host's service manager is unavailable.
func managedInstall(p Paths) (bool, error) {
	for _, manager := range []string{"systemd", "openrc", "launchd"} {
		if found, err := present(p.unitPath(manager)); err != nil || found {
			return found, err
		}
	}
	cfg, err := loadConfig(p.Config)
	if err == nil && cfg.ServiceMode == "managed" {
		return false, fmt.Errorf("managed installation is missing its service definition")
	}
	if err != nil && !os.IsNotExist(err) {
		return false, err
	}
	return false, nil
}

func pairingOwner(p Paths, managed bool, scope Scope) (int, int, error) {
	if managed {
		u, err := installedUser(p, scope)
		return u.uid, u.gid, err
	}
	info, err := os.Lstat(filepath.Join(p.State, "pairing.json"))
	if os.IsNotExist(err) {
		info, err = os.Lstat(p.State)
	}
	if err != nil {
		return -1, -1, err
	}
	if !info.Mode().IsRegular() && !info.IsDir() {
		return -1, -1, fmt.Errorf("unexpected pairing owner file")
	}
	st := info.Sys().(*syscall.Stat_t)
	return int(st.Uid), int(st.Gid), nil
}

func repair() error {
	if err := needRoot(); err != nil {
		return err
	}
	p := paths()
	cfg, err := loadConfig(p.Config)
	if err != nil {
		return err
	}
	uid, gid := -1, -1
	if agentEnv("AGENT_HOME") == "" {
		managed, err := managedInstall(p)
		if err != nil {
			return err
		}
		uid, gid, err = pairingOwner(p, managed, cfg.Scope)
		if err != nil {
			return err
		}
	}
	t := newToken()
	if err := writeOwnedJSON(filepath.Join(p.State, "pairing.json"), &Pairing{Token: t, Expires: time.Now().Add(time.Hour)}, 0600, uid, gid); err != nil {
		return err
	}
	fmt.Printf("Pairing code (1 hour): %s\nIn Hunt: Machines → this machine → Pair again, and paste it.\n", t)
	return nil
}

func status() error {
	p := paths()
	cfg, err := loadConfig(p.Config)
	if err != nil {
		return err
	}
	pr := loadPairing(p.State)
	fp := "(not created yet)"
	if c, err := os.ReadFile(filepath.Join(p.State, "cert.pem")); err == nil {
		if der := pemDER(c); der != nil {
			fp = keyCode(fingerprint(der))
		}
	}
	on := func(b bool) string {
		if b {
			return "yes"
		}
		return "no"
	}
	fmt.Printf("hunt-agent %s\n  paired:      %s\n  listening:   %s, from %s networks\n  agent key:   %s\n  master key:  %s…\n",
		version, on(pr.Paired), cfg.Listen, cfg.Networks, fp, cfg.MasterFP[:16])
	s := cfg.Scope
	fmt.Printf("  shares:      system %s, processes %s, ports %s, containers %s\n  can act:     actions %s, terminal %s\n",
		on(s.System), on(s.Processes), on(s.Ports), on(s.Containers), on(s.Actions), on(s.Terminal))
	return nil
}

func copyBinary(src *os.File, dst string, replace bool) error {
	if replace {
		from, err := src.Stat()
		if err != nil {
			return err
		}
		if to, err := os.Lstat(dst); err == nil && os.SameFile(from, to) {
			return nil
		}
	}
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	out, err := os.CreateTemp(filepath.Dir(dst), ".hunt-install-*")
	if err != nil {
		return err
	}
	tmp := out.Name()
	defer os.Remove(tmp)
	if err := out.Chmod(0755); err != nil {
		out.Close()
		return err
	}
	if _, err := io.Copy(out, src); err != nil {
		out.Close()
		return err
	}
	if err := out.Close(); err != nil {
		return err
	}
	if !replace {
		return os.Link(tmp, dst)
	}
	return os.Rename(tmp, dst)
}

func fileSHA(p string) string {
	f, err := os.Open(p)
	if err != nil {
		return ""
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return ""
	}
	return hex.EncodeToString(h.Sum(nil))
}

func isDarwin() bool { return runtime.GOOS == "darwin" }
