package main

import (
	"bytes"
	"fmt"
	"os"
	"os/user"
	"path/filepath"
	"runtime"
	"strconv"
	"sync"
	"syscall"
	"time"
)

const updateUnit = "/etc/systemd/system/hunt-agent-update"
const updatePlist = "/Library/LaunchDaemons/dev.hunt.agent-update.plist"
const updateJob = "system/dev.hunt.agent-update"
const reloadJob = "dev.hunt.agent-update-reload"

func updaterFiles(manager string, p Paths) map[string]string {
	request := filepath.Join(p.State, "update-request")
	switch manager {
	case "systemd":
		return map[string]string{
			updateUnit + ".service": fmt.Sprintf(`[Unit]
Description=Update Hunt agent
StartLimitIntervalSec=1h
StartLimitBurst=12

[Service]
Type=oneshot
ExecStart=%s update
`, p.Bin),
			updateUnit + ".path": fmt.Sprintf(`[Path]
PathModified=%s

[Install]
WantedBy=paths.target
`, request),
			updateUnit + ".timer": `[Timer]
OnCalendar=daily
RandomizedDelaySec=6h
Persistent=true

[Install]
WantedBy=timers.target
`,
		}
	case "launchd":
		return map[string]string{updatePlist: fmt.Sprintf(`<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>dev.hunt.agent-update</string>
<key>ProgramArguments</key><array><string>%s</string><string>update</string></array>
<key>WatchPaths</key><array><string>%s</string></array>
<key>StartCalendarInterval</key><dict><key>Hour</key><integer>3</integer><key>Minute</key><integer>0</integer></dict>
<key>ThrottleInterval</key><integer>60</integer>
</dict></plist>
`, p.Bin, request)}
	}
	return nil
}

func (p Paths) updaterUnit(manager string) string {
	switch manager {
	case "systemd":
		return filepath.Join(filepath.Dir(p.unitPath(manager)), p.serviceName()+"-update.service")
	case "launchd":
		return filepath.Join(filepath.Dir(p.unitPath(manager)), p.launchLabel()+"-update.plist")
	}
	return ""
}

func updaterInstalled(p Paths) bool {
	path := p.updaterUnit(initSystem())
	if path == "" || agentEnv("AGENT_HOME") != "" {
		return false
	}
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

// A root job must never execute a binary that the agent user can replace.
func checkUpdaterBinary(bin string) error {
	for path := bin; ; path = filepath.Dir(path) {
		st, err := os.Lstat(path)
		if err != nil {
			return err
		}
		sys := st.Sys().(*syscall.Stat_t)
		if sys.Uid != 0 || st.Mode().Perm()&002 != 0 || st.Mode().Perm()&020 != 0 && !rootGroup(sys.Gid) || st.Mode()&os.ModeSymlink != 0 {
			return fmt.Errorf("updater needs a root-owned binary and directories writable only by root: %s", path)
		}
		if path == "/" {
			return nil
		}
	}
}

// Debian's /usr/local is group-writable by staff, which Debian treats as root-equivalent.
// On macOS staff holds every user, the agent's included.
func rootGroup(gid uint32) bool {
	if gid == 0 {
		return true
	}
	g, err := user.LookupGroupId(strconv.Itoa(int(gid)))
	return runtime.GOOS == "linux" && err == nil && g.Name == "staff"
}

const preservedService = ".hunt-migrated-service"

func installUpdater(explicit bool) error {
	if agentEnv("AGENT_HOME") != "" {
		return nil
	}
	if err := needRoot(); err != nil {
		return err
	}
	manager := initSystem()
	if manager != "systemd" && manager != "launchd" {
		return nil
	}
	p := defaultPaths()
	managed, err := managedInstall(p)
	if err != nil || !managed {
		return err
	}
	preserved, err := present(filepath.Join(filepath.Dir(p.Config), preservedService))
	if err != nil {
		return err
	}
	if preserved {
		if !explicit {
			return nil
		}
		for path := range updaterFiles(manager, p) {
			if exists, err := present(path); exists || err != nil {
				return err
			}
		}
	}
	if err := checkUpdaterBinary(defaultPaths().Bin); err != nil {
		fmt.Fprintf(os.Stderr, "Skipping automatic updates: %v\n", err)
		return nil
	}
	changed := false
	for path, body := range updaterFiles(manager, defaultPaths()) {
		old, _ := os.ReadFile(path)
		if bytes.Equal(old, []byte(body)) {
			continue
		}
		if err := os.WriteFile(path, []byte(body), 0644); err != nil {
			return err
		}
		changed = true
	}
	switch manager {
	case "systemd":
		if changed {
			if err := sh("systemctl", "daemon-reload"); err != nil {
				return err
			}
		}
		return sh("systemctl", "enable", "--now", "--no-block", "hunt-agent-update.path", "hunt-agent-update.timer")
	case "launchd":
		if sh("launchctl", "print", updateJob) != nil {
			return sh("launchctl", "bootstrap", "system", updatePlist)
		}
		if changed {
			// Reload from a separate job: bootout can terminate the updater doing this install.
			// submit keeps its job alive, so the job removes itself when done.
			_ = sh("launchctl", "remove", reloadJob)
			return sh("launchctl", "submit", "-l", reloadJob, "--", "/bin/sh", "-c", "/bin/launchctl bootout "+updateJob+"; /bin/launchctl bootstrap system "+updatePlist+"; /bin/launchctl remove "+reloadJob)
		}
	}
	return nil
}

var updateRequestMu sync.Mutex

func requestUpdate(state string, installed bool) error {
	if !installed {
		return fmt.Errorf("no updater installed")
	}
	updateRequestMu.Lock()
	defer updateRequestMu.Unlock()
	path := filepath.Join(state, "update-request")
	now := time.Now()
	info, err := os.Lstat(path)
	if err == nil && info.Mode().IsRegular() && now.Sub(info.ModTime()) < 5*time.Minute {
		return fmt.Errorf("wait 5 minutes between update requests")
	}
	if err != nil && !os.IsNotExist(err) {
		return err
	}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_TRUNC|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0600)
	if err != nil {
		return err
	}
	_, err = fmt.Fprint(f, now.Unix())
	closeErr := f.Close()
	if err != nil {
		return err
	}
	return closeErr
}
