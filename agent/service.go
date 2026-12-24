package main

// Running as a service: systemd (most distros), OpenRC (Alpine), launchd (macOS).
// Linux gets its own unprivileged user and a locked-down unit; the service manager restarts
// the agent if it ever dies, which is the first layer of self-healing.

import (
	"encoding/pem"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"time"
)

type svcUser struct {
	name     string
	uid, gid int
	docker   bool
	kill     bool // actions: may signal other users' processes (CAP_KILL, nothing more)
}

func serviceUser(s Scope) svcUser {
	u := svcUser{name: "hunt-agent", docker: s.Containers && hasDockerGroup(), kill: s.Actions}
	if isDarwin() {
		// a Mac's Docker socket lives in the user's home: run as the admin who installed it
		u.name = os.Getenv("SUDO_USER")
		if u.name == "" || u.name == "root" {
			u.name = "nobody"
		}
	}
	if x, err := user.Lookup(u.name); err == nil {
		u.uid, _ = strconv.Atoi(x.Uid)
		u.gid, _ = strconv.Atoi(x.Gid)
	}
	return u
}

var lookupGroup = user.LookupGroup

// systemd won't start a unit that names a missing group, and Podman hosts have none
func hasDockerGroup() bool { _, err := lookupGroup("docker"); return err == nil }

func (p Paths) serviceName() string {
	if filepath.Base(p.Bin) == oldAgent {
		return oldAgent
	}
	return "hunt-agent"
}

func (p Paths) launchLabel() string {
	if p.serviceName() == oldAgent {
		return oldLaunchLabel
	}
	return "dev.hunt.agent"
}

func (p Paths) unitPath(manager string) string {
	if p.serviceName() == oldAgent {
		return oldUnit(manager)
	}
	switch manager {
	case "systemd":
		return systemdUnit
	case "openrc":
		return openrcScript
	case "launchd":
		return launchdPlist
	}
	return ""
}

// Repairs use the daemon's account, including the UserName set at install
// time on macOS, where today's sudo user may be a different administrator.
func installedUser(p Paths, s Scope) (svcUser, error) {
	manager := initSystem()
	return resolveInstalledUser(p, s, manager, p.unitPath(manager), user.Lookup)
}

func resolveInstalledUser(p Paths, s Scope, manager, unit string, lookup func(string) (*user.User, error)) (svcUser, error) {
	u := svcUser{name: p.serviceName(), docker: s.Containers && hasDockerGroup(), kill: s.Actions}
	if manager == "launchd" {
		out, err := exec.Command("/usr/bin/plutil", "-extract", "UserName", "raw", "-o", "-", unit).Output()
		if err != nil {
			return u, fmt.Errorf("cannot read installed service user: %w", err)
		}
		u.name = strings.TrimSpace(string(out))
	}
	account, err := lookup(u.name)
	if err != nil {
		return u, err
	}
	if u.uid, err = strconv.Atoi(account.Uid); err != nil {
		return u, err
	}
	u.gid, err = strconv.Atoi(account.Gid)
	return u, err
}

func sh(name string, args ...string) error {
	out, err := exec.Command(name, args...).CombinedOutput()
	if err != nil {
		return fmt.Errorf("%s %s: %v %s", name, strings.Join(args, " "), err, strings.TrimSpace(string(out)))
	}
	return nil
}

func has(bin string) bool { _, err := exec.LookPath(bin); return err == nil }

func ensureUser(u svcUser, s Scope) error {
	if isDarwin() {
		return nil
	}
	if _, err := user.Lookup(u.name); err != nil {
		var err error
		if has("useradd") {
			err = sh("useradd", "--system", "--no-create-home", "--home-dir", "/nonexistent", "--shell", "/usr/sbin/nologin", "--user-group", u.name)
		} else { // Alpine / BusyBox
			_ = sh("addgroup", "-S", u.name)
			err = sh("adduser", "-S", "-D", "-H", "-h", "/nonexistent", "-s", "/sbin/nologin", "-G", u.name, u.name)
		}
		if err != nil {
			return err
		}
	}
	g, err := lookupGroup("docker")
	if err != nil {
		return nil
	}
	member := false
	if !s.Containers {
		account, err := user.Lookup(u.name)
		if err != nil {
			return err
		}
		groups, err := account.GroupIds()
		if err != nil {
			return err
		}
		member = slices.Contains(groups, g.Gid)
	}
	return dockerAccess(u.name, s.Containers, member)
}

// The docker group is as good as root, so turning Containers off must take the agent's own account
// out of it again.
func dockerAccess(name string, share, member bool) error {
	switch {
	case share && has("usermod"):
		_ = sh("usermod", "-aG", "docker", name)
	case share:
		_ = sh("addgroup", name, "docker")
	case member && has("gpasswd"):
		return sh("gpasswd", "-d", name, "docker")
	case member:
		return sh("delgroup", name, "docker")
	}
	return nil
}

func chown(p string, uid, gid int) { _ = os.Lchown(p, uid, gid) }

func chownR(dir string, uid, gid int) {
	// Lchown: the agent user owns this folder and could plant a link to /etc/sudoers;
	// root following it would hand that file over
	_ = filepath.Walk(dir, func(p string, _ os.FileInfo, err error) error {
		if err == nil {
			_ = os.Lchown(p, uid, gid)
		}
		return nil
	})
}

const systemdUnit = "/etc/systemd/system/hunt-agent.service"
const openrcScript = "/etc/init.d/hunt-agent"
const launchdPlist = "/Library/LaunchDaemons/dev.hunt.agent.plist"

func initSystem() string {
	switch {
	case isDarwin():
		return "launchd"
	case has("systemctl") && dirExists("/run/systemd/system"):
		return "systemd"
	case has("rc-service"):
		return "openrc"
	}
	return "none"
}

func dirExists(p string) bool { st, err := os.Stat(p); return err == nil && st.IsDir() }

// installService starts the agent and only reports success once it has stayed up
func installService(p Paths, u svcUser, reinstall bool) error {
	manager := initSystem()
	if err := startService(p, u, manager, p.unitPath(manager), reinstall); err != nil {
		return err
	}
	return staysUp(p)
}

func staysUp(p Paths) error {
	if err := answers(p); err != nil {
		return err
	}
	was := agentPids(p.Bin)
	for i := 0; i < 6; i++ {
		time.Sleep(500 * time.Millisecond)
		if !serviceRunning(p) || agentPids(p.Bin) != was {
			return fmt.Errorf("it started and then stopped: run `hunt-agent doctor` to see why")
		}
	}
	return nil
}

// agentPids names the processes running this agent. OpenRC calls it started while it crashes over and over,
// so only the same process still being there says it stayed up. Linux only: empty on a Mac, where launchd knows
func agentPids(bin string) string {
	if real, err := filepath.EvalSymlinks(bin); err == nil {
		bin = real
	}
	found := []string{}
	exes, _ := filepath.Glob("/proc/[0-9]*/exe")
	for _, exe := range exes {
		cmd, _ := os.ReadFile(filepath.Join(filepath.Dir(exe), "cmdline"))
		args := strings.Split(string(cmd), "\x00")
		if to, err := os.Readlink(exe); err == nil && to == bin && len(args) > 1 && args[1] == "run" {
			found = append(found, filepath.Base(filepath.Dir(exe)))
		}
	}
	return strings.Join(found, " ")
}

func answers(p Paths) error {
	cfg, err := loadConfig(p.Config)
	if err != nil {
		return err
	}
	if !listening(cfg) {
		return fmt.Errorf("it started but nothing answers on port %s: run `hunt-agent doctor` to see why", strings.TrimPrefix(cfg.Listen, ":"))
	}
	return nil
}

const openrcLog = "/var/log/hunt-agent.log"

func serviceDefinition(manager string, p Paths, u svcUser) string {
	switch manager {
	case "systemd":
		groups, caps := "", ""
		if u.kill {
			caps = "CAP_KILL"
		}
		if u.docker {
			groups = "SupplementaryGroups=docker\n"
		}
		return fmt.Sprintf(`[Unit]
Description=Hunt agent
Documentation=https://github.com/Osama-Yusuf/hunt
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=%s run
User=%s
Group=%s
%sRestart=always
RestartSec=2
UMask=0077
# no privileges, no capabilities, almost no filesystem
NoNewPrivileges=yes
CapabilityBoundingSet=%s
AmbientCapabilities=%s
ProtectSystem=strict
ReadWritePaths=%s
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RemoveIPC=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
# a monitor must never become the problem
MemoryMax=64M
CPUQuota=25%%
TasksMax=64

[Install]
WantedBy=multi-user.target
`, p.Bin, u.name, u.name, groups, caps, caps, p.State)
	case "openrc":
		return fmt.Sprintf(`#!/sbin/openrc-run
name="hunt-agent"
description="Hunt agent"
command="%s"
command_args="run"
command_user="%s:%s"
supervisor="supervise-daemon"
%srespawn_delay=2
output_log="%s"
error_log="%s"

depend() {
	need net
}
`, p.Bin, u.name, u.name, map[bool]string{true: "capabilities=\"^cap_kill\"\n"}[u.kill], openrcLog, openrcLog)
	case "launchd":
		return fmt.Sprintf(`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>dev.hunt.agent</string>
  <key>ProgramArguments</key><array><string>%s</string><string>run</string></array>
  <key>UserName</key><string>%s</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>5</integer>
  <key>ProcessType</key><string>Background</string>
  <key>LowPriorityIO</key><true/>
  <key>StandardErrorPath</key><string>/Library/Logs/hunt-agent.log</string>
</dict></plist>
`, p.Bin, u.name)
	}
	return ""
}

func startService(p Paths, u svcUser, manager, unit string, reinstall bool) error {
	body := []byte(serviceDefinition(manager, p, u))
	switch manager {
	case "systemd":
		if err := os.WriteFile(unit, body, 0o644); err != nil {
			return err
		}
		if err := sh("systemctl", "daemon-reload"); err != nil {
			return err
		}
		if !reinstall {
			if err := sh("systemctl", "enable", "hunt-agent"); err != nil {
				return err
			}
		}
		return sh("systemctl", "restart", "hunt-agent")
	case "openrc":
		log := openrcLog
		f, err := os.OpenFile(log, os.O_CREATE|os.O_WRONLY, 0o640)
		if err == nil {
			f.Close()
			chown(log, u.uid, u.gid)
		}
		if err := os.WriteFile(unit, body, 0o755); err != nil {
			return err
		}
		if !reinstall {
			_ = sh("rc-update", "add", "hunt-agent", "default")
		}
		return sh("rc-service", "hunt-agent", "restart")
	case "launchd":
		_ = sh("launchctl", "bootout", "system/dev.hunt.agent")
		if reinstall {
			unit = stagedUnit(manager, unit, p)
		}
		if err := os.WriteFile(unit, body, 0o644); err != nil {
			return err
		}
		return sh("launchctl", "bootstrap", "system", unit)
	}
	return fmt.Errorf("no systemd, OpenRC or launchd here: run `hunt-agent run` under your own supervisor")
}

func restartService(p Paths) error {
	switch initSystem() {
	case "systemd":
		return sh("systemctl", "restart", p.serviceName())
	case "openrc":
		return sh("rc-service", p.serviceName(), "restart")
	case "launchd":
		return sh("launchctl", "kickstart", "-k", "system/"+p.launchLabel())
	}
	return fmt.Errorf("no service manager")
}

func serviceRunning(p Paths) bool {
	switch initSystem() {
	case "systemd":
		return exec.Command("systemctl", "is-active", "--quiet", p.serviceName()).Run() == nil
	case "openrc":
		return exec.Command("rc-service", p.serviceName(), "status").Run() == nil
	case "launchd":
		out, _ := exec.Command("launchctl", "print", "system/"+p.launchLabel()).Output()
		return strings.Contains(string(out), "state = running")
	}
	return false
}

func uninstall() error {
	if err := needRoot(); err != nil {
		return err
	}
	p := paths()
	system := agentEnv("AGENT_HOME") == ""
	manager := initSystem()
	if system {
		return uninstallSystem(p, manager, p.unitPath(manager))
	}
	return removeInstall(p, false, false)
}

func uninstallSystem(p Paths, manager, unit string) error {
	found, err := present(unit)
	if err != nil {
		return err
	}
	if !found {
		managed, err := managedInstall(p)
		if err != nil {
			return err
		}
		if managed {
			return fmt.Errorf("cannot verify the installed unit with %s", manager)
		}
		return removeInstall(p, true, false)
	}
	if err := deactivateService(manager, p, unit); err != nil {
		return err
	}
	if err := removeInstall(p, true, true); err != nil {
		return err
	}
	if err := removeUnit(unit); err != nil {
		return err
	}
	if manager == "systemd" {
		if err := sh("systemctl", "daemon-reload"); err != nil {
			return err
		}
	}
	return nil
}

func removeInstall(p Paths, system, managed bool) error {
	if err := os.RemoveAll(p.State); err != nil {
		return err
	}
	if system {
		if managed && !isDarwin() {
			if _, err := user.Lookup(p.serviceName()); err == nil {
				if has("userdel") {
					err = sh("userdel", p.serviceName())
				} else {
					err = sh("deluser", p.serviceName())
				}
				if err != nil {
					return err
				}
			}
		}
		if err := os.RemoveAll(filepath.Dir(p.Config)); err != nil {
			return err
		}

	} else {
		if err := removeUnit(p.Config); err != nil {
			return err
		}
		old := filepath.Join(filepath.Dir(p.Config), oldAgent)
		if target, _ := os.Readlink(old); target == "hunt-agent" {
			if err := removeUnit(old); err != nil {
				return err
			}
		}
	}
	if err := errors.Join(removeUnit(p.Bin), removeUnit(p.oldBin())); err != nil {
		return err
	}
	fmt.Printf("Removed %s, its config and keys.\n", p.serviceName())
	return nil
}

func exited(err error, code int) bool {
	var status *exec.ExitError
	return errors.As(err, &status) && status.ExitCode() == code
}

// Treat only the manager's explicit stopped/missing response as success.
func stopped(manager, name string) (bool, error) {
	switch manager {
	case "systemd":
		out, err := exec.Command("systemctl", "show", "--property=ActiveState", "--value", name).Output()
		if err != nil {
			return false, err
		}
		switch strings.TrimSpace(string(out)) {
		case "inactive", "failed":
			return true, nil
		case "":
			return false, fmt.Errorf("unknown systemd state for %s", name)
		}
	case "openrc":
		err := exec.Command("rc-service", name, "status").Run()
		if exited(err, 3) {
			return true, nil
		}
		if err != nil {
			return false, err
		}
	case "launchd":
		err := exec.Command("launchctl", "print", "system/"+name).Run()
		if exited(err, 113) {
			return true, nil
		}
		if err != nil {
			return false, err
		}
	default:
		return false, fmt.Errorf("cannot verify %s has stopped without a service manager", name)
	}
	return false, nil
}

func stopAndVerify(manager, name string) error {
	if down, err := stopped(manager, name); down || err != nil {
		return err
	}
	var err error
	switch manager {
	case "systemd":
		err = sh("systemctl", "stop", name)
	case "openrc":
		err = sh("rc-service", name, "stop")
	case "launchd":
		err = sh("launchctl", "bootout", "system/"+name)
	}
	if err != nil {
		return err
	}
	down, err := stopped(manager, name)
	if err != nil {
		return err
	}
	if !down {
		return fmt.Errorf("%s is still running; keeping its files", name)
	}
	return nil
}

func openRCLevels(unit string) ([]string, error) {
	root := filepath.Join(filepath.Dir(filepath.Dir(unit)), "runlevels")
	dirs, err := os.ReadDir(root)
	if err != nil {
		return nil, err
	}
	var levels []string
	for _, dir := range dirs {
		if !dir.IsDir() {
			continue
		}
		level := filepath.Join(root, dir.Name())
		link := filepath.Join(level, filepath.Base(unit))
		found, err := present(link)
		if err != nil {
			return nil, err
		}
		if !found {
			continue
		}
		target, err := filepath.EvalSymlinks(link)
		if err != nil || target != unit {
			return nil, fmt.Errorf("unexpected runlevel entry %s", link)
		}
		levels = append(levels, dir.Name())
	}
	return levels, nil
}

func deactivateService(manager string, p Paths, unit string) error {
	name := p.serviceName()
	switch manager {
	case "systemd":
		for _, suffix := range []string{"-update.timer", "-update.path", "-update.service"} {
			path := filepath.Join(filepath.Dir(unit), name+suffix)
			found, err := present(path)
			if err != nil {
				return err
			}
			if !found {
				continue
			}
			if suffix != "-update.service" {
				if err := sh("systemctl", "disable", "--now", name+suffix); err != nil {
					return err
				}
			}
			if err := stopAndVerify(manager, name+suffix); err != nil {
				return err
			}
			if err := removeUnit(path); err != nil {
				return err
			}
		}
		if err := stopAndVerify(manager, name); err != nil {
			return err
		}
		if found, err := present(unit); err != nil {
			return err
		} else if found {
			if err := sh("systemctl", "disable", name); err != nil {
				return err
			}
		}
	case "openrc":
		levels, err := openRCLevels(unit)
		if err != nil {
			return err
		}
		if err := stopAndVerify(manager, name); err != nil {
			return err
		}
		for _, level := range levels {
			if err := sh("rc-update", "del", name, level); err != nil {
				return err
			}
		}
		remaining, err := openRCLevels(unit)
		if err != nil {
			return err
		}
		if len(remaining) != 0 {
			return fmt.Errorf("service is still enabled in %v", remaining)
		}
	case "launchd":
		label := p.launchLabel()
		for _, job := range []string{label + "-update-reload", label + "-update", label} {
			if err := stopAndVerify(manager, job); err != nil {
				return err
			}
		}
		if err := removeUnit(strings.TrimSuffix(unit, ".plist") + "-update.plist"); err != nil {
			return err
		}
	default:
		return fmt.Errorf("cannot verify %s has stopped without a service manager", name)
	}
	return nil
}

func pemDER(b []byte) []byte {
	if blk, _ := pem.Decode(b); blk != nil {
		return blk.Bytes
	}
	return nil
}
