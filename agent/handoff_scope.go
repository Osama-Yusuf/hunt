package main

import (
	"crypto/sha256"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/user"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"time"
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
		h.startScopeListener(manager, unit, cfg.Listen, fingerprint(cert.Certificate[0]))
	}
	if err := h.perform(handoffJournal(p), runStep); err != nil {
		return true, err
	}
	fmt.Printf("Saved the new sharing scope. Agent key: %s\n", keyCode(fingerprint(cert.Certificate[0])))
	return true, nil
}

func (h *handoff) startScopeListener(manager, unit, listen, fp string) {
	h.Prepare = append(h.Prepare, stateStep("running", manager, unit, "on", "off", ""),
		handoffStep{Kind: "listener", Path: listen, AgentFP: fp})
}

var errListenerIdentity = errors.New("unexpected replacement listener identity")

func scopeListenerTLS(fp string) *tls.Config {
	return &tls.Config{
		MinVersion:         tls.VersionTLS13,
		InsecureSkipVerify: true, // The installed certificate is pinned below.
		VerifyConnection: func(c tls.ConnectionState) error {
			if len(c.PeerCertificates) == 0 || fingerprint(c.PeerCertificates[0].Raw) != fp {
				return errListenerIdentity
			}
			return nil
		},
	}
}

// The installer verifies the server's TLS 1.3 handshake without sending a
// master credential or an HTTP request.
func verifyScopeListener(listen, fp string) error {
	host, port, err := net.SplitHostPort(listen)
	if err != nil {
		return err
	}
	switch host {
	case "", "0.0.0.0":
		host = "127.0.0.1"
	case "::":
		host = "::1"
	}
	address := net.JoinHostPort(host, port)
	config := scopeListenerTLS(fp)
	end := time.Now().Add(10 * time.Second)
	for time.Now().Before(end) {
		dialer := &net.Dialer{Timeout: time.Second, Deadline: end}
		var conn *tls.Conn
		conn, err = tls.DialWithDialer(dialer, "tcp", address, config)
		if err == nil {
			conn.Close()
			return nil
		}
		if errors.Is(err, errListenerIdentity) {
			break
		}
		time.Sleep(200 * time.Millisecond)
	}
	return fmt.Errorf("could not verify replacement listener at %s: %w", address, err)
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
	file.Mode, file.UID, file.GID = info.Mode()&accessMode, int(st.Uid), int(st.Gid)
	park := parkStep(file.Path, st)
	file.Source = park.Stage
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
