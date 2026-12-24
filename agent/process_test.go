package main

import (
	"fmt"
	"os/exec"
	"strings"
	"testing"
	"time"
)

func TestProcessActionsCheckTheStart(t *testing.T) {
	a := &Agent{cfg: &Config{}}
	run := func() (int, int64, chan struct{}) {
		p := exec.Command("sleep", "60")
		if err := p.Start(); err != nil {
			t.Fatal(err)
		}
		gone := make(chan struct{})
		go func() { p.Wait(); close(gone) }()
		t.Cleanup(func() { p.Process.Kill() })
		list, err := NewCollector().processes(0)
		if err != nil {
			t.Fatal(err)
		}
		for _, x := range list {
			if x.PID == p.Process.Pid && x.Start > 0 {
				return x.PID, x.Start, gone
			}
		}
		t.Fatal("the snapshot has no start for it")
		return 0, 0, nil
	}
	ends := func(gone chan struct{}) {
		t.Helper()
		select {
		case <-gone:
		case <-time.After(5 * time.Second):
			t.Fatal("still running")
		}
	}
	pid, start, gone := run()
	for _, other := range []int64{start - 100, start + 100} {
		if err := a.do("process-kill", fmt.Sprintf("%d:%d", pid, other)); err == nil || !strings.Contains(err.Error(), "that one has ended") {
			t.Fatal("signalled another process", err)
		}
	}
	for _, bad := range []string{fmt.Sprintf("%d:", pid), fmt.Sprintf("%d:0", pid), fmt.Sprintf("%d:x", pid), fmt.Sprintf("%d:1:2", pid)} {
		if a.do("process-kill", bad) == nil {
			t.Fatal("accepted", bad)
		}
	}
	select {
	case <-gone:
		t.Fatal("a refused action killed it")
	case <-time.After(100 * time.Millisecond):
	}
	if err := a.do("process-kill", fmt.Sprintf("%d:%d", pid, start)); err != nil {
		t.Fatal(err)
	}
	ends(gone)
	pid, _, gone = run()
	if err := a.do("process-stop", fmt.Sprint(pid)); err != nil { // an older Hunt
		t.Fatal(err)
	}
	ends(gone)
	if !NewCollector().read(Scope{}).PidStart {
		t.Fatal("Hunt can't tell this agent takes a start time")
	}
}
