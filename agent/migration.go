package main

import (
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/user"
	"path/filepath"
	"strconv"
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

// The receipt moves with the root-owned config directory. A retry can use
// a moved directory or an existing binary only if it matches this handoff.
const receiptFile = ".hunt-rename.json"

type fileID struct{ Device, Inode uint64 }
type renameReceipt struct {
	Config, State fileID
	Binary        string
}

func identify(path string, directory bool) (fileID, error) {
	info, err := os.Lstat(path)
	if err != nil {
		return fileID{}, err
	}
	if directory && !info.IsDir() || !directory && !info.Mode().IsRegular() {
		return fileID{}, fmt.Errorf("unexpected file type at %s", path)
	}
	st := info.Sys().(*syscall.Stat_t)
	return fileID{uint64(st.Dev), uint64(st.Ino)}, nil
}

func prepareHandoff(old, next Paths, config, state, self string) (renameReceipt, error) {
	var r renameReceipt
	cfgID, err := identify(config, false)
	if err != nil {
		return r, err
	}
	stateID, err := identify(state, true)
	if err != nil {
		return r, err
	}
	path := filepath.Join(filepath.Dir(config), receiptFile)
	raw, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		if config != old.Config || state != old.State {
			return r, fmt.Errorf("no migration record for %s and %s", config, state)
		}
		if exists, err := present(next.Bin); err != nil || exists {
			if err != nil {
				return r, err
			}
			return r, fmt.Errorf("destination binary %s already exists; keeping legacy service", next.Bin)
		}
		r = renameReceipt{cfgID, stateID, fileSHA(self)}
		if r.Binary == "" {
			return r, fmt.Errorf("cannot verify %s", self)
		}
		return r, writeJSON(path, r, 0600)
	}
	if err != nil {
		return r, err
	}
	if err := json.Unmarshal(raw, &r); err != nil {
		return r, err
	}
	if r.Config != cfgID || r.State != stateID || r.Binary == "" {
		return r, fmt.Errorf("config or state differs from the recorded migration")
	}
	return r, nil
}

func (r renameReceipt) installBinary(self, dst string) error {
	info, err := os.Lstat(dst)
	if os.IsNotExist(err) {
		if fileSHA(self) != r.Binary {
			return fmt.Errorf("migration executable changed")
		}
		src, err := os.Open(self)
		if err != nil {
			return err
		}
		defer src.Close()
		return copyBinary(src, dst, false)
	}
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() || fileSHA(dst) != r.Binary {
		return fmt.Errorf("destination binary %s differs from the recorded migration", dst)
	}
	return nil
}

func checkDefinitions(files map[string]string) error {
	for path, want := range files {
		info, err := os.Lstat(path)
		if os.IsNotExist(err) {
			continue
		}
		if err != nil {
			return err
		}
		if !info.Mode().IsRegular() {
			return fmt.Errorf("unexpected service file at %s", path)
		}
		raw, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		if string(raw) != want {
			return fmt.Errorf("different service file at %s; keeping legacy service", path)
		}
	}
	return nil
}

func checkDestinationGroup(name, gid string, lookup func(string) (*user.Group, error)) error {
	g, err := lookup(name)
	var missing user.UnknownGroupError
	if errors.As(err, &missing) {
		return nil
	}
	if err != nil {
		return err
	}
	if g.Gid != gid {
		return fmt.Errorf("%s group has GID %s, expected %s; keeping legacy service", name, g.Gid, gid)
	}
	return nil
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
		u, err = installedUser(old, cfg.Scope)
		if err != nil {
			return err
		}
	}
	if !isDarwin() {
		info, err := os.Stat(state)
		if err != nil {
			return err
		}
		owner := strconv.FormatUint(uint64(info.Sys().(*syscall.Stat_t).Uid), 10)
		legacy, err := user.Lookup(oldAgent)
		existing, nextErr := user.Lookup(u.name)
		var unknown user.UnknownUserError
		if nextErr != nil && !errors.As(nextErr, &unknown) {
			return nextErr
		}
		if err != nil {
			recorded, recordErr := present(filepath.Join(filepath.Dir(config), receiptFile))
			if !errors.As(err, &unknown) || !recorded || recordErr != nil || existing == nil || existing.Uid != owner {
				return fmt.Errorf("cannot verify the legacy account: %w", err)
			}
			legacy = existing // usermod already kept the UID on a previous attempt
		}
		if legacy.Uid != owner && (existing == nil || existing.Uid != owner) {
			return fmt.Errorf("cannot verify owner of legacy state %s", state)
		}
		gid := legacy.Gid
		if existing != nil && existing.Uid != legacy.Uid {
			var receipt string
			raw, err := os.ReadFile(filepath.Join(filepath.Dir(config), ".hunt-service-user"))
			if err == nil {
				err = json.Unmarshal(raw, &receipt)
			}
			if err != nil || receipt != existing.Uid {
				return fmt.Errorf("%s already belongs to another account; keeping legacy service", u.name)
			}
			gid = existing.Gid
		}
		if err := checkDestinationGroup(u.name, gid, user.LookupGroup); err != nil {
			return err
		}
	}
	// Install the recovery timer before touching the old listener. On restart the
	// updater repeats this handoff as long as the old service file exists.
	self, err := os.Executable()
	if err != nil {
		return err
	}
	receipt, err := prepareHandoff(old, next, config, state, self)
	if err != nil {
		return err
	}
	definitions := updaterFiles(manager, next)
	if definitions == nil {
		definitions = make(map[string]string)
	}
	definitions[next.unitPath(manager)] = serviceDefinition(manager, next, u)
	if err := checkDefinitions(definitions); err != nil {
		return err
	}
	if err := receipt.installBinary(self, next.Bin); err != nil {
		return err
	}
	if err := installUpdater(); err != nil {
		return err
	}
	if err := stopOldService(manager); err != nil {
		return err
	}
	if !isDarwin() {
		if err := migrateUser(&u, cfg.Scope, config); err != nil {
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
	name := oldAgent
	if manager == "launchd" {
		name = oldLaunchLabel
	}
	return stopAndVerify(manager, name)
}

func migrateUser(u *svcUser, scope Scope, config string) error {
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

// Keep the old entry point usable across atomic updates to the new name.
func migrateTrial(home string) error {
	self, err := os.Executable()
	if err != nil {
		return err
	}
	return linkTrialBinary(home, self)
}

func linkTrialBinary(home, self string) error {
	old := filepath.Join(home, oldAgent)
	if found, err := present(old); !found || err != nil {
		return err
	}
	dir, err := os.Open(home)
	if err != nil {
		return err
	}
	defer dir.Close()
	if err := syscall.Flock(int(dir.Fd()), syscall.LOCK_EX); err != nil {
		return err
	}
	const name = "hunt-agent"
	next := filepath.Join(home, name)
	if target, err := os.Readlink(old); err == nil && target == name {
		info, err := os.Lstat(next)
		if err != nil {
			return err
		}
		if !info.Mode().IsRegular() {
			return fmt.Errorf("unexpected trial binary at %s", next)
		}
		return nil
	}
	info, err := os.Lstat(old)
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() {
		return fmt.Errorf("unexpected trial binary at %s", old)
	}
	exe, err := os.Stat(self)
	if err != nil {
		return err
	}
	if !os.SameFile(exe, info) && !sameBinary(old, self) {
		return fmt.Errorf("cannot verify legacy trial executable %s; keeping both paths", old)
	}
	if err := os.Link(old, next); err != nil {
		if !errors.Is(err, os.ErrExist) {
			return err
		}
		st, err := os.Lstat(next)
		if err != nil {
			return err
		}
		if !st.Mode().IsRegular() || (!os.SameFile(info, st) && !sameBinary(old, next)) {
			return fmt.Errorf("different trial binary at %s; keeping both", next)
		}
	}
	staging, err := os.MkdirTemp(home, ".hunt-link-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(staging)
	link := filepath.Join(staging, oldAgent)
	if err := os.Symlink(name, link); err != nil {
		return err
	}
	return os.Rename(link, old)
}

func sameBinary(a, b string) bool {
	sum := fileSHA(a)
	return sum != "" && sum == fileSHA(b)
}

func migrateCommand() error {
	if home := agentEnv("AGENT_HOME"); home != "" {
		return migrateTrial(home)
	}
	if err := needRoot(); err != nil {
		return err
	}
	return migrateInstalled()
}
