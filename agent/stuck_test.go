package main

import (
	"fmt"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestADeadMountIsNamedAndReadOnce(t *testing.T) {
	mounts := "srv:/a /mnt/dead\\040one nfs4 rw 0 0\n/dev/sda1 / ext4 rw 0 0\nproc /proc proc rw 0 0\n/dev/sda1 /again ext4 rw 0 0\nsrv:/b /mnt/live nfs rw 0 0\n"
	var r stuckReads
	var dead atomic.Int32
	server := make(chan struct{})
	statfs := func(mount string) (uint64, uint64, error) {
		if mount == "/mnt/dead one" {
			dead.Add(1)
			<-server
		}
		return 100, 40, nil
	}
	read := func() ([]Disk, error) { return r.readDisks(mounts, 50*time.Millisecond, statfs) }
	for range 3 {
		out, err := read()
		if fmt.Sprint(out) != "[{/ ext4 100 40} {/mnt/live nfs 100 40}]" || err == nil || err.Error() != "/mnt/dead one not answering" {
			t.Fatal(out, err)
		}
	}
	if n := dead.Load(); n != 1 {
		t.Fatalf("%d calls into the dead mount", n)
	}
	close(server)
	for i := 0; r.count() > 0; i++ {
		if i > 200 {
			t.Fatal("the late read never cleared")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if out, err := read(); err != nil || len(out) != 3 {
		t.Fatal("the mount is back, but", out, err)
	}
}

func TestDeadMountsHoldFewThreads(t *testing.T) {
	var r stuckReads
	mounts := ""
	for i := range 40 {
		mounts += fmt.Sprintf("srv:/%d /mnt/%d nfs rw 0 0\n", i, i)
	}
	server := make(chan struct{})
	defer close(server)
	out, err := r.readDisks(mounts+"/dev/sda1 / ext4 rw 0 0\n", time.Millisecond, func(mount string) (uint64, uint64, error) {
		if mount != "/" {
			<-server
		}
		return 100, 40, nil
	})
	if r.count() != maxStuckMounts || len(out) != 1 || !strings.Contains(err.Error(), "/mnt/39") {
		t.Fatal(r.count(), out, err)
	}
}

func TestAPanickingReadIsAnError(t *testing.T) {
	var r stuckReads
	if _, err := within(&r, "x", time.Second, func() (int, error) { panic("odd input") }); err == nil || err.Error() != "odd input" || r.count() != 0 {
		t.Fatal(err)
	}
}

// Whatever part hangs, the snapshot still answers with the rest
func TestAStuckPartDoesNotHoldTheSnapshot(t *testing.T) {
	c := NewCollector()
	c.prevAt = time.Now()
	parts := []string{"host", "cpu", "memory", "disks", "network", "diskIO", "processes", "ports"}
	c.parts.busy = map[string]bool{"services": true}
	for _, p := range parts {
		c.parts.busy[p] = true
	}
	done := make(chan *Snapshot, 1)
	go func() { done <- c.Snapshot(Scope{System: true, Processes: true, Ports: true}) }()
	select {
	case s := <-done:
		for _, p := range parts {
			if !strings.Contains(strings.Join(s.Errors, "\n"), p+": not answering") {
				t.Errorf("%s isn't reported: %v", p, s.Errors)
			}
		}
	case <-time.After(5 * time.Second):
		t.Fatal("no snapshot")
	}
}
