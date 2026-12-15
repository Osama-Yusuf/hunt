package main

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/base64"
	"os"
	"os/user"
	"path/filepath"
	"strings"
	"testing"
)

func TestMovePairedAgent(t *testing.T) {
	for _, separate := range []bool{true, false} {
		root, err := filepath.EvalSymlinks(t.TempDir())
		if err != nil {
			t.Fatal(err)
		}
		t.Setenv("HOME", root)
		t.Setenv("HUNT_AGENT_HOME", root)
		layout := func(name string) Paths {
			dir := filepath.Join(root, name)
			state := filepath.Join(dir, "state")
			if separate {
				state = filepath.Join(root, name+"-state")
			}
			return Paths{filepath.Join(dir, "config.json"), state, filepath.Join(root, "bin", name)}
		}
		old, next := layout(oldAgent), layout("hunt-agent")
		if err := os.MkdirAll(filepath.Dir(old.Config), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(old.Config, []byte("custom listen/scope/master"), 0640); err != nil {
			t.Fatal(err)
		}
		cert, err := loadOrCreateIdentity(old.State)
		if err != nil {
			t.Fatal(err)
		}
		if err := savePairing(old.State, &Pairing{Paired: true}); err != nil {
			t.Fatal(err)
		}
		// Resume after each individual atomic move.
		for i := 0; i < 3; i++ {
			moves, err := agentMoves(old, next)
			if err != nil {
				t.Fatal(err)
			}
			if len(moves) > 0 {
				if err := moveAgentData(moves[:1]); err != nil {
					t.Fatal(err)
				}
			}
		}
		moved, err := loadOrCreateIdentity(next.State)
		if err != nil || !bytes.Equal(moved.Certificate[0], cert.Certificate[0]) || !loadPairing(next.State).Paired {
			t.Fatalf("identity or pairing changed: %v", err)
		}
		if b, err := os.ReadFile(next.Config); err != nil || string(b) != "custom listen/scope/master" {
			t.Fatal("config changed")
		}
		if err := os.MkdirAll(filepath.Dir(old.Config), 0700); err != nil {
			t.Fatal(err)
		}
		if _, err := agentMoves(old, next); err == nil {
			t.Fatal("conflicting directories accepted")
		}
	}
}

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

func TestHandoffVerifiesBinaryAndSplitDataOnRetry(t *testing.T) {
	root := t.TempDir()
	old := Paths{filepath.Join(root, "etc-old", "config"), filepath.Join(root, "state-old"), filepath.Join(root, oldAgent)}
	next := Paths{filepath.Join(root, "etc-new", "config"), filepath.Join(root, "state-new"), filepath.Join(root, "hunt-agent")}
	for _, dir := range []string{filepath.Dir(old.Config), old.State} {
		if err := os.Mkdir(dir, 0700); err != nil {
			t.Fatal(err)
		}
	}
	for _, path := range []string{old.Config, old.Bin, next.Bin} {
		if err := os.WriteFile(path, []byte(path), 0755); err != nil {
			t.Fatal(err)
		}
	}
	prepare := func(config, state string) (renameReceipt, error) {
		return prepareHandoff(old, next, config, state, old.Bin)
	}
	if _, err := prepare(old.Config, old.State); err == nil {
		t.Fatal("accepted unrelated binary")
	}
	if b, _ := os.ReadFile(next.Bin); string(b) != next.Bin {
		t.Fatal("overwrote unrelated binary")
	}
	if err := os.Remove(next.Bin); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(filepath.Dir(old.Config), filepath.Dir(next.Config)); err != nil {
		t.Fatal(err)
	}
	if _, err := prepare(next.Config, old.State); err == nil {
		t.Fatal("combined unverified data")
	}
	if err := os.Rename(filepath.Dir(next.Config), filepath.Dir(old.Config)); err != nil {
		t.Fatal(err)
	}
	r, err := prepare(old.Config, old.State)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(old.Bin, next.Bin); err != nil {
		t.Fatal(err)
	}
	if err := r.installBinary(old.Bin, next.Bin); err == nil {
		t.Fatal("adopted symlink")
	}
	if err := os.Remove(next.Bin); err != nil {
		t.Fatal(err)
	}
	if err := r.installBinary(old.Bin, next.Bin); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(filepath.Dir(old.Config), filepath.Dir(next.Config)); err != nil {
		t.Fatal(err)
	}
	resumed, err := prepare(next.Config, old.State)
	if err != nil || resumed != r {
		t.Fatal(resumed, err)
	}
	if err := resumed.installBinary(old.Bin, next.Bin); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(next.Bin, []byte("administrator replacement"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := resumed.installBinary(old.Bin, next.Bin); err == nil {
		t.Fatal("replaced changed executable on retry")
	}
	if err := os.Mkdir(next.State, 0700); err != nil {
		t.Fatal(err)
	}
	if _, err := prepare(next.Config, next.State); err == nil {
		t.Fatal("adopted unrelated state")
	}
}

func TestDestinationGroupMustMatchPrimaryGID(t *testing.T) {
	for _, c := range []struct {
		gid    string
		err    error
		accept bool
	}{
		{"42", nil, true}, {"43", nil, false}, {"", user.UnknownGroupError("hunt-agent"), true}, {"", os.ErrPermission, false},
	} {
		lookup := func(name string) (*user.Group, error) {
			if name != "hunt-agent" {
				t.Fatal(name)
			}
			return &user.Group{Gid: c.gid}, c.err
		}
		if err := checkDestinationGroup("hunt-agent", "42", lookup); (err == nil) != c.accept {
			t.Fatal(c, err)
		}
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
	unit := filepath.Join(root, oldAgent)
	for path, body := range map[string]string{unit: "service", filepath.Join(root, "rc-service"): rc,
		filepath.Join(root, "rc-update"): "#!/bin/sh\n[ \"$*\" = 'del devdock-agent default' ]\n"} {
		if err := os.WriteFile(path, []byte(body), 0755); err != nil {
			t.Fatal(err)
		}
	}
	p := legacyPaths()
	if p.unitPath("openrc") != "/etc/init.d/devdock-agent" {
		t.Fatal(p.unitPath("openrc"))
	}
	if err := uninstallService("openrc", p, unit); err == nil {
		t.Fatal("accepted still-running daemon")
	}
	if _, err := os.Stat(unit); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "can-stop"), nil, 0600); err != nil {
		t.Fatal(err)
	}
	if err := uninstallService("openrc", p, unit); err != nil {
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

func TestLegacyTrialCommandsFollowAtomicUpdates(t *testing.T) {
	home := t.TempDir()
	old, next := filepath.Join(home, oldAgent), filepath.Join(home, "hunt-agent")
	if err := os.WriteFile(old, []byte("release one"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(next, []byte("unrelated"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := linkTrialBinary(home, old); err == nil {
		t.Fatal("accepted conflicting trial")
	}
	if err := os.Remove(next); err != nil {
		t.Fatal(err)
	}
	if err := linkTrialBinary(home, old); err != nil {
		t.Fatal(err)
	}
	release := filepath.Join(home, "download")
	if err := os.WriteFile(release, []byte("release two"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(release, next); err != nil {
		t.Fatal(err)
	}
	if err := linkTrialBinary(home, old); err != nil {
		t.Fatal(err)
	}
	if b, err := os.ReadFile(old); err != nil || string(b) != "release two" {
		t.Fatal(string(b), err)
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

func TestMigrationRefusesChangedServiceDefinitions(t *testing.T) {
	path := filepath.Join(t.TempDir(), "hunt-agent.service")
	want := map[string]string{path: "expected"}
	if err := checkDefinitions(want); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("expected"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := checkDefinitions(want); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("local service"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := checkDefinitions(want); err == nil {
		t.Fatal("accepted unrelated service")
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
	if err := removeInstall(p, true, false, "none"); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{p.Bin, p.Config, p.State} {
		if _, err := os.Stat(path); !os.IsNotExist(err) {
			t.Fatal(path, err)
		}
	}
}
