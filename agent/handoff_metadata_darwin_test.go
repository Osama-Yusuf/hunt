package main

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"
)

func TestHandoffKeepsOriginalDarwinACL(t *testing.T) {
	dir := fixtureDir(t)
	src, dst := filepath.Join(dir, "agent.log"), filepath.Join(dir, "replacement.log")
	fixtureFile(t, src, "log", 0600)
	if out, err := exec.Command("/bin/chmod", "+a", "everyone allow read", src).CombinedOutput(); err != nil {
		t.Fatal(string(out), err)
	}
	h := new(handoff)
	if err := h.file(src, dst, nil, os.Getuid(), os.Getgid(), true); err != nil {
		t.Fatal(err)
	}
	if err := h.perform(filepath.Join(dir, "journal"), runStep); err == nil {
		t.Fatal("retired an original with an unmatched ACL")
	}
	if _, err := os.Stat(src); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(dst); !os.IsNotExist(err) {
		t.Fatal("unverified destination remains", err)
	}
}
