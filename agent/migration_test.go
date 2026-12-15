package main

import (
	"crypto/ed25519"
	"crypto/rand"
	"encoding/base64"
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
	if got := installedPaths("/download/hunt-agent", old, next); got != old {
		t.Fatal(got)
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
		t.Fatal("unsupervised handoff")
	}
	if b, err := os.ReadFile(path); err != nil || string(b) != "previous executable" {
		t.Fatal(err)
	}
	if err := absent(filepath.Join(home, "hunt-agent")); err != nil {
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

func TestMigratedServiceWithMissingUnitKeepsInstallation(t *testing.T) {
	root := fixtureDir(t)
	p := uninstallFixture(t, root, "hunt-agent")
	fixtureFile(t, p.Config, `{"master_fp":"`+strings.Repeat("0", 64)+`"}`, 0600)
	fixtureFile(t, filepath.Join(filepath.Dir(p.Config), preservedService), "", 0600)
	if _, err := managedInstall(p); err == nil || !strings.Contains(err.Error(), "missing its service definition") {
		t.Fatalf("expected missing service definition, got %v", err)
	}
	if err := uninstallSystem(p, "systemd", filepath.Join(root, "absent.service")); err == nil {
		t.Fatal("uninstalled a migrated service with a missing definition")
	}
	for _, path := range []string{p.Config, p.State, p.Bin} {
		if _, err := os.Stat(path); err != nil {
			t.Fatal(err)
		}
	}
}

func TestUninstallResumesAfterFailedDaemonReload(t *testing.T) {
	root := fixtureDir(t)
	exists := func(path string) bool {
		found, err := present(path)
		if err != nil {
			t.Fatal(err)
		}
		return found
	}
	t.Setenv("PATH", root)
	t.Setenv("FIXTURE", root)
	p := uninstallFixture(t, root, "hunt-agent")
	unit := filepath.Join(root, "hunt-agent.service")
	if err := uninstallSystem(p, "systemd", unit); err == nil {
		t.Fatal("accepted missing managed unit without receipt")
	}
	fixtureFile(t, unit, "unit", 0644)
	fixtureFile(t, filepath.Join(root, "systemctl"), `#!/bin/sh
case "$1" in
show) echo inactive ;;
disable) exit 0 ;;
daemon-reload) [ -f "$FIXTURE/retry" ] ;;
*) exit 1 ;;
esac
`, 0755)
	if err := uninstallSystem(p, "systemd", unit); err == nil {
		t.Fatal("ignored failed reload")
	}
	if exists(unit) || !exists(p.Config) || !exists(p.State) {
		t.Fatal("incorrect checkpoint")
	}
	if _, err := managedInstall(p); err == nil {
		t.Fatal("receipt bypassed missing-unit guard")
	}
	fixtureFile(t, filepath.Join(root, "retry"), "", 0600)
	if err := uninstallSystem(p, "systemd", unit); err != nil {
		t.Fatal(err)
	}
	if exists(p.Bin) || exists(p.State) || exists(filepath.Dir(p.Config)) {
		t.Fatal("incomplete uninstall")
	}
}
