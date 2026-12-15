package main

import (
	"bytes"
	"fmt"
	"maps"
	"os"
	"syscall"

	"golang.org/x/sys/unix"
)

const accessMode = os.ModePerm | os.ModeSetuid | os.ModeSetgid | os.ModeSticky

// Linux exposes POSIX access/default ACLs as extended attributes. Darwin
// exposes its ordered ACL separately. Inspect the open inodes on both systems.
type accessMetadata struct {
	attrs map[string][]byte
	acl   []byte
}

func readAccess(f *os.File) (accessMetadata, error) {
	fd := int(f.Fd())
	var m accessMetadata
	read := func(get func([]byte) (int, error)) ([]byte, error) {
		n, err := get(nil)
		if err != nil {
			return nil, err
		}
		if n > 16<<20 {
			return nil, fmt.Errorf("extended metadata too large to migrate on %s", f.Name())
		}
		b := make([]byte, n)
		size, err := get(b)
		if err != nil || size != n {
			return nil, fmt.Errorf("extended metadata changed or unreadable on %s (%v)", f.Name(), err)
		}
		return b, nil
	}
	names, err := read(func(b []byte) (int, error) { return unix.Flistxattr(fd, b) })
	if err != nil {
		return m, err
	}
	m.attrs = make(map[string][]byte)
	for _, name := range bytes.Split(names, []byte{0}) {
		if len(name) == 0 {
			continue
		}
		key := string(name)
		m.attrs[key], err = read(func(b []byte) (int, error) { return unix.Fgetxattr(fd, key, b) })
		if err != nil {
			return m, err
		}
	}
	m.acl, err = platformACL(fd)
	return m, err
}

// Keep an inherited or protected attribute only when its value matches.
// Refuse the handoff if either inode has access controls we cannot reproduce.
func transferAccess(src, dst *os.File, copyAttrs bool) error {
	want, err := readAccess(src)
	if err != nil {
		return fmt.Errorf("read access metadata on %s: %w", src.Name(), err)
	}
	got, err := readAccess(dst)
	if err != nil {
		return fmt.Errorf("read access metadata on %s: %w", dst.Name(), err)
	}
	if copyAttrs {
		for name, value := range want.attrs {
			if v, ok := got.attrs[name]; ok && bytes.Equal(v, value) {
				continue
			}
			if err := unix.Fsetxattr(int(dst.Fd()), name, value, 0); err != nil {
				return fmt.Errorf("copy %q from %s: %w", name, src.Name(), err)
			}
		}
		got, err = readAccess(dst)
		if err != nil {
			return err
		}
	}
	source, err := src.Stat()
	if err != nil {
		return err
	}
	dest, err := dst.Stat()
	if err != nil {
		return err
	}
	if source.Mode()&accessMode != dest.Mode()&accessMode || !bytes.Equal(want.acl, got.acl) || !maps.EqualFunc(want.attrs, got.attrs, bytes.Equal) {
		return fmt.Errorf("access metadata differs between %s and %s", src.Name(), dst.Name())
	}
	return nil
}

func checkAccessPaths(src, dst string, copyAttrs bool) error {
	open := func(path string) (*os.File, error) {
		return os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	}
	source, err := open(src)
	if err != nil {
		return err
	}
	defer source.Close()
	dest, err := open(dst)
	if err != nil {
		return err
	}
	defer dest.Close()
	return transferAccess(source, dest, copyAttrs)
}
