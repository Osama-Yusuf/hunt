package main

import (
	"os"
	"os/user"
	"path/filepath"
	"strings"
	"testing"
)

func TestDockerGroupOnlyWhereItExists(t *testing.T) {
	was := lookupGroup
	defer func() { lookupGroup = was }()
	line := "SupplementaryGroups=docker"
	unit := func(s Scope) string { return serviceDefinition("systemd", Paths{}, serviceUser(s)) }
	lookupGroup = func(string) (*user.Group, error) { return nil, user.UnknownGroupError("docker") }
	if strings.Contains(unit(Scope{Containers: true}), line) {
		t.Error("a Podman host gets a unit systemd refuses to start")
	}
	lookupGroup = func(string) (*user.Group, error) { return &user.Group{Gid: "999"}, nil }
	if !strings.Contains(unit(Scope{Containers: true}), line) || strings.Contains(unit(Scope{}), line) {
		t.Error("the group doesn't follow the Containers scope")
	}
}

func TestContainersOffLeavesTheDockerGroup(t *testing.T) {
	for _, c := range []struct {
		tools         string
		share, member bool
		want          string
	}{
		{"usermod gpasswd", true, false, "usermod -aG docker hunt-agent\n"},
		{"usermod gpasswd", false, true, "gpasswd -d hunt-agent docker\n"},
		{"usermod gpasswd", false, false, ""},
		{"addgroup delgroup", true, false, "addgroup hunt-agent docker\n"}, // Alpine
		{"addgroup delgroup", false, true, "delgroup hunt-agent docker\n"},
	} {
		dir := t.TempDir()
		log := filepath.Join(dir, "log")
		for _, name := range strings.Fields(c.tools) {
			fixtureFile(t, filepath.Join(dir, name), "#!/bin/sh\necho "+name+" \"$@\" >> '"+log+"'\n", 0755)
		}
		t.Setenv("PATH", dir)
		if err := dockerAccess("hunt-agent", c.share, c.member); err != nil {
			t.Fatal(err)
		}
		if got, _ := os.ReadFile(log); string(got) != c.want {
			t.Errorf("%+v ran %q", c, got)
		}
	}
	t.Setenv("PATH", t.TempDir())
	if dockerAccess("hunt-agent", false, true) == nil {
		t.Error("kept the access without a word")
	}
}
