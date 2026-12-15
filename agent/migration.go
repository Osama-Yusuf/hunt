package main

import (
	"fmt"
	"os"

	"path/filepath"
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

func migrateCommand() error {
	if home := agentEnv("AGENT_HOME"); home != "" {
		return checkTrial(home)
	}
	if err := needRoot(); err != nil {
		return err
	}
	self, err := os.Executable()
	if err != nil {
		return err
	}
	image, err := os.Open(self)
	if err != nil {
		return err
	}
	defer image.Close()
	_, err = migrateInstalled(nil, nil, image)
	return err
}
