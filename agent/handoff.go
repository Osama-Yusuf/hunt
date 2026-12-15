package main

import (
	"bytes"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"slices"

	"strings"
	"syscall"
	"time"
)

// A root-owned journal lives outside both installations. Until Hunt confirms
// the replacement, recovery undoes the attempted prefix in reverse order.
// After commit, only idempotent retirement actions remain.
type handoffStep struct {
	PairExpires                       time.Time `json:",omitzero"`
	MasterFP, AgentFP                 string    `json:",omitempty"`
	ServiceScope                      *Scope    `json:",omitempty"`
	Published                         bool      // durable before the candidate can consume a staged pairing token
	Device, Inode                     uint64
	image                             *os.File // held across rollback if this command runs from the staged binary
	Kind, Path, Source, Digest, Stage string
	Body                              []byte
	Mode                              os.FileMode
	UID, GID                          int
	Args                              []string
	Undo                              []string
}

type handoff struct {
	OldUser            *handoffStep
	RetiringUser       bool
	Prepare, Retire    []handoffStep
	Attempted, Retired int
	Committed          bool
}

func syncDir(path string) error {
	f, err := os.Open(path)
	if err != nil {
		return err
	}
	defer f.Close()
	return f.Sync()
}

func (h *handoff) save(path string) error {
	if err := writeJSON(path, h, 0600); err != nil {
		return err
	}
	return syncDir(filepath.Dir(path))
}

func (h *handoff) recover(path string, run func(handoffStep, bool) error) error {
	if h.RetiringUser && !h.Committed {
		// userdel may have completed just before the journal update. The
		// original account is the commit witness across that interruption.
		account, err := user.Lookup(h.OldUser.Path)
		var missing user.UnknownUserError
		if errors.As(err, &missing) {
			h.Committed = true
		} else if err != nil {
			return err
		} else if account.Uid != fmt.Sprint(h.OldUser.UID) {
			return fmt.Errorf("legacy service account changed during retirement")
		}
		h.RetiringUser = false
	}
	if h.Committed {
		for h.Retired < len(h.Retire) {
			if err := h.save(path); err != nil {
				return err
			}
			if err := run(h.Retire[h.Retired], false); err != nil {
				return err
			}
			h.Retired++
		}
	} else {
		for h.Attempted > 0 {
			if err := h.save(path); err != nil {
				return err
			}
			if err := run(h.Prepare[h.Attempted-1], true); err != nil {
				return err
			}
			h.Attempted--
		}
	}
	if err := removeUnit(path); err != nil {
		return err
	}
	return syncDir(filepath.Dir(path))
}

func (h *handoff) perform(path string, run func(handoffStep, bool) error) error {
	// Every temporary name is durable before it can appear on disk.
	for i, s := range h.Prepare {
		if s.Kind == "file" {
			stage := filepath.Join(filepath.Dir(s.Path), ".hunt-copy-"+newToken())
			h.Prepare[i].Stage = stage
			h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: stage})
		}
	}
	for i, step := range h.Prepare {
		h.Attempted = i + 1
		if err := h.save(path); err != nil {
			h.Attempted = i
			return errors.Join(err, h.recover(path, run))
		}
		if err := run(step, false); err != nil {
			if errors.Is(err, os.ErrExist) && step.Kind == "dir" {
				h.Attempted--
			}
			return errors.Join(err, h.recover(path, run))
		}
		if step.Kind == "file" {
			h.Prepare[i].Published = true
		}
	}
	if h.OldUser != nil {
		h.RetiringUser = true
		if err := h.save(path); err != nil {
			h.RetiringUser = false
			return errors.Join(err, h.recover(path, run))
		}
		if err := run(*h.OldUser, false); err != nil {
			return errors.Join(err, h.recover(path, run))
		}
	}
	h.Committed = true
	if err := h.save(path); err != nil {
		return err
	}
	return h.recover(path, run)
}

// Open the source without following a final link, even if the old daemon
// replaced a state file after the inventory. State has a root-owned parent.
func plainFile(path string) (*os.File, os.FileInfo, error) {
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		return nil, nil, err
	}
	info, err := f.Stat()
	if err == nil && !info.Mode().IsRegular() {
		err = fmt.Errorf("unexpected file at %s", path)
	}
	if err != nil {
		f.Close()
		return nil, nil, err
	}
	return f, info, nil
}

func inspectFile(path string) (string, os.FileInfo, error) {
	f, info, err := plainFile(path)
	if err != nil {
		return "", nil, err
	}
	defer f.Close()
	sum := sha256.New()
	if _, err := io.Copy(sum, f); err != nil {
		return "", nil, err
	}
	return fmt.Sprintf("%x", sum.Sum(nil)), info, nil
}

// Keep the staging inode as the receipt until commit. If O_EXCL or link
// loses a race, rollback can distinguish the other installer's destination.
func (s handoffStep) discardCopy() error {
	stage, err := os.Lstat(s.Stage)
	if os.IsNotExist(err) {
		return nil
	}
	if err != nil {
		return err
	}
	dst, err := os.Lstat(s.Path)
	if err != nil && !os.IsNotExist(err) {
		return err
	}
	if err == nil && os.SameFile(stage, dst) {
		if err := os.Remove(s.Path); err != nil {
			return err
		}
	} else if err == nil && s.Published && filepath.Base(s.Path) == "pairing.json" && loadPairing(filepath.Dir(s.Path)).Paired {
		// Pair consumes the staged token by atomically replacing its own file.
		if err := os.Remove(s.Path); err != nil {
			return err
		}
	}
	return removeUnit(s.Stage)
}

func (s handoffStep) publish() error {
	var src io.Reader = bytes.NewReader(s.Body)
	if s.image != nil {
		info, err := s.image.Stat()
		if err != nil {
			return err
		}
		src = io.NewSectionReader(s.image, 0, info.Size())
	}
	var original *os.File
	if s.Source != "" {
		f, _, err := plainFile(s.Source)
		if err != nil {
			return err
		}
		defer f.Close()
		original = f
		if s.Body == nil && s.image == nil {
			src = f
		}
	}
	f, err := os.OpenFile(s.Stage, os.O_RDWR|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	defer f.Close()
	sum := sha256.New()
	if _, err := io.Copy(io.MultiWriter(f, sum), src); err != nil {
		return err
	}
	expected := s.Digest
	if s.Body != nil {
		expected = fmt.Sprintf("%x", sha256.Sum256(s.Body))
	}
	if fmt.Sprintf("%x", sum.Sum(nil)) != expected {
		return fmt.Errorf("%s changed during copy", s.Source)
	}
	if err := f.Chown(s.UID, s.GID); err != nil {
		return err
	}
	if err := f.Chmod(s.Mode); err != nil {
		return err
	}
	if original != nil {
		if err := transferAccess(original, f, true); err != nil {
			return err
		}
	}
	if err := f.Sync(); err != nil {
		return err
	}
	if _, err := f.Seek(0, io.SeekStart); err != nil {
		return err
	}
	sum.Reset()
	if _, err := io.Copy(sum, f); err != nil {
		return err
	}
	if fmt.Sprintf("%x", sum.Sum(nil)) != expected {
		return fmt.Errorf("copy of %s failed verification", s.Source)
	}
	if err := os.Link(f.Name(), s.Path); err != nil {
		return err
	}
	return syncDir(filepath.Dir(s.Path))
}

func runStep(s handoffStep, undo bool) error {
	switch s.Kind {
	case "dir":
		if undo {
			return removeUnit(s.Path)
		}
		if err := os.Mkdir(s.Path, s.Mode); err != nil {
			return err
		}
		if err := os.Chown(s.Path, s.UID, s.GID); err != nil {
			return err
		}
		if err := os.Chmod(s.Path, s.Mode); err != nil {
			return err
		}
		if s.Source != "" {
			return checkAccessPaths(s.Source, s.Path, true)
		}
		return nil
	case "file":
		if undo {
			return s.discardCopy()
		}
		return s.publish()
	case "remove":
		if s.Digest != "" {
			digest, _, err := inspectFile(s.Path)
			if os.IsNotExist(err) {
				return nil
			}
			if err != nil {
				return err
			}
			if digest != s.Digest {
				return fmt.Errorf("preserving changed file %s", s.Path)
			}
		}
		return removeUnit(s.Path)
	case "check":
		if undo {
			return nil
		}
		digest, _, err := inspectFile(s.Source)
		if err != nil {
			return err
		}
		if digest != s.Digest {
			return fmt.Errorf("%s changed during handoff", s.Source)
		}
		return nil
	case "check-access":
		if undo {
			return nil
		}
		return checkAccessPaths(s.Source, s.Path, false)
	case "inventory":
		if undo {
			return nil
		}
		entries, err := os.ReadDir(s.Path)
		if err != nil {
			return err
		}
		if len(entries) != len(s.Args) {
			return fmt.Errorf("contents of %s changed", s.Path)
		}
		for i, e := range entries {
			if e.Name() != s.Args[i] {
				return fmt.Errorf("contents of %s changed", s.Path)
			}
		}
		return nil
	case "park", "purge":
		return s.retirePath(undo)
	case "docker-membership":
		return setDockerMembership(s, undo)
	case "group", "account":
		return accountStep(s, undo)
	case "effective":
		if undo {
			return nil
		}
		m, err := systemdProperties(unitName(s.Path))
		if err != nil {
			return err
		}
		if m["LoadState"] != "loaded" || m["FragmentPath"] != s.Path || m["DropInPaths"] != strings.Join(s.Args, " ") || m["NeedDaemonReload"] != "no" {
			return fmt.Errorf("destination has unexpected effective settings: %s", s.Path)
		}
		if s.ServiceScope != nil {
			return verifyServiceScope(m, *s.ServiceScope)
		}
		return nil
	case "link", "unlink":
		install := (s.Kind == "link") != undo
		target, err := os.Readlink(s.Path)
		if os.IsNotExist(err) {
			if install {
				return os.Symlink(s.Source, s.Path)
			}
			return nil
		}
		if err != nil {
			return err
		}
		if target != s.Source {
			return fmt.Errorf("changed service enablement link %s", s.Path)
		}
		if !install {
			return os.Remove(s.Path)
		}
		return nil
	case "running", "boot":
		args := s.Args
		if undo {
			args = s.Undo
		}
		if len(args) == 0 {
			return nil
		}
		return serviceState(s.Kind, args)
	case "command":
		args := s.Args
		if undo {
			args = s.Undo
		}
		if len(args) == 0 {
			return nil
		}
		return sh(args[0], args[1:]...)
	case "listener":
		if undo {
			return nil
		}
		return verifyScopeListener(s.Path, s.AgentFP)
	case "verified":
		if undo {
			return nil
		}
		// A reinstall allows the full pairing window for manual confirmation.
		// An unattended migration restores the legacy listener if Hunt is offline.
		end := s.PairExpires
		if end.IsZero() {
			end = time.Now().Add(time.Minute)
		}
		for time.Now().Before(end) {
			if s.masterConfirmed() {
				return nil
			}
			time.Sleep(250 * time.Millisecond)
		}
		return fmt.Errorf("Hunt did not confirm the paired replacement; open Machines and retry")
	}
	return fmt.Errorf("unknown handoff step %q", s.Kind)
}

// The installer trusts only the pins and challenge in its own journal.
func (s handoffStep) masterConfirmed() bool {
	f, _, err := plainFile(s.Path)
	if err != nil {
		return false
	}
	defer f.Close()
	var ack migrationAck
	b, err := io.ReadAll(io.LimitReader(f, 8193))
	if err != nil || len(b) > 8192 || json.Unmarshal(b, &ack) != nil || ack.Nonce != s.Source || fingerprint(ack.Cert) != s.MasterFP {
		return false
	}
	cert, err := x509.ParseCertificate(ack.Cert)
	message := []byte("hunt-migration-v1\n" + s.AgentFP + "\n" + s.Source)
	return err == nil && cert.CheckSignature(x509.ECDSAWithSHA256, message, ack.Sig) == nil
}

// Quarantine an original only after pairing verification. Until commit, the
// original inode can be put back even if a subsequent retirement step fails.
func (s handoffStep) retirePath(undo bool) error {
	from, to := s.Path, s.Stage
	if undo || s.Kind == "purge" {
		from, to = to, from
	}
	info, err := os.Lstat(from)
	if os.IsNotExist(err) && (undo || s.Kind == "purge") {
		return nil
	}
	if err != nil {
		return err
	}
	st := info.Sys().(*syscall.Stat_t)
	if uint64(st.Dev) != s.Device || uint64(st.Ino) != s.Inode {
		return fmt.Errorf("preserving changed path %s", from)
	}
	if s.Kind == "purge" {
		return os.RemoveAll(from)
	}
	if err := absent(to); err != nil {
		return err
	}
	if err := os.Rename(from, to); err != nil {
		return err
	}
	return syncDir(filepath.Dir(to))
}

func parkStep(src string, st *syscall.Stat_t) handoffStep {
	return handoffStep{Kind: "park", Path: src, Stage: filepath.Join(filepath.Dir(src), ".hunt-retired-"+newToken()), Device: uint64(st.Dev), Inode: uint64(st.Ino)}
}

func (h *handoff) quarantineOriginals(next Paths) error {
	var rest []handoffStep
	var originals []string
	dirs := make(map[string]bool)
	for _, s := range h.Retire {
		if s.Kind != "remove" || s.Path == filepath.Join(next.State, ackFile) || s.Path == filepath.Join(filepath.Dir(next.Config), probeFile) {
			rest = append(rest, s)
			continue
		}
		originals = append(originals, s.Path)
		if s.Digest == "" {
			dirs[s.Path] = true
		} else {
			h.Prepare = append(h.Prepare, handoffStep{Kind: "check", Source: s.Path, Digest: s.Digest})
		}
	}
	for dir := range dirs {
		entries, err := os.ReadDir(dir)
		if err != nil {
			return err
		}
		var names []string
		for _, entry := range entries {
			path := filepath.Join(dir, entry.Name())
			if !slices.Contains(originals, path) {
				return fmt.Errorf("unverified file %s", path)
			}
			names = append(names, entry.Name())
		}
		h.Prepare = append(h.Prepare, handoffStep{Kind: "inventory", Path: dir, Args: names})
	}
	for _, s := range h.Prepare {
		if (s.Kind == "file" || s.Kind == "dir") && s.Source != "" {
			h.Prepare = append(h.Prepare, handoffStep{Kind: "check-access", Source: s.Source, Path: s.Path})
		}
	}
	for _, src := range originals {
		if dirs[filepath.Dir(src)] {
			continue
		} // retire an intact tree together
		info, err := os.Lstat(src)
		if err != nil {
			return err
		}
		st := info.Sys().(*syscall.Stat_t)
		s := parkStep(src, st)
		h.Prepare = append(h.Prepare, s)
		s.Kind = "purge"
		rest = append(rest, s)
	}
	h.Retire = rest
	return nil
}

func absent(path string) error {
	found, err := present(path)
	if err != nil {
		return err
	}
	if found {
		return fmt.Errorf("%s already exists; keeping both installations", path)
	}
	return nil
}

func output(name string, args ...string) (string, error) {
	b, err := exec.Command(name, args...).Output()
	return strings.TrimSpace(string(b)), err
}

func handoffJournal(next Paths) string {
	return filepath.Join(filepath.Dir(filepath.Dir(next.Config)), ".hunt-agent-handoff.json")
}

func migrateInstalled(cfg *Config, pairing *Pairing, image *os.File) (bool, error) {
	old, next := legacyPaths(), defaultPaths()
	manager := initSystem()
	journal := handoffJournal(next)
	lock, err := os.Open(filepath.Dir(journal))
	if err != nil {
		return false, err
	}
	defer lock.Close()
	if err = syscall.Flock(int(lock.Fd()), syscall.LOCK_EX); err != nil {
		return false, err
	}
	if f, info, err := plainFile(journal); err == nil {
		defer f.Close()
		if err := checkUpdaterBinary(filepath.Dir(journal)); err != nil {
			return true, err
		}
		if info.Sys().(*syscall.Stat_t).Uid != 0 || info.Mode().Perm() != 0600 {
			return true, fmt.Errorf("unexpected migration journal owner or permissions")
		}
		b, err := io.ReadAll(f)
		if err != nil {
			return true, err
		}
		var prior handoff
		if err := json.Unmarshal(b, &prior); err != nil {
			return true, err
		}
		if err := prior.recover(journal, runStep); err != nil {
			return true, err
		}
		if prior.Committed && cfg == nil {
			return true, nil
		}
	} else if !os.IsNotExist(err) {
		return false, err
	}
	if exists, err := present(old.unitPath(manager)); err != nil || !exists {
		if err != nil {
			return false, err
		}
		// An unrecognized legacy installation must never fall through to a stock install.
		for _, p := range []string{old.Config, old.State, old.Bin, oldUnit("systemd"), oldUnit("openrc"), oldUnit("launchd")} {
			if found, err := present(p); err != nil {
				return true, err
			} else if found {
				return true, fmt.Errorf("legacy installation has no verified service; reinstall under its supervisor")
			}
		}
		return reinstallMigratedScope(manager, next, cfg, pairing, image)
	}
	if err := checkUpdaterBinary(filepath.Dir(journal)); err != nil {
		return true, err
	}
	plan, err := planHandoff(manager, old, next, cfg, pairing, image)
	if err != nil {
		return true, err
	}
	return true, plan.perform(journal, runStep)
}

func (h *handoff) file(src, dst string, body []byte, uid, gid int, retire bool) error {
	if err := absent(dst); err != nil {
		return err
	}
	digest, info, err := inspectFile(src)
	if err != nil {
		return err
	}
	h.Prepare = append(h.Prepare, handoffStep{Kind: "file", Source: src, Path: dst, Digest: digest, Mode: info.Mode() & accessMode, Body: body, UID: uid, GID: gid})
	if retire {
		h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: src, Digest: digest})
	}
	return nil
}

func (h *handoff) directory(src, dst string, uid, gid int) error {
	if err := absent(dst); err != nil {
		return err
	}
	info, err := os.Lstat(src)
	if err != nil {
		return err
	}
	if !info.IsDir() {
		return fmt.Errorf("unexpected directory %s", src)
	}
	h.Prepare = append(h.Prepare, handoffStep{Kind: "dir", Source: src, Path: dst, Mode: info.Mode() & accessMode, UID: uid, GID: gid})
	return nil
}

func planHandoff(manager string, old, next Paths, requested *Config, pairing *Pairing, image *os.File) (*handoff, error) {
	cfg, err := loadConfig(old.Config)
	if err != nil {
		return nil, err
	}
	cert, err := tls.LoadX509KeyPair(filepath.Join(old.State, "cert.pem"), filepath.Join(old.State, "key.pem"))
	if err != nil {
		return nil, err
	}
	if requested == nil && !loadPairing(old.State).Paired {
		return nil, fmt.Errorf("pair the existing installation in Hunt before migrating")
	}
	if err := checkUpdaterBinary(filepath.Dir(next.Bin)); err != nil {
		return nil, err
	}
	h := new(handoff)
	legacy, err := resolveInstalledUser(old, cfg.Scope, manager, old.unitPath(manager), user.Lookup)
	if err != nil {
		return nil, err
	}
	u := legacy
	if manager != "launchd" {
		u, err = h.planAccount(legacy, requested)
		if err != nil {
			return nil, err
		}
	}
	info, err := image.Stat()
	if err != nil {
		return nil, err
	}
	dst, err := os.Lstat(next.Bin)
	if os.IsNotExist(err) {
		sum := sha256.New()
		if _, err := io.Copy(sum, io.NewSectionReader(image, 0, info.Size())); err != nil {
			return nil, err
		}
		h.Prepare = append(h.Prepare, handoffStep{Kind: "file", Path: next.Bin, Mode: 0755, Digest: fmt.Sprintf("%x", sum.Sum(nil)), image: image})
	} else if err != nil {
		return nil, err
	} else if !dst.Mode().IsRegular() || !os.SameFile(info, dst) {
		return nil, fmt.Errorf("different binary exists at %s", next.Bin)
	} else if err := checkUpdaterBinary(next.Bin); err != nil {
		return nil, err
	}
	digest, _, err := inspectFile(old.Bin)
	if err != nil {
		return nil, err
	}
	h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: old.Bin, Digest: digest})

	if err := h.copyData(old, next, legacy, u, requested, pairing); err != nil {
		return nil, err
	}

	h.Prepare = append(h.Prepare, handoffStep{Kind: "file", Path: filepath.Join(filepath.Dir(next.Config), preservedService), Body: []byte("1"), Mode: 0644, UID: 0, GID: 0})
	nonce := newToken()
	probe := filepath.Join(filepath.Dir(next.Config), probeFile)
	ack := filepath.Join(next.State, ackFile)
	h.Prepare = append(h.Prepare, handoffStep{Kind: "file", Path: probe, Body: []byte(nonce), Mode: 0444, UID: 0, GID: 0})
	h.Prepare = append(h.Prepare, handoffStep{Kind: "file", Path: ack, Body: []byte{}, Mode: 0600, UID: u.uid, GID: u.gid})
	h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: probe}, handoffStep{Kind: "remove", Path: ack})
	changeScope := requested != nil && manager != "launchd" && (requested.Scope.Actions != u.kill || requested.Scope.Containers != u.docker)
	if err := h.planServices(manager, old, next, ack, nonce, u, changeScope); err != nil {
		return nil, err
	}
	masterFP := cfg.MasterFP
	if requested != nil {
		masterFP = requested.MasterFP
	}
	for i := range h.Prepare {
		if h.Prepare[i].Kind == "verified" {
			if pairing != nil {
				h.Prepare[i].PairExpires = pairing.Expires
			}
			h.Prepare[i].MasterFP = masterFP
			h.Prepare[i].AgentFP = fingerprint(cert.Certificate[0])
		}
	}
	if changeScope {
		want := u
		want.kill, want.docker = requested.Scope.Actions, requested.Scope.Containers
		for i, s := range h.Prepare {
			if s.Kind == "effective" && s.Path == next.unitPath(manager) {
				h.Prepare[i].ServiceScope = &requested.Scope
			}
			if s.Kind == "file" && s.Path == next.unitPath(manager) {
				if string(s.Body) != serviceDefinition(manager, next, u) {
					return nil, fmt.Errorf("review the custom unit before changing container or action privileges")
				}
				h.Prepare[i].Body = []byte(serviceDefinition(manager, next, want))
			}
		}
		if want.docker && !u.docker {
			if _, err := user.LookupGroup("docker"); err == nil {
				args := []string{"addgroup", u.name, "docker"}
				if has("usermod") {
					args = []string{"usermod", "-aG", "docker", u.name}
				}
				for i, s := range h.Prepare {
					if s.Kind == "account" {
						h.Prepare = slices.Insert(h.Prepare, i+1, handoffStep{Kind: "command", Args: args})
						break
					}
				}
			}
		}
	}
	h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: old.State}, handoffStep{Kind: "remove", Path: filepath.Dir(old.Config)})
	if manager != "launchd" {
		h.OldUser = &handoffStep{Kind: "account", Path: oldAgent, UID: legacy.uid, Args: []string{"remove"}}
		h.Retire = append(h.Retire, handoffStep{Kind: "group", Path: oldAgent, GID: legacy.gid, Args: []string{"remove"}})
	}
	if requested != nil {
		fmt.Printf("Pair the replacement in Hunt on %s. Agent key: %s\n", requested.Listen, keyCode(fingerprint(cert.Certificate[0])))
	}
	// The upgrade supplies new executable bytes. Verify that retiring the
	// previous binary also preserves its access controls.
	h.Prepare = append(h.Prepare, handoffStep{Kind: "check-access", Source: old.Bin, Path: next.Bin})
	return h, h.quarantineOriginals(next)
}

func (h *handoff) copyData(old, next Paths, legacy, u svcUser, requested *Config, pairing *Pairing) error {
	configDir := filepath.Dir(old.Config)
	for _, tree := range [][2]string{{configDir, filepath.Dir(next.Config)}, {old.State, next.State}} {
		info, err := os.Lstat(tree[0])
		if err != nil {
			return err
		}
		st := info.Sys().(*syscall.Stat_t)
		uid, gid := int(st.Uid), int(st.Gid)
		if uid == legacy.uid {
			uid = u.uid
		}
		if gid == legacy.gid {
			gid = u.gid
		}
		if tree[0] == old.State && uid != u.uid {
			return fmt.Errorf("unexpected legacy state owner")
		}
		if tree[0] == configDir && (uid != os.Geteuid() || info.Mode().Perm()&0022 != 0) {
			return fmt.Errorf("unexpected legacy config permissions")
		}
		if err := h.directory(tree[0], tree[1], uid, gid); err != nil {
			return err
		}
		entries, err := os.ReadDir(tree[0])
		if err != nil {
			return err
		}
		for _, entry := range entries {
			src := filepath.Join(tree[0], entry.Name())
			if src == old.State {
				continue
			}
			dst := filepath.Join(tree[1], entry.Name())
			if entry.Name() == probeFile || entry.Name() == ackFile || entry.Name() == preservedService || entry.Name() == ".hunt-rename.json" {
				return fmt.Errorf("migration file conflict")
			}
			meta, err := entry.Info()
			if err != nil {
				return err
			}
			owner := meta.Sys().(*syscall.Stat_t)
			fu, fg := int(owner.Uid), int(owner.Gid)
			if fu == legacy.uid {
				fu = u.uid
			}
			if fg == legacy.gid {
				fg = u.gid
			}
			var body []byte
			if src == old.Config && requested != nil {
				body, err = json.MarshalIndent(requested, "", "  ")
			}
			if src == filepath.Join(old.State, "pairing.json") && pairing != nil {
				body, err = json.MarshalIndent(pairing, "", "  ")
			}
			if err != nil {
				return err
			}
			if err := h.file(src, dst, body, fu, fg, true); err != nil {
				return err
			}
		}
	}
	return nil
}
