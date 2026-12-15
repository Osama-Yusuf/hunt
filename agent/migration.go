package main

import (
	"context"
	"crypto/tls"
	"encoding/json"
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
	return reinstall(old, next, manager, old.unitPath(manager), next.unitPath(manager), masterFP, agentFP)
}

type reinstallPhase struct {
	MasterFP, AgentFP, Manager, Phase string
}

func reinstall(old, next Paths, manager, oldUnit, nextUnit, masterFP, agentFP string) error {
	if manager == "none" {
		return fmt.Errorf("reinstall requires a service manager")
	}
	// Keep the receipt outside both installations so either uninstall can be retried.
	dir := filepath.Dir(next.Config)
	marker := dir + ".reinstall"
	parent, err := os.Open(filepath.Dir(dir))
	if err != nil {
		return err
	}
	defer parent.Close()
	if err := syscall.Flock(int(parent.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		return fmt.Errorf("locking reinstall: %w", err)
	}
	receipt := reinstallPhase{masterFP, agentFP, manager, "pending"}
	save := func() error {
		if err := writeJSON(marker, receipt, 0600); err != nil {
			return err
		}
		return parent.Sync()
	}
	completePhase := func() error {
		if err := recoverReinstall(receipt.Phase, manager, old, next, oldUnit, nextUnit); err != nil {
			return err
		}
		if err := os.Remove(marker); err != nil {
			return err
		}
		return parent.Sync()
	}
	if data, err := os.ReadFile(marker); err == nil {
		var saved reinstallPhase
		if err := json.Unmarshal(data, &saved); err != nil {
			return err
		}
		if saved.MasterFP != masterFP || saved.AgentFP != agentFP || saved.Manager != manager {
			return fmt.Errorf("pending reinstall belongs to a different pairing or service manager")
		}
		receipt = saved
		return completePhase()
	} else if !os.IsNotExist(err) {
		return err
	}
	if !serviceRunning(old) {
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
	if exists, err := present(oldUnit); err != nil || !exists {
		return fmt.Errorf("legacy service definition unavailable at %s", oldUnit)
	}
	// An unrelated Hunt installation must never be overwritten by this command.
	paths := []string{dir, next.Bin, next.State, nextUnit}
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
	if err := save(); err != nil {
		return err
	}
	if err := os.Mkdir(dir, 0755); err != nil {
		// We never reserved the destination. Leave its contents alone.
		return errors.Join(err, os.Remove(marker), parent.Sync())
	}
	cfg.ServiceMode = "managed"
	err = copyPairedIdentity(old.State, next.State, agentFP)
	if err == nil {
		err = installAgent(next, cfg, pair, true)
	}
	if err != nil {
		return errors.Join(err, completePhase())
	}
	receipt.Phase = "verified"
	if err := save(); err != nil {
		return err
	}
	return completePhase()
}

func stagedUnit(manager, unit string, next Paths) string {
	if manager == "launchd" {
		// launchd loads every plist in LaunchDaemons at boot.
		return filepath.Join(filepath.Dir(next.Config), filepath.Base(unit))
	}
	return unit
}

func recoverReinstall(phase, manager string, old, next Paths, oldUnit, nextUnit string) error {
	staged := stagedUnit(manager, nextUnit, next)
	hasStaged, err := present(staged)
	if err != nil {
		return err
	}
	switch phase {
	case "pending":
		if hasStaged {
			if err := uninstallSystem(next, manager, staged); err != nil {
				return err
			}
		} else if err := removeInstall(next, true, false); err != nil {
			return err
		}
		if err := startExisting(manager, old, oldUnit); err != nil {
			return err
		}
		fmt.Println("Restored the legacy service. Rerun the reinstall to switch to Hunt.")
		return nil
	case "verified":
		// A reboot may have restarted the legacy service on the shared port.
		if found, err := present(oldUnit); err != nil {
			return err
		} else if found {
			if err := stopAndVerify(manager, serviceID(manager, old)); err != nil {
				return err
			}
		}
		unit := nextUnit
		if hasStaged {
			unit = staged
		}
		if err := startExisting(manager, next, unit); err != nil {
			return err
		}
		if err := uninstallSystem(old, manager, oldUnit); err != nil {
			return err
		}
		// Only now may Hunt be enabled at boot.
		switch manager {
		case "launchd":
			if hasStaged {
				if err := os.Rename(staged, nextUnit); err != nil {
					return err
				}
			}
		case "openrc":
			if err := sh("rc-update", "add", next.serviceName(), "default"); err != nil {
				return err
			}
		case "systemd":
			if err := sh("systemctl", "enable", next.serviceName()); err != nil {
				return err
			}
		}
		return installUpdater(next)
	default:
		return fmt.Errorf("unknown reinstall phase %q", phase)
	}
}

func serviceID(manager string, p Paths) string {
	if manager == "launchd" {
		return p.launchLabel()
	}
	return p.serviceName()
}

func startExisting(manager string, p Paths, unit string) error {
	if down, err := stopped(manager, serviceID(manager, p)); err != nil || !down {
		return err
	}
	switch manager {
	case "launchd":
		return sh("launchctl", "bootstrap", "system", unit)
	case "openrc":
		return sh("rc-service", p.serviceName(), "start")
	default:
		return sh("systemctl", "start", p.serviceName())
	}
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
	manager := initSystem()
	if err := stopAndVerify(manager, serviceID(manager, legacyPaths())); err != nil {
		return err
	}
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
}
