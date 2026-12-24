package main

import (
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"
)

// A read in the kernel can't be interrupted: statfs on a mount whose server is gone may never
// return. stuckReads lets the caller move on, and keeps the late read as the only one for its key.
type stuckReads struct {
	mu   sync.Mutex
	busy map[string]bool
}

const (
	mountWait = 500 * time.Millisecond
	partWait  = 10 * time.Second // each part's own limits are shorter, so this one means it hangs
	// each late read holds a thread, and the service may have 64
	maxStuckMounts = 16
)

var errStuck = errors.New("not answering")

func within[T any](r *stuckReads, key string, wait time.Duration, read func() (T, error)) (T, error) {
	var none T
	r.mu.Lock()
	if r.busy[key] {
		r.mu.Unlock()
		return none, errStuck
	}
	if r.busy == nil {
		r.busy = map[string]bool{}
	}
	r.busy[key] = true
	r.mu.Unlock()
	type answer struct {
		v   T
		err error
	}
	done := make(chan answer, 1)
	go func() {
		var a answer
		defer func() {
			if p := recover(); p != nil { // here it would take the agent down, not just one request
				a.err = fmt.Errorf("%v", p)
			}
			r.mu.Lock()
			delete(r.busy, key)
			r.mu.Unlock()
			done <- a
		}()
		a.v, a.err = read()
	}()
	select {
	case a := <-done:
		return a.v, a.err
	case <-time.After(wait):
		return none, errStuck
	}
}

func (r *stuckReads) count() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return len(r.busy)
}

var realFS = map[string]bool{"ext2": true, "ext3": true, "ext4": true, "xfs": true, "btrfs": true, "zfs": true, "f2fs": true,
	"vfat": true, "exfat": true, "ntfs": true, "ntfs3": true, "fuseblk": true, "bcachefs": true, "nfs": true, "nfs4": true, "cifs": true}
var networkFS = map[string]bool{"nfs": true, "nfs4": true, "cifs": true}

// readDisks lists the real filesystems in /proc/mounts, one per device. One that doesn't answer is
// left out and named in the error.
func (r *stuckReads) readDisks(mounts string, wait time.Duration, statfs func(mount string) (total, used uint64, err error)) ([]Disk, error) {
	var out []Disk
	var stuck []string
	seen := map[string]bool{}
	for _, line := range strings.Split(mounts, "\n") {
		p := strings.Fields(line)
		if len(p) < 3 || !realFS[p[2]] || seen[p[0]] {
			continue
		}
		d := Disk{Mount: mountPath(p[1]), FS: p[2]}
		var err error
		if networkFS[d.FS] && r.count() >= maxStuckMounts {
			err = errStuck
		} else {
			var size [2]uint64
			size, err = within(r, d.Mount, wait, func() (size [2]uint64, err error) {
				size[0], size[1], err = statfs(d.Mount)
				return
			})
			d.Total, d.Used = size[0], size[1]
		}
		if err == errStuck {
			stuck = append(stuck, d.Mount)
			seen[p[0]] = true // the same server on another path
		}
		if err != nil || d.Total == 0 {
			continue
		}
		seen[p[0]] = true
		out = append(out, d)
	}
	if stuck != nil {
		return out, fmt.Errorf("%s %w", strings.Join(stuck, ", "), errStuck)
	}
	return out, nil
}
