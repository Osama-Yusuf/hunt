package main

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"net/http/httptest"
	"os"
	"os/user"
	"path/filepath"
	"strings"
	"testing"
)

func TestLegacyEnvFallback(t *testing.T) {
	t.Setenv("DEVDOCK_TOKEN", "old")
	t.Setenv("HUNT_TOKEN", "")
	os.Unsetenv("HUNT_TOKEN")
	if agentEnv("TOKEN") != "old" {
		t.Fatal("missing alias")
	}
	t.Setenv("HUNT_TOKEN", "new")
	if agentEnv("TOKEN") != "new" {
		t.Fatal("old alias overrides preference")
	}
}

func TestInstallationSelectionKeepsPolicyAndKeysTogether(t *testing.T) {
	root := t.TempDir()
	layout := func(name string) Paths {
		dir := filepath.Join(root, name)
		return Paths{filepath.Join(dir, "config.json"), filepath.Join(dir, "state"), filepath.Join(root, "bin", name)}
	}
	old, next := layout(oldAgent), layout("hunt-agent")
	for _, p := range []Paths{old, next} {
		if err := os.MkdirAll(p.State, 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p.Config, []byte(p.Bin), 0600); err != nil {
			t.Fatal(err)
		}
	}
	for _, want := range []Paths{old, next} {
		got := installedPaths(want.Bin, old, next)
		if got != want || got.serviceName() != filepath.Base(want.Bin) {
			t.Fatalf("selected %+v for %s", got, want.Bin)
		}
	}
	if err := os.Remove(next.Config); err != nil {
		t.Fatal(err)
	}
	if got := installedPaths(next.Bin, old, next); got != next {
		t.Fatal("installed Hunt binary selected legacy paths", got)
	}
	if got := installedPaths("/download/hunt-agent", old, next); got != old {
		t.Fatal(got)
	}
	fixtureFile(t, next.Config, "current", 0600)
	if err := os.RemoveAll(filepath.Dir(old.Config)); err != nil {
		t.Fatal(err)
	}
	if got := installedPaths(old.Bin, old, next); got != old {
		t.Fatal("orphaned legacy binary selected Hunt paths", got)
	}
}

func TestPendingOpenRCUninstallChecksLegacyServiceBeforeRemovingUnit(t *testing.T) {
	root := t.TempDir()
	t.Setenv("PATH", root)
	t.Setenv("SERVICE_FIXTURE", root)
	rc := `#!/bin/sh
echo "$*" >> "$SERVICE_FIXTURE/calls"
[ "$1" = devdock-agent ] || exit 1
case "$2" in
status) [ -f "$SERVICE_FIXTURE/stopped" ] && exit 3; exit 0 ;;
stop) [ -f "$SERVICE_FIXTURE/can-stop" ] && : > "$SERVICE_FIXTURE/stopped"; exit 0 ;;
esac
exit 1
`
	unit := filepath.Join(root, "init.d", oldAgent)
	for _, dir := range []string{"init.d", "runlevels"} {
		if err := os.Mkdir(filepath.Join(root, dir), 0755); err != nil {
			t.Fatal(err)
		}
	}
	for path, body := range map[string]string{unit: "service", filepath.Join(root, "rc-service"): rc,
		filepath.Join(root, "rc-update"): "#!/bin/sh\n[ \"$*\" = 'del devdock-agent default' ]\n"} {
		if err := os.WriteFile(path, []byte(body), 0755); err != nil {
			t.Fatal(err)
		}
	}
	p := uninstallFixture(t, root, oldAgent)
	if p.unitPath("openrc") != "/etc/init.d/devdock-agent" {
		t.Fatal(p.unitPath("openrc"))
	}
	if err := uninstallSystem(p, "openrc", unit); err == nil {
		t.Fatal("accepted still-running daemon")
	}
	if _, err := os.Stat(unit); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "can-stop"), nil, 0600); err != nil {
		t.Fatal(err)
	}
	if err := uninstallSystem(p, "openrc", unit); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(unit); !os.IsNotExist(err) {
		t.Fatal(err)
	}
	calls, err := os.ReadFile(filepath.Join(root, "calls"))
	if err != nil || string(calls) != strings.Repeat("devdock-agent status\ndevdock-agent stop\ndevdock-agent status\n", 2) {
		t.Fatalf("%s: %v", calls, err)
	}
}

func TestSupervisedTrialIsLeftIntact(t *testing.T) {
	home := t.TempDir()
	path := filepath.Join(home, oldAgent)
	if err := os.WriteFile(path, []byte("previous executable"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := checkTrial(home); err == nil {
		t.Fatal("accepted a supervised legacy trial")
	}
	if b, err := os.ReadFile(path); err != nil || string(b) != "previous executable" {
		t.Fatal(err)
	}
	if _, err := os.Lstat(filepath.Join(home, "hunt-agent")); !os.IsNotExist(err) {
		t.Fatal(err)
	}
}

func TestReadOnlyAndInvalidCommandsLeaveLegacyTrialIntact(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HUNT_AGENT_HOME", home)
	old, next := filepath.Join(home, oldAgent), filepath.Join(home, "hunt-agent")
	if err := os.WriteFile(old, []byte("legacy"), 0755); err != nil {
		t.Fatal(err)
	}
	for _, args := range [][]string{{"--help"}, {"--invalid"}, {"--token", "bad"}, {"--port", "-2"}} {
		if err := command("install", args); err == nil {
			t.Fatal(args)
		}
	}
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	previous := updateKey
	t.Cleanup(func() { updateKey = previous })
	updateKey = base64.StdEncoding.EncodeToString(pub)
	body := []byte(`{"version":"999.0","expires":"2099-01-01T00:00:00Z"}`)
	manifest := filepath.Join(home, "manifest")
	if err := os.WriteFile(manifest, body, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(manifest+".sig", []byte(base64.StdEncoding.EncodeToString(ed25519.Sign(priv, body))), 0600); err != nil {
		t.Fatal(err)
	}
	if err := command("update", []string{"--check=true", "--manifest", manifest}); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Lstat(next); !os.IsNotExist(err) {
		t.Fatal("migrated before validation or on check", err)
	}
}

func TestRepairsResolveTheAccountOfTheSelectedService(t *testing.T) {
	for _, p := range []Paths{legacyPaths(), defaultPaths()} {
		want := filepath.Base(p.Bin)
		u, err := resolveInstalledUser(p, Scope{}, "openrc", p.unitPath("openrc"), func(name string) (*user.User, error) {
			if name != want {
				t.Fatalf("looked up %s for %s", name, p.Config)
			}
			return &user.User{Username: name, Uid: "88", Gid: "99"}, nil
		})
		if err != nil || u.uid != 88 || u.gid != 99 || u.name != want {
			t.Fatal(u, err)
		}
	}
}

func TestUnmanagedPairAndUninstallWithoutManager(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("PATH", home)
	p := Paths{filepath.Join(home, "etc/config"), filepath.Join(home, "state"), filepath.Join(home, "hunt-agent")}
	for _, dir := range []string{filepath.Dir(p.Config), p.State} {
		if err := os.Mkdir(dir, 0700); err != nil {
			t.Fatal(err)
		}
	}
	for _, path := range []string{p.Config, p.Bin} {
		if err := os.WriteFile(path, nil, 0600); err != nil {
			t.Fatal(err)
		}
	}
	for i := 0; i < 2; i++ {
		uid, gid, err := pairingOwner(p, false, Scope{})
		if err != nil || uid != os.Getuid() || gid != os.Getgid() {
			t.Fatal(uid, gid, err)
		}
		if err := writeOwnedJSON(filepath.Join(p.State, "pairing.json"), &Pairing{Token: newToken()}, 0600, uid, gid); err != nil {
			t.Fatal(err)
		}
	}
	if err := removeInstall(p, true, false); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{p.Bin, p.Config, p.State} {
		if _, err := os.Stat(path); !os.IsNotExist(err) {
			t.Fatal(path, err)
		}
	}
}

func TestUnmanagedInstallRefusesEverySurvivingLegacyPath(t *testing.T) {
	for _, part := range []string{"config", "state", "binary"} {
		t.Run(part, func(t *testing.T) {
			root := t.TempDir()
			old := Paths{filepath.Join(root, "config"), filepath.Join(root, "state"), filepath.Join(root, "binary")}
			if err := requireNoLegacyInstall(old); err != nil {
				t.Fatal(err)
			}
			if part == "state" {
				if err := os.Mkdir(old.State, 0700); err != nil {
					t.Fatal(err)
				}
				fixtureFile(t, filepath.Join(old.State, "pairing.json"), "paired", 0600)
			} else {
				fixtureFile(t, filepath.Join(root, part), "legacy", 0600)
			}
			if err := requireNoLegacyInstall(old); err == nil {
				t.Fatal("accepted legacy " + part)
			}
		})
	}
}

func TestOpenRCUninstallRemovesVerifiedRunlevels(t *testing.T) {
	for _, levels := range [][]string{nil, {"work"}, {"default", "work"}} {
		t.Run("levels-"+strings.Join(levels, "-"), func(t *testing.T) {
			root := fixtureDir(t)
			t.Setenv("PATH", root)
			t.Setenv("FIXTURE", root)
			for _, dir := range []string{"init.d", "runlevels"} {
				if err := os.Mkdir(filepath.Join(root, dir), 0755); err != nil {
					t.Fatal(err)
				}
			}
			unit := filepath.Join(root, "init.d", oldAgent)
			fixtureFile(t, unit, "service", 0755)
			fixtureFile(t, filepath.Join(root, "rc-service"), "#!/bin/sh\n[ \"$2\" = status ] && exit 3\nexit 1\n", 0755)
			fixtureFile(t, filepath.Join(root, "rc-update"), "#!/bin/sh\n[ \"$1\" = del ] && /bin/rm \"$FIXTURE/runlevels/$3/$2\"\n", 0755)
			for _, level := range levels {
				dir := filepath.Join(root, "runlevels", level)
				if err := os.Mkdir(dir, 0755); err != nil {
					t.Fatal(err)
				}
				if err := os.Symlink(unit, filepath.Join(dir, oldAgent)); err != nil {
					t.Fatal(err)
				}
			}
			if err := uninstallSystem(uninstallFixture(t, root, oldAgent), "openrc", unit); err != nil {
				t.Fatal(err)
			}
			for _, level := range levels {
				if found, err := present(filepath.Join(root, "runlevels", level, oldAgent)); err != nil || found {
					t.Fatal(level, err)
				}
			}
		})
	}
}

func uninstallFixture(t *testing.T, root, name string) Paths {
	t.Helper()
	p := Paths{filepath.Join(root, "config", "config.json"), filepath.Join(root, "state"), filepath.Join(root, name)}
	for _, dir := range []string{filepath.Dir(p.Config), p.State} {
		if err := os.Mkdir(dir, 0700); err != nil {
			t.Fatal(err)
		}
	}
	if err := writeJSON(p.Config, Config{ServiceMode: "managed", MasterFP: strings.Repeat("0", 64)}, 0600); err != nil {
		t.Fatal(err)
	}
	fixtureFile(t, p.Bin, "agent", 0700)
	return p
}

func fixtureDir(t *testing.T) string {
	t.Helper()
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	return root
}

func fixtureFile(t *testing.T, path, body string, mode os.FileMode) {
	t.Helper()
	if err := os.WriteFile(path, []byte(body), mode); err != nil {
		t.Fatal(err)
	}
}
func TestReinstallCopiesOnlyThePinnedLegacyIdentity(t *testing.T) {
	root := t.TempDir()
	old := filepath.Join(root, "old")
	next := filepath.Join(root, "new")
	cert, err := loadOrCreateIdentity(old)
	if err != nil {
		t.Fatal(err)
	}
	pin := fingerprint(cert.Certificate[0])
	if err := copyPairedIdentity(old, next, strings.Repeat("0", 64)); err == nil {
		t.Fatal("accepted the wrong machine")
	}
	if _, err := os.Stat(next); !os.IsNotExist(err) {
		t.Fatal("wrote destination before checking pin", err)
	}
	if err := copyPairedIdentity(old, next, pin); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"cert.pem", "key.pem"} {
		from, err := os.ReadFile(filepath.Join(old, name))
		if err != nil {
			t.Fatal(err)
		}
		to, err := os.ReadFile(filepath.Join(next, name))
		if err != nil || !bytes.Equal(from, to) {
			t.Fatalf("%s changed: %v", name, err)
		}
	}
	if err := copyPairedIdentity(old, next, pin); err == nil {
		t.Fatal("overwrote an existing identity")
	}
}

func TestLegacyStatusUsesTheInstalledPairing(t *testing.T) {
	root := t.TempDir()
	p := Paths{filepath.Join(root, "config.json"), root, filepath.Join(root, oldAgent)}
	if err := savePairing(p.State, &Pairing{Paired: true}); err != nil {
		t.Fatal(err)
	}
	a := Agent{p: p, cfg: &Config{}, agentFP: "installed-pin"}
	response := httptest.NewRecorder()
	a.routes().ServeHTTP(response, httptest.NewRequest("GET", "/v1/info", nil))
	var info struct {
		Paired, LegacyInstall bool
		AgentFP               string
	}
	if err := json.Unmarshal(response.Body.Bytes(), &info); err != nil {
		t.Fatal(err)
	}
	if !info.Paired || !info.LegacyInstall || info.AgentFP != a.agentFP {
		t.Fatal(info)
	}
}

func TestInterruptedReinstall(t *testing.T) {
	for _, phase := range []string{"pending", "verified"} {
		t.Run(phase, func(t *testing.T) {
			root := fixtureDir(t)
			t.Setenv("PATH", root)
			t.Setenv("FIXTURE", root)
			t.Setenv("HUNT_AGENT_HOME", root) // no host updater
			for _, dir := range []string{"legacy", "hunt", "units"} {
				if err := os.MkdirAll(filepath.Join(root, dir), 0755); err != nil {
					t.Fatal(err)
				}
			}
			old := uninstallFixture(t, filepath.Join(root, "legacy"), oldAgent)
			next := uninstallFixture(t, filepath.Join(root, "hunt"), "hunt-agent")
			oldUnit := filepath.Join(root, "units", oldAgent+".service")
			nextUnit := filepath.Join(root, "units", "hunt-agent.service")
			fixtureFile(t, oldUnit, "legacy", 0644)
			fixtureFile(t, filepath.Join(root, oldAgent+".enabled"), "", 0600)
			fixtureFile(t, filepath.Join(root, "systemctl"), `#!/bin/sh
cd "$FIXTURE" || exit 1
case "$1" in
daemon-reload) ;;
show) [ -f "$4.running" ] && echo active || echo inactive ;;
stop) [ -f can-stop ] && /bin/rm "$2.running" ;;
start|restart) [ ! -f hunt-agent.running ] && [ ! -f devdock-agent.running ] && : > "$2.running" ;;
disable) /bin/rm -f "$2.enabled" ;;
enable) [ ! -f devdock-agent.enabled ] && : > "$2.enabled" ;;
*) exit 1 ;;
esac
`, 0755)
			// DevDock is stopped but still enabled. Starting Hunt for the pairing
			// check must leave it out of the boot configuration.
			if err := startService(next, svcUser{}, "systemd", nextUnit, true); err != nil {
				t.Fatal(err)
			}
			keep, drop := old, next
			if phase == "verified" {
				keep, drop = next, old
				// A reboot after verification starts DevDock again.
				if err := os.Remove(filepath.Join(root, "hunt-agent.running")); err != nil {
					t.Fatal(err)
				}
				fixtureFile(t, filepath.Join(root, oldAgent+".running"), "", 0600)
			}
			marker := filepath.Dir(next.Config) + ".reinstall"
			if err := writeJSON(marker, reinstallPhase{"master", "agent", "systemd", phase}, 0600); err != nil {
				t.Fatal(err)
			}
			retry := func() error { return reinstall(old, next, "systemd", oldUnit, nextUnit, "master", "agent") }
			if err := retry(); err == nil {
				t.Fatal("ignored service stop failure")
			}
			if found, err := present(marker); err != nil || !found {
				t.Fatal("lost the phase after failed recovery", err)
			}
			fixtureFile(t, filepath.Join(root, "can-stop"), "", 0600)
			if err := retry(); err != nil {
				t.Fatal(err)
			}
			for _, path := range []string{keep.Config, keep.State, keep.Bin, filepath.Join(root, keep.serviceName()+".enabled"), filepath.Join(root, keep.serviceName()+".running")} {
				if found, err := present(path); err != nil || !found {
					t.Errorf("missing %s: %v", path, err)
				}
			}
			for _, path := range []string{marker, drop.Config, drop.State, drop.Bin, filepath.Join(root, drop.serviceName()+".enabled"), filepath.Join(root, drop.serviceName()+".running")} {
				if found, err := present(path); err != nil || found {
					t.Errorf("left %s: %v", path, err)
				}
			}
		})
	}
}
