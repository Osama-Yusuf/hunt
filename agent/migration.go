package main

import (
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
)

// These domain separators are part of the v1 wire protocol and machine ID.
const pairDomain = "devdock-pair-v1|"
const actionDomain = "devdock-action-v1"
const machineDomain = "devdock-machine-v1|"

const oldAgent = "devdock-agent"
const oldLaunchLabel = "dev.devdock.agent"

func agentEnv(name string) string {
	if v, ok := os.LookupEnv("HUNT_" + name); ok {
		return v
	}
	return os.Getenv("DEVDOCK_" + name)
}

func legacyPaths() Paths {
	if isDarwin() {
		const dir = "/Library/Application Support/DevDock Agent"
		return Paths{filepath.Join(dir, "config.json"), filepath.Join(dir, "state"), "/usr/local/bin/" + oldAgent}
	}
	return Paths{"/etc/" + oldAgent + "/config.json", "/var/lib/" + oldAgent, "/usr/local/bin/" + oldAgent}
}

func present(path string) (bool, error) {
	_, err := os.Lstat(path)
	if os.IsNotExist(err) {
		return false, nil
	}
	return err == nil, err
}

// Both parents are administrator-controlled. Stop on a conflict before changing either tree.
func agentMoves(old, next Paths) ([][2]string, error) {
	pairs := [][2]string{{filepath.Dir(old.Config), filepath.Dir(next.Config)}}
	if filepath.Dir(old.State) != filepath.Dir(old.Config) {
		pairs = append(pairs, [2]string{old.State, next.State})
	}
	var moves [][2]string
	for _, pair := range pairs {
		before, err := present(pair[0])
		if err != nil {
			return nil, err
		}
		after, err := present(pair[1])
		if err != nil {
			return nil, err
		}
		if before && after {
			return nil, fmt.Errorf("both %s and %s exist; keeping both", pair[0], pair[1])
		}
		if before {
			moves = append(moves, pair)
		}
	}
	return moves, nil
}

func moveAgentData(moves [][2]string) error {
	for _, pair := range moves {
		if err := os.Rename(pair[0], pair[1]); err != nil {
			return err
		}
	}
	return nil
}

func oldUnit(manager string) string {
	switch manager {
	case "systemd":
		return "/etc/systemd/system/" + oldAgent + ".service"
	case "openrc":
		return "/etc/init.d/" + oldAgent
	case "launchd":
		return "/Library/LaunchDaemons/" + oldLaunchLabel + ".plist"
	}
	return ""
}

func removeUnit(path string) error {
	err := os.Remove(path)
	if os.IsNotExist(err) {
		return nil
	}
	return err
}

// The old updater runs the downloaded binary's install-updater subcommand as root.
// Its first restart runs unprivileged; paths() keeps that process serving the original identity.
func migrateInstalled() error {
	manager := initSystem()
	unit := oldUnit(manager)
	if unit == "" {
		return nil
	}
	found, err := present(unit)
	if err != nil || !found {
		return err
	}
	old, next := legacyPaths(), defaultPaths()
	lock, err := os.Open(filepath.Dir(unit))
	if err != nil {
		return err
	}
	defer lock.Close()
	if err := syscall.Flock(int(lock.Fd()), syscall.LOCK_EX); err != nil {
		return err
	}
	if found, err = present(unit); err != nil || !found {
		return err
	}
	config := old.Config
	if ok, err := present(config); err != nil {
		return err
	} else if !ok {
		config = next.Config
	}
	moves, err := agentMoves(old, next)
	if err != nil {
		return err
	}
	cfg, err := loadConfig(config)
	if err != nil {
		return err
	}
	state := old.State
	if ok, err := present(state); err != nil {
		return err
	} else if !ok {
		state = next.State
	}
	if _, err := tls.LoadX509KeyPair(filepath.Join(state, "cert.pem"), filepath.Join(state, "key.pem")); err != nil {
		return fmt.Errorf("preserving unreadable agent identity: %w", err)
	}
	u := serviceUser(cfg.Scope)
	if isDarwin() {
		out, err := exec.Command("/usr/bin/plutil", "-extract", "UserName", "raw", "-o", "-", unit).Output()
		if err != nil {
			return fmt.Errorf("reading installed service user: %w", err)
		}
		u.name = strings.TrimSpace(string(out))
		if _, err := user.Lookup(u.name); err != nil {
			return err
		}
	}
	if !isDarwin() {
		info, err := os.Stat(state)
		if err != nil {
			return err
		}
		owner := strconv.FormatUint(uint64(info.Sys().(*syscall.Stat_t).Uid), 10)
		if existing, err := user.Lookup(u.name); err == nil && existing.Uid != owner {
			// A retry on BusyBox can encounter the account we created before moving state.
			var receipt string
			raw, err := os.ReadFile(filepath.Join(filepath.Dir(config), ".hunt-service-user"))
			if err == nil {
				err = json.Unmarshal(raw, &receipt)
			}
			if err != nil || (receipt != existing.Uid && receipt != "creating from "+owner) {
				return fmt.Errorf("%s already belongs to another account; leaving the installed service intact", u.name)
			}
		}
	}
	// Install the recovery timer before touching the old listener. On restart the
	// updater repeats this handoff as long as the old service file exists.
	if err := copySelf(next.Bin); err != nil {
		return err
	}
	if err := installUpdater(); err != nil {
		return err
	}
	if err := stopOldService(manager); err != nil {
		return err
	}
	if !isDarwin() {
		if err := migrateUser(&u, cfg.Scope, state, config); err != nil {
			return err
		}
	}
	if err := moveAgentData(moves); err != nil {
		return err
	}
	if manager == "openrc" || manager == "launchd" {
		dir := "/var/log"
		if manager == "launchd" {
			dir = "/Library/Logs"
		}
		before, after := filepath.Join(dir, oldAgent+".log"), filepath.Join(dir, "hunt-agent.log")
		exists, err := present(after)
		if err != nil {
			return err
		}
		if !exists {
			if err := os.Rename(before, after); err != nil && !os.IsNotExist(err) {
				return err
			}
		}
	}
	if !isDarwin() {
		if err := os.Chown(next.Config, 0, u.gid); err != nil {
			return err
		}
		// Only change files belonging to the legacy service account.
		if account, err := user.Lookup(oldAgent); err == nil {
			err = filepath.Walk(next.State, func(path string, info os.FileInfo, err error) error {
				if err != nil {
					return err
				}
				if strconv.FormatUint(uint64(info.Sys().(*syscall.Stat_t).Uid), 10) == account.Uid {
					return os.Lchown(path, u.uid, u.gid)
				}
				return nil
			})
			if err != nil {
				return err
			}
		}
	}
	if err := installService(next, u); err != nil {
		return err
	}
	if err := installUpdater(); err != nil {
		return err
	}

	return retireOldUnits(manager, unit, old, next)
}

func stopOldService(manager string) error {
	switch manager {
	case "systemd":
		if err := sh("systemctl", "stop", oldAgent); err != nil {
			return err
		}
	case "openrc":
		if sh("rc-service", oldAgent, "status") == nil {
			if err := sh("rc-service", oldAgent, "stop"); err != nil {
				return err
			}
		}
	case "launchd":
		if sh("launchctl", "print", "system/"+oldLaunchLabel) == nil {
			if err := sh("launchctl", "bootout", "system/"+oldLaunchLabel); err != nil {
				return err
			}
		}
	}
	return nil
}

func migrateUser(u *svcUser, scope Scope, state, config string) error {
	// Keep the UID and GID on distributions that can rename accounts. If either
	// rename was interrupted, the other can be completed on the next invocation.
	if has("usermod") && has("groupmod") {
		if _, err := user.Lookup(u.name); err != nil {
			if err := sh("usermod", "-l", u.name, oldAgent); err != nil {
				return err
			}
		}
		if _, err := user.LookupGroup(u.name); err != nil {
			if err := sh("groupmod", "-n", u.name, oldAgent); err != nil {
				return err
			}
		}
	}
	if _, err := user.Lookup(u.name); err != nil {
		info, err := os.Stat(state)
		if err != nil {
			return err
		}
		receipt := fmt.Sprintf("creating from %d", info.Sys().(*syscall.Stat_t).Uid)
		if err := writeJSON(filepath.Join(filepath.Dir(config), ".hunt-service-user"), receipt, 0600); err != nil {
			return err
		}
	}
	if err := ensureUser(*u, scope); err != nil {
		return err
	}
	account, err := user.Lookup(u.name)
	if err != nil {
		return err
	}
	if u.uid, err = strconv.Atoi(account.Uid); err != nil {
		return err
	}
	if u.gid, err = strconv.Atoi(account.Gid); err != nil {
		return err
	}
	if err := writeJSON(filepath.Join(filepath.Dir(config), ".hunt-service-user"), account.Uid, 0600); err != nil {
		return err
	}

	return nil
}

func retireOldUnits(manager, unit string, old, next Paths) error {
	// Remove the legacy main unit last: its presence makes interrupted migrations retryable.
	switch manager {
	case "systemd":
		for _, suffix := range []string{"-update.path", "-update.timer"} {
			path := "/etc/systemd/system/" + oldAgent + suffix
			if exists, err := present(path); err != nil {
				return err
			} else if exists {
				if err := sh("systemctl", "disable", "--now", oldAgent+suffix); err != nil {
					return err
				}
				if err := removeUnit(path); err != nil {
					return err
				}
			}
		}
		if err := removeUnit("/etc/systemd/system/" + oldAgent + "-update.service"); err != nil {
			return err
		}
		if err := sh("systemctl", "disable", oldAgent); err != nil {
			return err
		}
	case "openrc":
		if err := sh("rc-update", "del", oldAgent, "default"); err != nil {
			return err
		}
	case "launchd":
		// The updater can be executing this process. Retire its reload job and
		// plist first, and boot out the updater itself as the final operation.
		reload := oldLaunchLabel + "-update-reload"
		if sh("launchctl", "print", "system/"+reload) == nil {
			if err := sh("launchctl", "remove", reload); err != nil {
				return err
			}
		}
		updater := "/Library/LaunchDaemons/" + oldLaunchLabel + "-update.plist"
		if err := removeUnit(updater); err != nil {
			return err
		}
	}
	// Retire only the shipped binary. A replacement at this path belongs to the administrator.
	if digest := fileSHA(old.Bin); digest != "" && digest == fileSHA(next.Bin) {
		if err := removeUnit(old.Bin); err != nil {
			return err
		}
	}
	if err := removeUnit(unit); err != nil {
		return err
	}
	if manager == "systemd" {
		return sh("systemctl", "daemon-reload")
	}
	if manager == "launchd" && sh("launchctl", "print", "system/"+oldLaunchLabel+"-update") == nil {
		return sh("launchctl", "bootout", "system/"+oldLaunchLabel+"-update")
	}
	return nil
}

func migrateCommand(cmd string, args []string) error {
	self, err := os.Executable()
	if err != nil {
		return err
	}
	if home := agentEnv("AGENT_HOME"); home != "" {
		if filepath.Base(self) == oldAgent && filepath.Clean(filepath.Dir(self)) == filepath.Clean(home) {
			if _, err := os.Stat(paths().Bin); errors.Is(err, os.ErrNotExist) {
				return copySelf(paths().Bin)
			}
		}
		return nil
	}
	if cmd == "update" {
		for _, arg := range args {
			if arg == "--check" || arg == "-check" {
				return nil
			}
		}
	}
	if os.Geteuid() != 0 || (cmd != "install-updater" && cmd != "update" && cmd != "install") {
		return nil
	}
	return migrateInstalled()
}
