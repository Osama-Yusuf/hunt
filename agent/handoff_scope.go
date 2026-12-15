package main

import (
	"crypto/sha256"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/user"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
)

// Reinstalling a migrated service keeps its boot links, account and identity.
// Journal the scope-bearing files together so a failed reload or restart
// restores the former policy before starting the old listener again.
func reinstallMigratedScope(manager string, p Paths, cfg *Config, pairing *Pairing, image *os.File) (bool, error) {
	preserved, err := present(filepath.Join(filepath.Dir(p.Config), preservedService))
	if err != nil || !preserved || manager == "launchd" || cfg == nil {
		return false, err
	}
	before, err := loadConfig(p.Config)
	if err != nil {
		return true, err
	}
	if before.Scope.Actions == cfg.Scope.Actions && before.Scope.Containers == cfg.Scope.Containers {
		return false, nil
	}
	if manager != "systemd" && manager != "openrc" {
		return true, fmt.Errorf("cannot verify the installed service manager")
	}
	u, err := installedUser(p, before.Scope)
	if err != nil {
		return true, err
	}
	cert, err := tls.LoadX509KeyPair(filepath.Join(p.State, "cert.pem"), filepath.Join(p.State, "key.pem"))
	if err != nil {
		return true, err
	}
	unit := p.unitPath(manager)
	down, err := stopped(manager, unitName(unit))
	if err != nil {
		return true, err
	}

	h := new(handoff)
	if !down {
		h.Prepare = append(h.Prepare, stateStep("running", manager, unit, "off", "on", ""))
	}
	if err := h.planScopeUnit(manager, p, unit, u, cfg.Scope); err != nil {
		return true, err
	}
	if before.Scope.Containers != cfg.Scope.Containers {
		if err := h.planDockerMembership(u.name, cfg.Scope.Containers); err != nil {
			return true, err
		}
	}
	info, err := image.Stat()
	if err != nil {
		return true, err
	}
	digest := sha256.New()
	if _, err := io.Copy(digest, io.NewSectionReader(image, 0, info.Size())); err != nil {
		return true, err
	}
	if err := h.replaceInstalled(handoffStep{Kind: "file", Path: p.Bin, image: image, Digest: fmt.Sprintf("%x", digest.Sum(nil))}); err != nil {
		return true, err
	}
	for _, file := range []struct {
		path  string
		value any
	}{{p.Config, cfg}, {filepath.Join(p.State, "pairing.json"), pairing}} {
		body, err := json.MarshalIndent(file.value, "", "  ")
		if err != nil {
			return true, err
		}
		if err := h.replaceInstalled(handoffStep{Kind: "file", Path: file.path, Body: body}); err != nil {
			return true, err
		}
	}
	if !down {
		h.Prepare = append(h.Prepare, stateStep("running", manager, unit, "on", "off", ""))
	}
	if err := h.perform(handoffJournal(p), runStep); err != nil {
		return true, err
	}
	fmt.Printf("Saved the new sharing scope. Agent key: %s\n", keyCode(fingerprint(cert.Certificate[0])))
	return true, nil
}

func (h *handoff) replaceInstalled(file handoffStep) error {
	digest, info, err := inspectFile(file.Path)
	if err != nil {
		return err
	}
	if file.image != nil && digest == file.Digest {
		return nil
	}
	st := info.Sys().(*syscall.Stat_t)
	file.Mode, file.UID, file.GID = info.Mode().Perm(), int(st.Uid), int(st.Gid)
	park := parkStep(file.Path, st)
	h.Prepare = append(h.Prepare, handoffStep{Kind: "check", Source: file.Path, Digest: digest}, park, file)
	park.Kind = "purge"
	h.Retire = append(h.Retire, park)
	return nil
}

func (h *handoff) planScopeUnit(manager string, p Paths, unit string, before svcUser, scope Scope) error {
	want := before
	want.kill, want.docker = scope.Actions, scope.Containers
	body, err := os.ReadFile(unit)
	if err != nil {
		return err
	}
	oldUnit, newUnit := serviceDefinition(manager, p, before), serviceDefinition(manager, p, want)
	var effective handoffStep
	if manager == "systemd" {
		m, err := systemdProperties(unitName(unit))
		if err != nil {
			return err
		}
		if m["LoadState"] != "loaded" || m["FragmentPath"] != unit || m["NeedDaemonReload"] != "no" ||
			(m["ActiveState"] != "inactive" && m["ActiveState"] != "active") {
			return fmt.Errorf("cannot verify the installed service %s", unit)
		}
		if string(body) != oldUnit {
			// An administrator may already have configured the requested privileges.
			if err := verifyServiceScope(m, scope); err != nil {
				return err
			}
			newUnit = string(body)
		}
		effective = handoffStep{Kind: "effective", Path: unit, Args: strings.Fields(m["DropInPaths"]), ServiceScope: &scope}
	} else {
		if _, err := openRCOverrides(unit, true); err != nil {
			return err
		}
		if string(body) != oldUnit && string(body) != newUnit {
			return fmt.Errorf("review the custom OpenRC service before changing privileges")
		}
	}
	if string(body) != newUnit {
		reload := []string{"systemctl", "daemon-reload"}
		if manager == "systemd" {
			h.Prepare = append(h.Prepare, handoffStep{Kind: "command", Undo: reload})
		}
		if err := h.replaceInstalled(handoffStep{Kind: "file", Path: unit, Body: []byte(newUnit)}); err != nil {
			return err
		}
		if manager == "systemd" {
			h.Prepare = append(h.Prepare, handoffStep{Kind: "command", Args: reload})
		}
	}
	if manager == "systemd" {
		h.Prepare = append(h.Prepare, effective)
	}
	return nil
}

func dockerMembership(name string) (string, bool, error) {
	group, err := user.LookupGroup("docker")
	if err != nil {
		return "", false, err
	}
	account, err := user.Lookup(name)
	if err != nil {
		return "", false, err
	}
	groups, err := account.GroupIds()
	return group.Gid, slices.Contains(groups, group.Gid), err
}

func (h *handoff) planDockerMembership(name string, want bool) error {
	gid, member, err := dockerMembership(name)
	var missing user.UnknownGroupError
	if errors.As(err, &missing) && !want {
		return nil
	}
	if err != nil {
		return err
	}
	if member != want {
		h.Prepare = append(h.Prepare, handoffStep{Kind: "docker-membership", Path: name, Args: []string{gid, fmt.Sprint(want)}})
	}
	return nil
}

// Both directions may be replayed if the journal write was interrupted.
func setDockerMembership(s handoffStep, undo bool) error {
	gid, member, err := dockerMembership(s.Path)
	if err != nil {
		return err
	}
	if gid != s.Args[0] {
		return fmt.Errorf("docker group changed during reinstall")
	}
	want := (s.Args[1] == "true") != undo
	if member == want {
		return nil
	}
	if want {
		if has("usermod") {
			return sh("usermod", "-aG", "docker", s.Path)
		}
		return sh("addgroup", s.Path, "docker")
	}
	if has("gpasswd") {
		return sh("gpasswd", "-d", s.Path, "docker")
	}
	return sh("delgroup", s.Path, "docker")
}

func openRCOverrides(unit string, changingScope bool) ([]string, error) {
	entries, err := os.ReadDir(filepath.Join(filepath.Dir(filepath.Dir(unit)), "conf.d"))
	if err != nil && !os.IsNotExist(err) {
		return nil, err
	}
	var overrides []string
	for _, e := range entries {
		if e.Name() == unitName(unit) || strings.HasPrefix(e.Name(), unitName(unit)+".") {
			if changingScope {
				return nil, fmt.Errorf("review the OpenRC configuration override %s before changing privileges", e.Name())
			}
			overrides = append(overrides, e.Name())
		}
	}
	return overrides, nil
}
