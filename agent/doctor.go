package main

// doctor: is this agent set up the way it should be, and is it healthy right now?
// --fix repairs ownership, permissions and a stopped service; never the keys or the scope.

import (
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
)

func doctor(fix bool) int {
	p := paths()
	managed := false
	root := -1 // an unprivileged trial owns its config
	if agentEnv("AGENT_HOME") == "" {
		var err error
		managed, err = managedInstall(p)
		if err != nil {
			fmt.Println("Cannot identify installed service:", err)
			return 1
		}
		root = 0
	}
	return diagnose(p, fix, managed, root, os.Stdout)
}

func diagnose(p Paths, fix, managed bool, root int, out io.Writer) int {
	bad := 0
	ok := func(msg string) { fmt.Fprintln(out, "  ✓", msg) }
	warn := func(msg string) { fmt.Fprintln(out, "  !", msg) }
	fail := func(msg, hint string) {
		bad++
		fmt.Fprintln(out, "  ✗", msg)
		if hint != "" {
			fmt.Fprintln(out, "     →", hint)
		}
	}
	fmt.Fprintf(out, "hunt-agent %s doctor\n", version)

	cfg, err := loadConfig(p.Config)
	if err != nil {
		fail("config: "+err.Error(), "reinstall with the command from Hunt")
		return 1
	}
	ok("config readable")
	u := svcUser{uid: -1, gid: -1} // an external supervisor chooses the state owner
	if managed {
		u, err = installedUser(p, cfg.Scope)
		var missing user.UnknownUserError
		if errors.As(err, &missing) && fix && !isDarwin() && p.serviceName() != oldAgent {
			if err = ensureUser(u, cfg.Scope); err == nil {
				u, err = installedUser(p, cfg.Scope)
			}
		}
		if err != nil {
			fail("cannot resolve installed service user: "+err.Error(), "verify the installed service account before repairing ownership")
			return 1
		}
		ok("service user " + u.name)
	}

	// ownership: only root may change what's shared; only the agent may read its key
	checkMode := func(path string, want os.FileMode, uid, gid int, what string) {
		st, err := os.Lstat(path)
		if err != nil {
			fail(what+" missing: "+path, "")
			return
		}
		if !st.Mode().IsRegular() && !st.IsDir() { // never chmod or chown through a link
			fail(what+" isn't a plain file: "+path, "remove it, then run `"+p.commandHint("pair")+"` again")
			return
		}
		sys := st.Sys().(*syscall.Stat_t)
		right := st.Mode().Perm()&^want == 0 && (uid < 0 || int(sys.Uid) == uid)
		if right {
			ok(fmt.Sprintf("%s permissions (%o)", what, st.Mode().Perm()))
			return
		}
		if fix {
			_ = os.Chmod(path, want)
			if uid >= 0 {
				_ = os.Chown(path, uid, gid)
			}
			ok(what + " permissions fixed")
			return
		}
		fail(fmt.Sprintf("%s is %o, owner %d", what, st.Mode().Perm(), sys.Uid), "run `"+p.commandHint("doctor --fix")+"`")
	}
	checkMode(p.Config, 0o640, root, u.gid, "config")
	agentUID := u.uid
	if fix && agentUID >= 0 {
		chownR(p.State, agentUID, u.gid) // everything in it belongs to the agent
	}
	checkMode(p.State, 0o700, agentUID, u.gid, "state folder")
	checkMode(filepath.Join(p.State, "key.pem"), 0o600, agentUID, u.gid, "private key")

	pr := loadPairing(p.State)
	switch {
	case pr.Paired:
		ok("paired with Hunt " + pr.At.Format("2006-01-02"))
	case pr.Token != "" && time.Now().Before(pr.Expires):
		warn("not paired yet; the pairing code is valid until " + pr.Expires.Format("15:04"))
	default:
		fail("not paired and the pairing code expired", "run `"+p.commandHint("pair")+"` and paste the code in Hunt")
	}

	if cfg.Networks == "any" {
		warn("accepts connections from any network; `private` is safer unless you need it")
	}

	init := "none"
	if managed {
		init = initSystem()
	}
	if init != "none" {
		if serviceRunning(p) {
			ok("service running (" + init + ")")
		} else if fix {
			if err := restartService(p); err != nil {
				fail("service won't start: "+err.Error(), "check its log")
			} else {
				ok("service restarted")
			}
		} else {
			fail("service not running", "run `"+p.commandHint("doctor --fix")+"`")
		}
	}

	port := strings.TrimPrefix(cfg.Listen, ":")
	if listening(cfg) {
		ok("listening on port " + port)
	} else {
		fail("nothing listening on port "+port, "is the service running? is the port taken?")
	}

	if cfg.Scope.Containers {
		found := false
		for _, s := range dockerSockets() {
			if _, err := os.Stat(s); err == nil {
				found = true
				if c, err := net.DialTimeout("unix", s, time.Second); err == nil {
					c.Close()
					ok("Docker socket " + s)
				} else {
					fail("can't open Docker socket "+s, "the service user needs the docker group")
				}
				break
			}
		}
		if !found {
			warn("Containers is shared but no Docker socket was found")
		}
	}

	if rss := agentRSS(p, init); rss > 0 {
		msg := fmt.Sprintf("memory in use: %.1f MB", float64(rss)/1048576)
		if rss > 48<<20 {
			warn(msg + " (more than expected)")
		} else {
			ok(msg)
		}
	}
	if bad == 0 {
		fmt.Fprintln(out, "\nAll good.")
		return 0
	}
	fmt.Fprintf(out, "\n%d problem(s).\n", bad)
	return 1
}

// agentRSS is the running service's resident memory, when we can find it
func agentRSS(p Paths, manager string) int64 {
	switch manager {
	case "systemd":
		out, _ := exec.Command("systemctl", "show", "-p", "MainPID", "--value", p.serviceName()).Output()
		pid := strings.TrimSpace(string(out))
		for _, l := range strings.Split(readText("/proc/"+pid+"/status"), "\n") {
			if v, ok := strings.CutPrefix(l, "VmRSS:"); ok {
				kb, _ := strconv.ParseInt(strings.Fields(v)[0], 10, 64)
				return kb * 1024
			}
		}
	case "launchd":
		out, _ := exec.Command("pgrep", "-f", p.Bin+" run").Output()
		if pid := strings.Fields(string(out)); len(pid) > 0 {
			rss, _ := exec.Command("ps", "-o", "rss=", "-p", pid[0]).Output()
			kb, _ := strconv.ParseInt(strings.TrimSpace(string(rss)), 10, 64)
			return kb * 1024
		}
	}
	return 0
}

func readText(p string) string { b, _ := os.ReadFile(p); return string(b) }

// listening says whether an agent answers on its port; a just-restarted one gets a moment to bind
func listening(cfg *Config) bool {
	host, port, err := net.SplitHostPort(cfg.Listen)
	if err != nil {
		return false
	}
	if ip := net.ParseIP(host); host == "" || ip != nil && ip.IsUnspecified() {
		host = "127.0.0.1"
	}
	for i := 0; i < 20; i++ {
		if c, err := net.DialTimeout("tcp", net.JoinHostPort(host, port), time.Second); err == nil {
			c.Close()
			return true
		}
		time.Sleep(500 * time.Millisecond)
	}
	return false
}
