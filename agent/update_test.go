package main

import (
	"errors"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestAFailedRestartPutsTheOldAgentBack(t *testing.T) {
	p := Paths{Bin: filepath.Join(t.TempDir(), "hunt-agent")}
	content := func(path string) string { b, _ := os.ReadFile(path); return string(b) }
	var ran []string
	broken := func(p Paths) error {
		ran = append(ran, content(p.Bin))
		if content(p.Bin) == "new" {
			return errors.New("it started and then stopped")
		}
		return nil
	}
	fixtureFile(t, p.Bin, "current", 0755)
	if err := resumeUpdate(p, broken); err != nil || ran != nil {
		t.Fatal("restarted with no update waiting", err)
	}
	fixtureFile(t, p.oldBin(), "old", 0755)
	fixtureFile(t, p.Bin, "new", 0755)
	if err := resumeUpdate(p, broken); err == nil || !strings.Contains(err.Error(), "previous one is back") {
		t.Fatal(err)
	}
	if found, _ := present(p.oldBin()); found || content(p.Bin) != "old" || strings.Join(ran, " ") != "new old" {
		t.Fatal(found, content(p.Bin), ran)
	}
	// interrupted between the swap and the restart: the next run still restarts
	fixtureFile(t, p.oldBin(), "old", 0755)
	fixtureFile(t, p.Bin, "good", 0755)
	ran = nil
	if err := resumeUpdate(p, broken); err != nil {
		t.Fatal(err)
	}
	if found, _ := present(p.oldBin()); found || content(p.Bin) != "good" || strings.Join(ran, " ") != "good" {
		t.Fatal(found, content(p.Bin), ran)
	}
}

func TestAnAgentThatNeverAnswersHasNotStarted(t *testing.T) {
	p := Paths{Config: filepath.Join(t.TempDir(), "config.json")}
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	_, port, _ := net.SplitHostPort(l.Addr().String())
	if err := writeJSON(p.Config, Config{MasterFP: strings.Repeat("a", 64), Listen: ":" + port}, 0600); err != nil {
		t.Fatal(err)
	}
	if err := answers(p); err != nil {
		t.Fatal(err)
	}
	for listen, want := range map[string]bool{"127.0.0.1:" + port: true, "0.0.0.0:" + port: true, "[::]:" + port: true, "nonsense": false} {
		if listening(&Config{Listen: listen}) != want {
			t.Fatal(listen)
		}
	}
	l.Close()
	if err := answers(p); err == nil || !strings.Contains(err.Error(), "nothing answers on port "+port) {
		t.Fatal(err)
	}
}

func TestAnAgentStartedAgainIsAnotherProcess(t *testing.T) {
	if _, err := os.Stat("/proc/self/exe"); err != nil {
		t.Skip("needs /proc")
	}
	bin := filepath.Join(t.TempDir(), "hunt-agent")
	if err := copyProgram("/bin/sh", bin); err != nil {
		t.Fatal(err)
	}
	fixtureFile(t, filepath.Join(filepath.Dir(bin), "run"), "read wait", 0644) // what "sh run" runs
	start := func() *exec.Cmd {
		cmd := exec.Command(bin, "run")
		cmd.Dir = filepath.Dir(bin)
		if _, err := cmd.StdinPipe(); err != nil {
			t.Fatal(err)
		}
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		time.Sleep(200 * time.Millisecond)
		return cmd
	}
	a := start()
	first := agentPids(bin)
	if first != strconv.Itoa(a.Process.Pid) {
		t.Fatal(first)
	}
	a.Process.Kill()
	a.Wait()
	if agentPids(bin) != "" {
		t.Fatal("it's gone")
	}
	b := start()
	defer func() { b.Process.Kill(); b.Wait() }()
	if now := agentPids(bin); now == "" || now == first {
		t.Fatal(now)
	}
}
