package main

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"

	"golang.org/x/sys/unix"
)

func TestHandoffVerifiesAccessMetadataBeforeRetiring(t *testing.T) {
	dir := fixtureDir(t)
	src, dst := filepath.Join(dir, "agent.log"), filepath.Join(dir, "replacement.log")
	fixtureFile(t, src, "log", 0640)
	name, value := "user.hunt-test", []byte{1, 0, 2}
	if err := unix.Setxattr(src, name, value, 0); err != nil {
		t.Fatal(err)
	}
	h := new(handoff)
	if err := h.file(src, dst, nil, os.Getuid(), os.Getgid(), true); err != nil {
		t.Fatal(err)
	}
	if err := h.quarantineOriginals(Paths{}); err != nil {
		t.Fatal(err)
	}
	journal := filepath.Join(dir, "journal")
	if err := h.perform(journal, func(s handoffStep, undo bool) error {
		if !undo && s.Kind == "check-access" {
			if err := unix.Setxattr(src, name, []byte("changed"), 0); err != nil {
				t.Fatal(err)
			}
		}
		return runStep(s, undo)
	}); err == nil {
		t.Fatal("retired a file whose access metadata changed")
	}
	if _, err := os.Stat(src); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(dst); !os.IsNotExist(err) {
		t.Fatal("replacement survived rollback", err)
	}
	if err := unix.Setxattr(src, name, value, 0); err != nil {
		t.Fatal(err)
	}
	if err := h.perform(journal, runStep); err != nil {
		t.Fatal(err)
	}
	got := make([]byte, len(value))
	n, err := unix.Getxattr(dst, name, got)
	if err != nil || !bytes.Equal(got[:n], value) {
		t.Fatal("lost extended attribute", err)
	}
	if _, err := os.Stat(src); !os.IsNotExist(err) {
		t.Fatal("verified original remains", err)
	}
}
