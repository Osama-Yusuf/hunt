package main

import (
	"bytes"
	"os"
	"path/filepath"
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
