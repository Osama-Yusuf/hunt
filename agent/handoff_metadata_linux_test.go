package main

import (
	"bytes"
	"encoding/binary"
	"os"
	"path/filepath"
	"testing"

	"golang.org/x/sys/unix"
)

func TestHandoffPreservesNamedLinuxACL(t *testing.T) {
	dir := fixtureDir(t)
	src, dst := filepath.Join(dir, "agent.log"), filepath.Join(dir, "replacement.log")
	fixtureFile(t, src, "log", 0600)
	// Linux POSIX ACL xattr version 2, with a named read-only user.
	var acl bytes.Buffer
	binary.Write(&acl, binary.LittleEndian, uint32(2))
	for _, entry := range []struct {
		Tag, Perm uint16
		ID        uint32
	}{{1, 6, ^uint32(0)}, {2, 4, 65534}, {4, 0, ^uint32(0)}, {16, 4, ^uint32(0)}, {32, 0, ^uint32(0)}} {
		binary.Write(&acl, binary.LittleEndian, entry)
	}
	const name = "system.posix_acl_access"
	if err := unix.Setxattr(src, name, acl.Bytes(), 0); err != nil {
		t.Fatal(err)
	}
	h := new(handoff)
	if err := h.file(src, dst, nil, os.Getuid(), os.Getgid(), true); err != nil {
		t.Fatal(err)
	}
	if err := h.perform(filepath.Join(dir, "journal"), runStep); err != nil {
		t.Fatal(err)
	}
	got := make([]byte, acl.Len())
	n, err := unix.Getxattr(dst, name, got)
	if err != nil || !bytes.Equal(got[:n], acl.Bytes()) {
		t.Fatal("named ACL lost during handoff", err)
	}
}
