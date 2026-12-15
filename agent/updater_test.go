package main

import (
	"errors"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestUpdateRequest(t *testing.T) {
	if err := (&Agent{}).do("agent-update", "extra"); err == nil || !strings.Contains(err.Error(), "empty target") {
		t.Fatal("accepted nonempty target", err)
	}
	dir := t.TempDir()
	path := filepath.Join(dir, "update-request")
	if requestUpdate(dir, false) == nil {
		t.Fatal("accepted without updater")
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatal("unexpected trigger")
	}
	if err := requestUpdate(dir, true); err != nil {
		t.Fatal(err)
	}
	body, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	stamp, err := strconv.ParseInt(string(body), 10, 64)
	if err != nil || time.Since(time.Unix(stamp, 0)) > 2*time.Second {
		t.Fatal("invalid timestamp")
	}
	info, err := os.Stat(path)
	if err != nil || info.Mode().Perm() != 0600 {
		t.Fatal("invalid mode")
	}
	if requestUpdate(dir, true) == nil {
		t.Fatal("accepted repeat")
	}
	old := time.Now().Add(-6 * time.Minute)
	if err := os.Chtimes(path, old, old); err != nil {
		t.Fatal(err)
	}
	if err := requestUpdate(dir, true); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(dir, "other"), path); err != nil {
		t.Fatal(err)
	}
	if err := requestUpdate(dir, true); !errors.Is(err, syscall.ELOOP) {
		t.Fatalf("symlink: %v", err)
	}
}

func TestUpdaterFiles(t *testing.T) {
	p := Paths{State: "/state", Bin: "/bin/hunt-agent"}
	files := updaterFiles("systemd", p)
	unit := files[updateUnit+".service"]
	for _, line := range []string{"ExecStart=/bin/hunt-agent update", "Type=oneshot", "StartLimitIntervalSec=1h", "StartLimitBurst=12"} {
		if !strings.Contains(unit, "\n"+line+"\n") {
			t.Error(line)
		}
	}
	if strings.Count(unit, "ExecStart=") != 1 {
		t.Error("extra command")
	}
	if !strings.Contains(files[updateUnit+".path"], "\nPathModified=/state/update-request\n") {
		t.Error("path")
	}
	for _, line := range []string{"OnCalendar=daily", "RandomizedDelaySec=6h", "Persistent=true"} {
		if !strings.Contains(files[updateUnit+".timer"], "\n"+line+"\n") {
			t.Error(line)
		}
	}
	plist := updaterFiles("launchd", p)[updatePlist]
	for _, setting := range []string{"<string>/bin/hunt-agent</string><string>update</string></array>", "<key>WatchPaths</key><array><string>/state/update-request</string>", "<key>StartCalendarInterval</key>"} {
		if !strings.Contains(plist, setting) {
			t.Error(setting)
		}
	}
	if len(updaterFiles("openrc", p))+len(updaterFiles("none", p)) != 0 {
		t.Error("unsupported manager")
	}
}

func TestUpdaterBelongsToSelectedInstallation(t *testing.T) {
	for _, c := range []struct {
		p                Paths
		systemd, launchd string
	}{
		{defaultPaths(), updateUnit + ".service", updatePlist},
		{legacyPaths(), "/etc/systemd/system/devdock-agent-update.service", "/Library/LaunchDaemons/dev.devdock.agent-update.plist"},
	} {
		if c.p.updaterUnit("systemd") != c.systemd || c.p.updaterUnit("launchd") != c.launchd || c.p.updaterUnit("openrc") != "" {
			t.Fatalf("wrong updater for %s", c.p.Config)
		}
	}
}
