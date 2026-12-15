package main

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"
	"time"
)

// These domain separators are part of the v1 wire protocol and machine ID.
const pairDomain = "devdock-pair-v1|"
const actionDomain = "devdock-action-v1"
const machineDomain = "devdock-machine-v1|"

const oldAgent = "devdock-agent"
const oldLaunchLabel = "dev.devdock.agent"

func agentEnv(name string) string {
	if v, ok := os.LookupEnv("HUNT_" + name); ok {
		return v
	}
	return os.Getenv("DEVDOCK_" + name)
}

func legacyPaths() Paths {
	if isDarwin() {
		const dir = "/Library/Application Support/DevDock Agent"
		return Paths{filepath.Join(dir, "config.json"), filepath.Join(dir, "state"), "/usr/local/bin/" + oldAgent}
	}
	return Paths{"/etc/" + oldAgent + "/config.json", "/var/lib/" + oldAgent, "/usr/local/bin/" + oldAgent}
}

func present(path string) (bool, error) {
	_, err := os.Lstat(path)
	if os.IsNotExist(err) {
		return false, nil
	}
	return err == nil, err
}

func oldUnit(manager string) string {
	switch manager {
	case "systemd":
		return "/etc/systemd/system/" + oldAgent + ".service"
	case "openrc":
		return "/etc/init.d/" + oldAgent
	case "launchd":
		return "/Library/LaunchDaemons/" + oldLaunchLabel + ".plist"
	}
	return ""
}

func removeUnit(path string) error {
	err := os.Remove(path)
	if os.IsNotExist(err) {
		return nil
	}
	return err
}

// A trial's external supervisor may still invoke the original executable.
func checkTrial(home string) error {
	if found, err := present(filepath.Join(home, oldAgent)); err != nil {
		return err
	} else if found {
		if link, err := os.Readlink(filepath.Join(home, oldAgent)); err == nil && link == "hunt-agent" {
			info, err := os.Lstat(filepath.Join(home, link))
			if err == nil && info.Mode().IsRegular() {
				return nil
			}
		}
		return fmt.Errorf("stop the supervised trial and reinstall it under the new name")
	}
	return nil
}

// A reinstall carries over only the paired identity and policy. The normal
// installer creates the service account, units and updater for the new name.
func reinstallLegacy(masterFP, agentFP string) error {
	old, next := legacyPaths(), defaultPaths()
	manager := initSystem()
	if manager == "none" || !serviceRunning(old) {
		return fmt.Errorf("reinstall requires a running legacy service")
	}
	cfg, err := loadConfig(old.Config)
	if err != nil {
		return err
	}
	pair := loadPairing(old.State)
	if cfg.MasterFP != masterFP || !pair.Paired {
		return fmt.Errorf("legacy install is not paired with this Hunt")
	}
	if exists, err := present(old.unitPath(manager)); err != nil || !exists {
		return fmt.Errorf("legacy service definition unavailable at %s", old.unitPath(manager))
	}
	// An unrelated Hunt installation must never be overwritten by this command.
	paths := []string{next.Bin, next.State, next.unitPath(manager)}
	for path := range updaterFiles(manager, next) {
		paths = append(paths, path)
	}
	for _, path := range paths {
		if exists, err := present(path); err != nil {
			return err
		} else if exists {
			return fmt.Errorf("%s already exists", path)
		}
	}
	dir := filepath.Dir(next.Config)
	if err := os.Mkdir(dir, 0755); err != nil {
		return err
	}
	cfg.ServiceMode = "managed"
	err = copyPairedIdentity(old.State, next.State, agentFP)
	if err == nil {
		err = installAgent(next, cfg, pair, true)
	}
	if err != nil {
		// Only the new installation was reserved above. Retain its files if
		// the manager cannot confirm that its unit is gone.
		unit := next.unitPath(manager)
		if found, statErr := present(unit); statErr != nil {
			return errors.Join(err, statErr)
		} else if found {
			return errors.Join(err, uninstallSystem(next, manager, unit))
		}
		return errors.Join(err, removeInstall(next, true, false))
	}
	fmt.Println("Hunt verified the pairing. Removing the legacy install.")
	if err := uninstallSystem(old, manager, old.unitPath(manager)); err != nil {
		return fmt.Errorf("Hunt is paired and running, but legacy uninstall failed: %w", err)
	}
	return nil
}

func copyPairedIdentity(old, next, agentFP string) error {
	readPEM := func(name string) ([]byte, error) {
		f, err := os.OpenFile(filepath.Join(old, name), os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
		if err != nil {
			return nil, err
		}
		defer f.Close()
		info, err := f.Stat()
		if err != nil {
			return nil, err
		}
		if !info.Mode().IsRegular() || info.Size() > 64<<10 {
			return nil, fmt.Errorf("unexpected legacy %s", name)
		}
		return io.ReadAll(io.LimitReader(f, 64<<10))
	}
	certPEM, err := readPEM("cert.pem")
	if err != nil {
		return err
	}
	keyPEM, err := readPEM("key.pem")
	if err != nil {
		return err
	}
	cert, err := tls.X509KeyPair(certPEM, keyPEM)
	if err != nil {
		return err
	}
	if fingerprint(cert.Certificate[0]) != agentFP {
		return fmt.Errorf("legacy agent key differs from Hunt's pin")
	}
	if err := os.Mkdir(next, 0700); err != nil {
		return err
	}
	if err := writeNew(filepath.Join(next, "key.pem"), keyPEM, 0600); err != nil {
		return err
	}
	return writeNew(filepath.Join(next, "cert.pem"), certPEM, 0644)
}

func reinstallSocket(p Paths) string { return filepath.Join(p.State, "reinstall.sock") }

// The snapshot handler is reachable only after Hunt has presented its pinned
// master certificate. Wake the local installer on the first normal Hunt poll.
func notifyReinstall(p Paths) {
	if p.serviceName() == oldAgent {
		return
	}
	if c, err := net.DialTimeout("unix", reinstallSocket(p), time.Second); err == nil {
		c.Close()
	}
}

func switchLegacyService(next Paths, start func() error) error {
	socket := reinstallSocket(next)
	listener, err := net.ListenUnix("unix", &net.UnixAddr{Name: socket, Net: "unix"})
	if err != nil {
		return err
	}
	defer listener.Close()
	// The state directory is still root-owned and private. The normal
	// install gives it and this socket to the service account before start.
	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM, syscall.SIGHUP)
	defer cancel()
	stopWait := context.AfterFunc(ctx, func() { listener.Close() })
	defer stopWait()
	return withLegacyStopped(initSystem(), next, func() error {
		if err := start(); err != nil {
			return err
		}
		fmt.Println("Waiting for Hunt. Keep Machines open to verify the pairing.")
		if err := listener.SetDeadline(time.Now().Add(90 * time.Second)); err != nil {
			return err
		}
		client, err := listener.Accept()
		if err != nil {
			return fmt.Errorf("waiting for Hunt to verify the pairing: %w", err)
		}
		return client.Close()
	})
}

func withLegacyStopped(manager string, next Paths, installAndVerify func() error) error {
	old := legacyPaths()
	name := old.serviceName()
	if manager == "launchd" {
		name = old.launchLabel()
	}
	err := stopAndVerify(manager, name)
	if err == nil {
		if err = installAndVerify(); err == nil {
			return nil
		}
	}
	// Release the shared port and restore the still-installed legacy service.
	nextName := next.serviceName()
	if manager == "launchd" {
		nextName = next.launchLabel()
	}
	if found, statErr := present(next.unitPath(manager)); statErr != nil {
		err = errors.Join(err, statErr)
	} else if found {
		err = errors.Join(err, stopAndVerify(manager, nextName))
	}
	switch manager {
	case "launchd":
		if down, _ := stopped(manager, name); down {
			return errors.Join(err, sh("launchctl", "bootstrap", "system", old.unitPath(manager)))
		}
		return errors.Join(err, restartService(old))
	case "openrc":
		return errors.Join(err, sh("rc-service", name, "start"))
	default:
		return errors.Join(err, sh("systemctl", "start", name))
	}
}
