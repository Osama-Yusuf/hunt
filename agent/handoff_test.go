package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http/httptest"
	"os"
	"os/user"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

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

func TestSystemdHandoffPreservesEffectiveUnitAndBootState(t *testing.T) {
	for _, active := range []bool{true, false} {
		for _, enabled := range []bool{true, false} {
			for _, confirm := range []bool{true, false} {
				t.Run(fmt.Sprintf("active-%v-enabled-%v-confirm-%v", active, enabled, confirm), func(t *testing.T) {
					dir := fixtureDir(t)
					t.Setenv("HOME", dir)
					t.Setenv("PATH", dir)
					t.Setenv("FIXTURE", dir)
					old := Paths{filepath.Join(dir, "old.json"), filepath.Join(dir, "old-state"), filepath.Join(dir, oldAgent)}
					next := Paths{filepath.Join(dir, "new.json"), filepath.Join(dir, "new-state"), filepath.Join(dir, "hunt-agent")}
					unit := serviceHandoff{old: old.Bin + ".service", new: next.Bin + ".service"}
					oldName, newName := unitName(unit.old), unitName(unit.new)
					exists := func(p string) bool {
						ok, err := present(p)
						if err != nil {
							t.Fatal(err)
						}
						return ok
					}
					if active {
						fixtureFile(t, unit.old+".active", "", 0600)
					}
					wants := filepath.Join(dir, "custom.target.wants")
					if err := os.Mkdir(wants, 0755); err != nil {
						t.Fatal(err)
					}
					if enabled {
						if err := os.Symlink("../"+oldName, filepath.Join(wants, oldName)); err != nil {
							t.Fatal(err)
						}
					}
					fixtureFile(t, unit.old, "[Service]\nExecStart="+old.Bin+" run\nUser="+oldAgent+"\nCPUQuota=13%\n", 0644)
					if err := os.Mkdir(unit.old+".d", 0700); err != nil {
						t.Fatal(err)
					}
					if err := os.Mkdir(filepath.Join(dir, "service.d"), 0755); err != nil {
						t.Fatal(err)
					}
					fixtureFile(t, filepath.Join(dir, "service.d", "10-shared.conf"), "[Service]\nTasksMax=42\n", 0644)
					override := "[Service]\nEnvironment=REGION=west\nMemoryMax=33M\n"
					fixtureFile(t, filepath.Join(unit.old+".d", "20-policy.conf"), override, 0644)
					fixtureFile(t, old.Config, "old port and master", 0600)
					fixtureFile(t, filepath.Join(dir, "systemctl"), `#!/bin/sh
cd "$FIXTURE" || exit 1
echo "$*" >> calls
case "$1" in
show)
  if [ "$2" = "--property=ActiveState" ]; then
    if [ -e "$4.active" ]; then echo active; else echo inactive; fi
    exit 0
  fi
  if [ ! -f "$3" ]; then echo LoadState=not-found; exit 4; fi
  echo LoadState=loaded
  echo "FragmentPath=$FIXTURE/$3"
  echo "DropInPaths=$FIXTURE/service.d/10-shared.conf $FIXTURE/$3.d/20-policy.conf"
  echo NeedDaemonReload=no
  if [ -L "custom.target.wants/$3" ]; then echo UnitFileState=enabled; else echo UnitFileState=disabled; fi
  if [ -f "$3.active" ]; then echo ActiveState=active; else echo ActiveState=inactive; fi ;;
start)
  if [ "$2" = hunt-agent.service ]; then
    [ ! -e devdock-agent.service.active ] && [ "$(/bin/cat new.json)" = 'final port and master' ] || exit 1
  fi
  : > "$2.active" ;;
stop) /bin/rm -f "$2.active" ;;
enable) : > "$2.enabled" ;;
disable) /bin/rm -f "$2.enabled" ;;
daemon-reload) ;;
*) exit 1 ;;
esac
`, 0755)
					h := new(handoff)
					if err := h.file(old.Config, next.Config, []byte("final port and master"), os.Getuid(), os.Getgid(), true); err != nil {
						t.Fatal(err)
					}
					if err := h.inspectService("systemd", &unit, old, next); err != nil {
						t.Fatal(err)
					}
					if err := h.activateServices("systemd", []serviceHandoff{unit}, "ack", "nonce"); err != nil {
						t.Fatal(err)
					}
					if err := h.quarantineOriginals(next); err != nil {
						t.Fatal(err)
					}
					journal := filepath.Join(dir, "journal")
					err := h.perform(journal, func(s handoffStep, undo bool) error {
						b, err := os.ReadFile(journal)
						if err != nil {
							t.Fatal(err)
						}
						var j handoff
						if err := json.Unmarshal(b, &j); err != nil {
							t.Fatal(err)
						}
						if s.Kind == "verified" && !undo {
							if j.Committed || !exists(unit.old) || !exists(old.Config) || !exists(unit.new+".active") {
								t.Fatal("premature retirement")
							}
							b, err := os.ReadFile(unit.new)
							if err != nil || !strings.Contains(string(b), "CPUQuota=13%") || !strings.Contains(string(b), "User=hunt-agent") {
								t.Fatal(string(b), err)
							}
							b, err = os.ReadFile(filepath.Join(unit.new+".d", "20-policy.conf"))
							if err != nil || string(b) != override {
								t.Fatal(string(b), err)
							}
							if !confirm {
								return errors.New("pairing not confirmed")
							}
							return nil
						}
						return runStep(s, undo)
					})
					if (err == nil) != confirm {
						t.Fatal(err)
					}
					keep, retired := newName, oldName
					if !confirm {
						keep, retired = oldName, newName
					}
					if exists(journal) || !exists(filepath.Join(dir, keep)) || exists(filepath.Join(dir, retired)) {
						t.Fatal("wrong installed unit", err)
					}
					if exists(filepath.Join(dir, keep+".active")) != active || exists(filepath.Join(wants, keep)) != enabled {
						t.Fatal("changed runtime or boot state")
					}
					if !confirm && (exists(next.Config) || exists(unit.new+".d")) {
						t.Fatal("partial destination")
					}
				})
			}
		}
	}
}

func TestJournalRecoversBeforeAndAfterEveryStep(t *testing.T) {
	for _, after := range []bool{false, true} {
		for stop := 0; stop < 5; stop++ {
			dir := fixtureDir(t)
			t.Setenv("HOME", dir)
			journal := filepath.Join(dir, "journal")
			h := handoff{Prepare: []handoffStep{{Kind: "account"}, {Kind: "copy"}, {Kind: "verify"}}, Retire: []handoffStep{{Kind: "retire files"}, {Kind: "retire user"}}}
			installed := map[string]bool{}
			n := 0
			run := func(s handoffStep, undo bool) error { installed[s.Kind] = !undo; return nil }
			crash := func() {
				defer func() {
					if recover() != "interrupt" {
						t.Fatal("missing interrupt")
					}
				}()
				_ = h.perform(journal, func(s handoffStep, undo bool) error {
					if n == stop && !after {
						panic("interrupt")
					}
					_ = run(s, undo)
					if n == stop {
						panic("interrupt")
					}
					n++
					return nil
				})
			}
			crash()
			var resumed handoff
			b, err := os.ReadFile(journal)
			if err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(b, &resumed); err != nil {
				t.Fatal(err)
			}
			if err := resumed.recover(journal, run); err != nil {
				t.Fatal(err)
			}
			for _, s := range append(h.Prepare, h.Retire...) {
				if installed[s.Kind] != (stop >= 3) {
					t.Fatal(after, stop, s.Kind)
				}
			}
		}
	}
}

func TestMigrationProofRequiresPairedCandidateAndMatchingProbe(t *testing.T) {
	home := fixtureDir(t)
	t.Setenv("HOME", home)
	a := Agent{p: Paths{filepath.Join(home, "config"), home, filepath.Join(home, "hunt-agent")}}
	nonce := newToken()
	fixtureFile(t, filepath.Join(home, probeFile), nonce, 0400)
	ack := filepath.Join(home, ackFile)
	fixtureFile(t, ack, "", 0600)
	master, err := loadOrCreateIdentity(filepath.Join(home, "master"))
	if err != nil {
		t.Fatal(err)
	}
	peer, err := x509.ParseCertificate(master.Certificate[0])
	if err != nil {
		t.Fatal(err)
	}
	step := handoffStep{Path: ack, Source: nonce, MasterFP: fingerprint(peer.Raw), AgentFP: newToken()}
	send := func(token, signedAgent string) int {
		hash := sha256.Sum256([]byte("hunt-migration-v1\n" + signedAgent + "\n" + token))
		sig, err := ecdsa.SignASN1(rand.Reader, master.PrivateKey.(*ecdsa.PrivateKey), hash[:])
		if err != nil {
			t.Fatal(err)
		}
		body, _ := json.Marshal(migrationAck{Nonce: token, Sig: sig})
		r := httptest.NewRecorder()
		req := httptest.NewRequest("POST", "/v1/migration", bytes.NewReader(body))
		req.TLS = &tls.ConnectionState{PeerCertificates: []*x509.Certificate{peer}}
		a.confirmMigration(r, req)
		return r.Code
	}
	if send(nonce, step.AgentFP) != 409 {
		t.Fatal("unpaired agent accepted")
	}
	if err := savePairing(home, &Pairing{Paired: true}); err != nil {
		t.Fatal(err)
	}
	fixtureFile(t, ack, nonce, 0600)
	if step.masterConfirmed() {
		t.Fatal("bare challenge accepted")
	}
	if send(newToken(), step.AgentFP) != 409 {
		t.Fatal("stale nonce accepted")
	}
	if send(nonce, newToken()) != 200 || step.masterConfirmed() {
		t.Fatal("signature for another agent accepted")
	}
	if send(nonce, step.AgentFP) != 200 || !step.masterConfirmed() {
		t.Fatal("valid confirmation failed")
	}
	stale := step
	stale.Source = newToken()
	if stale.masterConfirmed() {
		t.Fatal("replayed receipt accepted")
	}
	step.MasterFP = newToken()
	if step.masterConfirmed() {
		t.Fatal("untrusted signer accepted")
	}
	a.p.Bin = filepath.Join(home, oldAgent)
	if send(nonce, step.AgentFP) != 409 {
		t.Fatal("legacy agent confirmed replacement")
	}

}

func TestLaunchdMigrationRefusesAnUnrelatedLoadedPlist(t *testing.T) {
	dir := fixtureDir(t)
	t.Setenv("HOME", dir)
	t.Setenv("PATH", dir)
	fixtureFile(t, filepath.Join(dir, "launchctl"), "#!/bin/sh\necho ' path = /Library/LaunchAgents/foreign.plist'\n", 0755)
	if _, err := launchStatus(filepath.Join(dir, "dev.hunt.agent.plist")); err == nil {
		t.Fatal("unrelated source accepted")
	}
}

func TestOpenRCPreservesNondefaultRunlevelAndConfiguration(t *testing.T) {
	dir := fixtureDir(t)
	t.Setenv("HOME", dir)
	t.Setenv("PATH", dir)
	old, next := legacyPaths(), defaultPaths()
	for _, name := range []string{"init.d", "conf.d", "runlevels/work"} {
		if err := os.MkdirAll(filepath.Join(dir, name), 0755); err != nil {
			t.Fatal(err)
		}
	}
	s := serviceHandoff{old: filepath.Join(dir, "init.d", oldAgent), new: filepath.Join(dir, "init.d", "hunt-agent")}
	fixtureFile(t, s.old, "#!/sbin/openrc-run\ncommand="+old.Bin+"\n", 0755)
	cfg := filepath.Join(dir, "conf.d", oldAgent+".work")
	fixtureFile(t, cfg, "capabilities=cap_kill\n", 0640)
	if err := os.Symlink(s.old, filepath.Join(dir, "runlevels/work", oldAgent)); err != nil {
		t.Fatal(err)
	}
	fixtureFile(t, filepath.Join(dir, "rc-service"), "#!/bin/sh\nexit 3\n", 0755)
	s.changeScope = true
	for _, override := range []string{cfg, filepath.Join(dir, "conf.d", "hunt-agent")} {
		if override != cfg {
			if err := os.Rename(cfg, override); err != nil {
				t.Fatal(err)
			}
		}
		h := new(handoff)
		if err := h.inspectService("openrc", &s, old, next); err == nil || !strings.Contains(err.Error(), filepath.Base(override)) || len(h.Prepare) != 0 {
			t.Fatalf("scope change with %s: plan=%v err=%v", override, h.Prepare, err)
		}
		if override != cfg {
			if err := os.Rename(override, cfg); err != nil {
				t.Fatal(err)
			}
		}
	}
	s.changeScope = false
	h := new(handoff)
	if err := h.inspectService("openrc", &s, old, next); err != nil {
		t.Fatal(err)
	}
	if s.active || strings.Join(s.levels, ",") != "work" {
		t.Fatal(s)
	}
	for _, step := range h.Prepare {
		if step.Source == cfg && step.Path == filepath.Join(dir, "conf.d", "hunt-agent.work") && string(step.Body) == "capabilities=cap_kill\n" {
			return
		}
	}
	t.Fatal("lost OpenRC configuration")
}

func TestLaunchdCopiesEffectiveDisabledOverrideAndCustomProperties(t *testing.T) {
	if !isDarwin() {
		t.Skip("plutil is shipped with macOS")
	}
	dir := fixtureDir(t)
	t.Setenv("HOME", dir)
	t.Setenv("PATH", dir)
	t.Setenv("FIXTURE", dir)
	old, next := legacyPaths(), defaultPaths()
	s := serviceHandoff{old: filepath.Join(dir, oldLaunchLabel+".plist"), new: filepath.Join(dir, "dev.hunt.agent.plist")}
	fixtureFile(t, s.old, `<?xml version="1.0"?><plist version="1.0"><dict>
<key>Label</key><string>dev.devdock.agent</string>
<key>ProgramArguments</key><array><string>/usr/local/bin/devdock-agent</string><string>run</string></array>
<key>UserName</key><string>original-admin</string>
<key>ThrottleInterval</key><integer>34</integer>
</dict></plist>`, 0644)
	fixtureFile(t, filepath.Join(dir, "launchctl"), `#!/bin/sh
case "$1 $2" in
'print system/dev.devdock.agent') echo " path = $FIXTURE/dev.devdock.agent.plist";;
'print system/dev.hunt.agent') exit 113;;
'print-disabled system') echo '"dev.devdock.agent" => disabled';;
*) exit 1;;
esac
`, 0755)
	h := new(handoff)
	if err := h.inspectService("launchd", &s, old, next); err != nil {
		t.Fatal(err)
	}
	if !s.active {
		t.Fatal("lost loaded state")
	}
	body := h.Prepare[0].Body
	fixtureFile(t, s.new, string(body), 0644)
	for key, want := range map[string]string{"Label": "dev.hunt.agent", "UserName": "original-admin", "Disabled": "true", "ThrottleInterval": "34", "ProgramArguments.0": next.Bin} {
		got, err := output("/usr/bin/plutil", "-extract", key, "raw", "-o", "-", s.new)
		if err != nil || got != want {
			t.Fatal(key, got, err)
		}
	}
}

func TestInterruptedAlpineAccountCreationChecksRecordedIdentity(t *testing.T) {
	home := fixtureDir(t)
	t.Setenv("HOME", home)
	t.Setenv("PATH", home)
	for _, name := range []string{"adduser", "deluser"} {
		fixtureFile(t, filepath.Join(home, name), "#!/bin/sh\necho \"$*\" >> \"$HOME/"+name+".log\"\n", 0755)
	}
	step := handoffStep{Kind: "account", Path: "hunt-agent", UID: 812, GID: 812, Source: "Hunt migration " + newToken()}
	journal := filepath.Join(home, "journal")
	h := handoff{Prepare: []handoffStep{step}, Attempted: 1}
	if err := h.save(journal); err != nil {
		t.Fatal(err)
	}
	var account user.User
	lookup := func(string) (*user.User, error) { return &account, nil }
	if err := changeAccount(step, false, lookup, nil); err != nil {
		t.Fatal(err)
	}
	b, err := os.ReadFile(filepath.Join(home, "adduser.log"))
	if err != nil || !strings.Contains(string(b), "-u 812 -G hunt-agent -g "+step.Source) {
		t.Fatal(string(b), err)
	}
	// adduser succeeded and the process died before recording completion.
	b, err = os.ReadFile(journal)
	if err != nil {
		t.Fatal(err)
	}
	var resumed handoff
	if err := json.Unmarshal(b, &resumed); err != nil {
		t.Fatal(err)
	}
	undo := func(s handoffStep, back bool) error { return changeAccount(s, back, lookup, nil) }
	account = user.User{Uid: "812", Gid: "812", Name: "unrelated"}
	if err := resumed.recover(journal, undo); err == nil {
		t.Fatal("removed foreign user")
	}
	if err := absent(filepath.Join(home, "deluser.log")); err != nil {
		t.Fatal(err)
	}
	account.Name = step.Source
	if err := resumed.recover(journal, undo); err != nil {
		t.Fatal(err)
	}
	if b, err := os.ReadFile(filepath.Join(home, "deluser.log")); err != nil || string(b) != "hunt-agent\n" {
		t.Fatal(string(b), err)
	}
}

func TestRollbackPreservesConflictingDestination(t *testing.T) {
	for _, name := range []string{"agent", "pairing.json"} {
		home := fixtureDir(t)
		t.Setenv("HOME", home)
		dst := filepath.Join(home, name)
		existing := `{"paired":true}`
		fixtureFile(t, dst, existing, 0600)
		h := handoff{Prepare: []handoffStep{{Kind: "file", Path: dst, Mode: 0600, Body: []byte("replacement"), UID: os.Getuid(), GID: os.Getgid()}}}
		if err := h.perform(filepath.Join(home, "journal"), runStep); err == nil {
			t.Fatal("overwrote existing file")
		}
		if b, err := os.ReadFile(dst); err != nil || string(b) != existing {
			t.Fatal(string(b), err)
		}
		entries, err := os.ReadDir(home)
		if err != nil || len(entries) != 1 {
			t.Fatal(entries, err)
		}
	}
}

func TestCopiesIdentityPolicyAndPairingBeforeCleanup(t *testing.T) {
	for _, nested := range []bool{true, false} {
		for _, install := range []bool{true, false} {
			home := fixtureDir(t)
			t.Setenv("HOME", home)
			paths := func(name string) Paths {
				configDir := filepath.Join(home, name+"-config")
				state := filepath.Join(home, name+"-state")
				if nested {
					state = filepath.Join(configDir, "state")
				}
				return Paths{filepath.Join(configDir, "config.json"), state, filepath.Join(home, name)}
			}
			old, next := paths(oldAgent), paths("hunt-agent")
			if err := os.Mkdir(filepath.Dir(old.Config), 0750); err != nil {
				t.Fatal(err)
			}
			cfg := &Config{MasterFP: strings.Repeat("0", 64), Listen: ":4111", Networks: "private", Scope: RecommendedScope()}
			if err := writeJSON(old.Config, cfg, 0640); err != nil {
				t.Fatal(err)
			}
			cert, err := loadOrCreateIdentity(old.State)
			if err != nil {
				t.Fatal(err)
			}
			if err := savePairing(old.State, &Pairing{Paired: true}); err != nil {
				t.Fatal(err)
			}
			var requested *Config
			var pairing *Pairing
			want := *cfg
			if install {
				want.Listen = ":8112"
				want.MasterFP = strings.Repeat("1", 64)
				want.Scope.Ports = false
				requested = &want
				pairing = &Pairing{Token: newToken()}
			}
			u := svcUser{uid: os.Getuid(), gid: os.Getgid()}
			h := new(handoff)
			if err := h.copyData(old, next, u, u, requested, pairing); err != nil {
				t.Fatal(err)
			}
			h.Prepare = append(h.Prepare, handoffStep{Kind: "inspect"})
			err = h.perform(filepath.Join(home, "journal"), func(step handoffStep, undo bool) error {
				if step.Kind != "inspect" {
					return runStep(step, undo)
				}
				if undo {
					return nil
				}
				got, err := loadConfig(next.Config)
				if err != nil || *got != want {
					t.Fatal(got, err)
				}
				copied, err := tls.LoadX509KeyPair(filepath.Join(next.State, "cert.pem"), filepath.Join(next.State, "key.pem"))
				if err != nil || !bytes.Equal(copied.Certificate[0], cert.Certificate[0]) {
					t.Fatal("changed agent key", err)
				}
				if pr := loadPairing(next.State); pr.Paired == install || install && pr.Token != pairing.Token {
					t.Fatal("wrong pairing")
				}
				return errors.New("unreachable Hunt")
			})
			if err == nil || !loadPairing(old.State).Paired {
				t.Fatal("lost old pairing")
			}
			restored, err := loadConfig(old.Config)
			if err != nil || *restored != *cfg {
				t.Fatal(restored, err)
			}
			if err := absent(filepath.Dir(next.Config)); err != nil {
				t.Fatal(err)
			}
			if err := absent(next.State); err != nil {
				t.Fatal(err)
			}
		}
	}
}

func TestFailureDuringRetirementRestoresOriginalTrees(t *testing.T) {
	for _, fail := range []bool{true, false} {
		home := fixtureDir(t)
		t.Setenv("HOME", home)
		old := filepath.Join(home, "old")
		if err := os.Mkdir(old, 0700); err != nil {
			t.Fatal(err)
		}
		config := filepath.Join(old, "config.json")
		unit := filepath.Join(home, "old.service")
		fixtureFile(t, config, "policy", 0600)
		fixtureFile(t, unit, "unit", 0644)
		h := new(handoff)
		for _, path := range []string{config, unit} {
			h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: path, Digest: fileSHA(path)})
		}
		h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: old})
		if err := h.quarantineOriginals(Paths{Config: filepath.Join(home, "new/config"), State: filepath.Join(home, "new/state")}); err != nil {
			t.Fatal(err)
		}
		journal := filepath.Join(home, "journal")
		err := h.perform(journal, func(s handoffStep, undo bool) error {
			if s.Kind == "park" && !undo && s.Path == old && fail {
				return fmt.Errorf("busy volume")
			}
			return runStep(s, undo)
		})
		if (err != nil) != fail {
			t.Fatal(err)
		}
		if fail {
			if b, e := os.ReadFile(config); e != nil || string(b) != "policy" {
				t.Fatal(string(b), e)
			}
			if b, e := os.ReadFile(unit); e != nil || string(b) != "unit" {
				t.Fatal(string(b), e)
			}
		} else if entries, err := os.ReadDir(home); err != nil || len(entries) != 0 {
			t.Fatal(entries, err)
		}
	}
}

func TestHandoffCopiesOnlyRequestedDockerMembership(t *testing.T) {
	t.Setenv("PATH", t.TempDir())
	for _, tc := range []struct {
		requested *Config
		docker    bool
	}{{nil, true}, {&Config{}, false}, {&Config{Scope: Scope{Containers: true}}, true}} {
		h := new(handoff)
		h.copyMembership("hunt-agent", "operators", tc.requested)
		h.copyMembership("hunt-agent", "docker", tc.requested)
		if len(h.Prepare) == 0 || strings.Join(h.Prepare[0].Args, " ") != "addgroup hunt-agent operators" {
			t.Fatal(h.Prepare)
		}
		if (len(h.Prepare) == 2) != tc.docker || tc.docker && strings.Join(h.Prepare[1].Args, " ") != "addgroup hunt-agent docker" {
			t.Fatal(h.Prepare)
		}
	}
}

func TestPendingJournalIsVisibleDuringPairingProbe(t *testing.T) {
	dir := fixtureDir(t)
	p := Paths{filepath.Join(dir, "agent", "config.json"), filepath.Join(dir, "agent"), filepath.Join(dir, "hunt-agent")}
	if err := os.Mkdir(p.State, 0700); err != nil {
		t.Fatal(err)
	}
	if err := savePairing(p.State, &Pairing{Paired: true}); err != nil {
		t.Fatal(err)
	}
	nonce := newToken()
	fixtureFile(t, filepath.Join(p.State, probeFile), nonce, 0444)
	fixtureFile(t, handoffJournal(p), "pending", 0600)
	a := Agent{p: p}
	snap := &Snapshot{}
	a.migrationStatus(snap, p, "")
	if snap.Migration != nonce || !snap.PendingRename {
		t.Fatalf("%+v", snap)
	}
	if err := os.Remove(handoffJournal(p)); err != nil {
		t.Fatal(err)
	}
	a.migrationStatus(snap, p, "")
	if snap.Migration != nonce || snap.PendingRename {
		t.Fatalf("%+v", snap)
	}
}

func TestEffectiveServiceRejectsPrivilegesFromDropIns(t *testing.T) {
	dir := fixtureDir(t)
	t.Setenv("PATH", dir)
	unit := filepath.Join(dir, "hunt-agent.service")
	drop := unit + ".d/privileges.conf"
	t.Setenv("UNIT", unit)
	t.Setenv("DROP", drop)
	fixtureFile(t, filepath.Join(dir, "systemctl"), `#!/bin/sh
echo "LoadState=loaded"
echo "FragmentPath=$UNIT"
echo "DropInPaths=$DROP"
echo "NeedDaemonReload=no"
echo "User=hunt-agent"
echo "Group=hunt-agent"
echo "NoNewPrivileges=yes"
echo "SupplementaryGroups=$GROUP_OVERRIDE"
echo "AmbientCapabilities=$CAP_OVERRIDE"
echo "CapabilityBoundingSet=$CAP_OVERRIDE"
`, 0755)
	step := handoffStep{Kind: "effective", Path: unit, Args: []string{drop}, ServiceScope: &Scope{}}
	for _, tc := range []struct {
		groups, caps string
		valid        bool
	}{{"docker", "", false}, {"", "CAP_KILL", false}, {"", "", true}} {
		t.Setenv("GROUP_OVERRIDE", tc.groups)
		t.Setenv("CAP_OVERRIDE", tc.caps)
		if err := runStep(step, false); (err == nil) != tc.valid {
			t.Fatalf("%+v: %v", tc, err)
		}
	}
}

func TestManualRetryOfFailedUpdater(t *testing.T) {
	t.Setenv("INVOCATION_ID", "this-update")
	for _, tc := range []struct {
		state, invocation, unitType string
		updater, ok                 bool
	}{
		{"failed", "", "oneshot", true, true},
		{"failed", "", "simple", true, false},
		{"failed", "", "oneshot", false, false},
		{"activating", "other", "oneshot", true, false},
		{"activating", "this-update", "oneshot", true, true},
		{"deactivating", "this-update", "oneshot", true, false},
	} {
		s := serviceHandoff{oneShot: tc.updater}
		err := s.inspectActivity(map[string]string{"ActiveState": tc.state, "InvocationID": tc.invocation, "Type": tc.unitType})
		if (err == nil) != tc.ok || s.active {
			t.Fatalf("%+v: active=%v err=%v", tc, s.active, err)
		}
	}
}

func TestMigrationPairRetryWaitsForRootCommit(t *testing.T) {
	root := fixtureDir(t)
	dir := filepath.Join(root, "candidate")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	a := Agent{p: Paths{filepath.Join(dir, "config"), dir, filepath.Join(root, "hunt-agent")}, agentFP: newToken(), cfg: &Config{MasterFP: newToken()}}
	token := newToken()
	pair := func() map[string]string {
		rec := httptest.NewRecorder()
		a.pair(rec, httptest.NewRequest("POST", "/v1/pair", strings.NewReader(fmt.Sprintf(`{"tokenHint":%q}`, token[:8]))))
		var reply map[string]string
		if err := json.Unmarshal(rec.Body.Bytes(), &reply); err != nil {
			t.Fatal(err)
		}
		return reply
	}
	master, err := loadOrCreateIdentity(filepath.Join(root, "master"))
	if err != nil {
		t.Fatal(err)
	}
	a.cfg.MasterFP = fingerprint(master.Certificate[0])
	for _, commit := range []bool{false, true} {
		nonce := newToken()
		probe := filepath.Join(dir, probeFile)
		ack := filepath.Join(dir, ackFile)
		journal := handoffJournal(a.p)
		body, err := json.Marshal(Pairing{Token: token, Expires: time.Now().Add(time.Hour)})
		if err != nil {
			t.Fatal(err)
		}
		staged := func(path string, data []byte) handoffStep {
			return handoffStep{Kind: "file", Path: path, Body: data, Mode: 0600, UID: os.Getuid(), GID: os.Getgid()}
		}
		witness := handoffStep{Kind: "verified", Path: ack, Source: nonce, MasterFP: a.cfg.MasterFP, AgentFP: a.agentFP}
		h := handoff{Prepare: []handoffStep{
			staged(probe, []byte(nonce)), staged(ack, []byte{}), staged(filepath.Join(dir, "pairing.json"), body), witness,
		}, Retire: []handoffStep{{Kind: "remove", Path: probe}, {Kind: "remove", Path: ack}}}
		err = h.perform(journal, func(step handoffStep, undo bool) error {
			if step.Kind != "verified" || undo {
				return runStep(step, undo)
			}
			for i := 0; i < 2; i++ { // the first reply was lost
				reply := pair()
				if reply["migration"] != nonce || reply["proof"] != pairProof(token, a.agentFP, a.cfg.MasterFP) {
					t.Fatal(reply)
				}
			}
			for _, query := range []string{"", newToken(), nonce} {
				snap := &Snapshot{}
				a.migrationStatus(snap, a.p, query)
				if (snap.Migration == nonce) != (query == nonce) {
					t.Fatal("unexpected challenge")
				}
			}
			pr := loadPairing(dir)
			if !pr.Paired || pr.Token != "" || a.committedMigration(pr) != "" {
				t.Fatal("premature commit")
			}
			step.PairExpires = time.Now().Add(-time.Second)
			if commit {
				hash := sha256.Sum256([]byte("hunt-migration-v1\n" + a.agentFP + "\n" + nonce))
				sig, err := ecdsa.SignASN1(rand.Reader, master.PrivateKey.(*ecdsa.PrivateKey), hash[:])
				if err != nil {
					t.Fatal(err)
				}
				receipt, _ := json.Marshal(migrationAck{Nonce: nonce, Sig: sig, Cert: master.Certificate[0]})
				fixtureFile(t, ack, string(receipt), 0600)
				step.PairExpires = time.Now().Add(time.Hour)
			}
			return runStep(step, false)
		})
		if (err == nil) != commit {
			t.Fatalf("commit=%v err=%v", commit, err)
		}
		if got := a.committedMigration(loadPairing(dir)); (got == nonce) != commit {
			t.Fatal(got)
		}
		if err := absent(journal); err != nil {
			t.Fatal(err)
		}
	}

}

func TestMigratedScopeReinstallVerifiesUnitAndRollsBackConflict(t *testing.T) {
	for _, manager := range []string{"systemd", "openrc"} {
		for _, override := range []bool{false, true} {
			t.Run(fmt.Sprintf("%s-override-%v", manager, override), func(t *testing.T) {
				root := fixtureDir(t)
				t.Setenv("PATH", root)
				p := Paths{filepath.Join(root, "config.json"), root, filepath.Join(root, "hunt-agent")}
				unit := filepath.Join(root, "init.d", "hunt-agent")
				if err := os.Mkdir(filepath.Dir(unit), 0755); err != nil {
					t.Fatal(err)
				}
				before := svcUser{name: "hunt-agent"}
				old := serviceDefinition(manager, p, before)
				fixtureFile(t, unit, old, 0755)
				fixtureFile(t, filepath.Join(root, "identity"), "same", 0600)
				t.Setenv("UNIT", unit)
				t.Setenv("GROUPS_WANTED", "docker")
				if override {
					t.Setenv("GROUPS_WANTED", "other")
					conf := filepath.Join(root, "conf.d")
					if err := os.Mkdir(conf, 0755); err != nil {
						t.Fatal(err)
					}
					fixtureFile(t, filepath.Join(conf, "hunt-agent.local"), "custom", 0644)
				}
				fixtureFile(t, filepath.Join(root, "systemctl"), `#!/bin/sh
[ "$1" = daemon-reload ] && exit 0
echo "LoadState=loaded"
echo "FragmentPath=$UNIT"
echo "DropInPaths="
echo "NeedDaemonReload=no"
echo "ActiveState=inactive"
echo "User=hunt-agent"
echo "Group=hunt-agent"
echo "NoNewPrivileges=yes"
echo "SupplementaryGroups=$GROUPS_WANTED"
echo "AmbientCapabilities=cap_kill"
echo "CapabilityBoundingSet=cap_kill"
`, 0755)
				h := new(handoff)
				scope := Scope{Actions: true, Containers: true}
				err := h.planScopeUnit(manager, p, unit, before, scope)
				if err == nil {
					err = h.perform(filepath.Join(root, "journal"), runStep)
				}
				if (err != nil) != override {
					t.Fatal(err)
				}
				want := old
				if !override {
					want = serviceDefinition(manager, p, svcUser{name: "hunt-agent", kill: true, docker: true})
				}
				body, err := os.ReadFile(unit)
				if err != nil || string(body) != want {
					t.Fatal("wrong service definition", err)
				}
				identity, err := os.ReadFile(filepath.Join(root, "identity"))
				if err != nil || string(identity) != "same" {
					t.Fatal("identity changed")
				}
				// A custom service whose effective privileges conflict is never rewritten.
				custom := want + "# administrator settings\n"
				fixtureFile(t, unit, custom, 0755)
				t.Setenv("GROUPS_WANTED", "other")
				if err := new(handoff).planScopeUnit(manager, p, unit, before, scope); err == nil {
					t.Fatal("custom unit accepted")
				}
				body, _ = os.ReadFile(unit)
				if string(body) != custom {
					t.Fatal("custom unit changed")
				}
			})
		}
	}
}

func TestScopeRestartCommitsOnlyForThePinnedListener(t *testing.T) {
	check := func(t *testing.T, addr, fp string, match bool) {
		t.Helper()
		root := fixtureDir(t)
		t.Setenv("PATH", root)
		t.Setenv("ROOT", root)
		fixtureFile(t, filepath.Join(root, "systemctl"), `#!/bin/sh
case "$1" in
start) echo active > "$ROOT/status"; /bin/cat "$ROOT/config" >> "$ROOT/starts";;
stop) echo inactive > "$ROOT/status";;
show) /bin/cat "$ROOT/status";;
esac
`, 0755)
		fixtureFile(t, filepath.Join(root, "status"), "active", 0644)
		h := &handoff{Prepare: []handoffStep{stateStep("running", "systemd", "unit", "off", "on", "")}}
		for _, name := range []string{"config", "pairing.json"} {
			path := filepath.Join(root, name)
			fixtureFile(t, path, "original", 0600)
			if err := h.replaceInstalled(handoffStep{Kind: "file", Path: path, Body: []byte("replacement")}); err != nil {
				t.Fatal(err)
			}
		}
		// The installer writes the wildcard form to the requested config.
		h.startScopeListener("systemd", "unit", strings.TrimPrefix(addr, "127.0.0.1"), fp)
		err := h.perform(filepath.Join(root, "journal"), runStep)
		if (err == nil) != match || h.Committed != match {
			t.Fatalf("match=%v: %v", match, err)
		}
		want, starts := "replacement", "replacement"
		if !match {
			want, starts = "original", "replacementoriginal"
		}
		for name, expected := range map[string]string{"config": want, "pairing.json": want, "starts": starts, "status": "active\n"} {
			got, err := os.ReadFile(filepath.Join(root, name))
			if err != nil || string(got) != expected {
				t.Fatalf("%s: %q, %v", name, got, err)
			}
		}
	}
	t.Run("unavailable", func(t *testing.T) {
		// A successful manager start without a reachable listener must roll back.
		check(t, ":0", newToken(), false)
	})
	t.Run("listening", func(t *testing.T) {
		addr, master, agent, _ := startAgent(t, RecommendedScope())
		check(t, addr, fingerprint(master.Certificate[0]), false)
		check(t, addr, agent.agentFP, true)
	})
}

func TestScopeListenerChecksIdentityBeforeClientAuthentication(t *testing.T) {
	cert, err := loadOrCreateIdentity(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	expected := fingerprint(cert.Certificate[0])
	for _, pin := range []string{newToken(), expected} {
		left, right := net.Pipe()
		deadline := time.Now().Add(2 * time.Second)
		left.SetDeadline(deadline)
		right.SetDeadline(deadline)
		serverResult := make(chan error, 1)
		go func() {
			defer right.Close()
			serverResult <- tls.Server(right, serverTLS(cert, newToken())).Handshake()
		}()
		err := tls.Client(left, scopeListenerTLS(pin)).Handshake()
		left.Close()
		if pin == expected && err != nil || pin != expected && !errors.Is(err, errListenerIdentity) {
			t.Fatalf("pin match=%v: %v", pin == expected, err)
		}
		if <-serverResult == nil {
			t.Fatal("probe was authenticated as master")
		}
	}
}
