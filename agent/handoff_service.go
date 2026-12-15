package main

import (
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
)

type serviceHandoff struct {
	old, new        string
	active, enabled bool
	levels          []string
	oneShot         bool
	changeScope     bool
	drops           []string
	links           []handoffStep
}

func unitName(path string) string { return strings.TrimSuffix(filepath.Base(path), ".plist") }

func systemdProperties(unit string) (map[string]string, error) {
	out, err := output("systemctl", "show", "--property=LoadState,FragmentPath,DropInPaths,NeedDaemonReload,ActiveState,Type,InvocationID,UnitFileState,User,Group,SupplementaryGroups,AmbientCapabilities,CapabilityBoundingSet,NoNewPrivileges", unit)
	m := map[string]string{}
	for _, line := range strings.Split(out, "\n") {
		k, v, ok := strings.Cut(line, "=")
		if ok {
			m[k] = v
		}
	}
	if err != nil && m["LoadState"] != "not-found" {
		return nil, err
	}
	return m, nil
}

// Check systemd's merged unit after daemon-reload and before either service
// changes state. Missing properties cannot establish the requested scope.
func verifyServiceScope(m map[string]string, scope Scope) error {
	caps, groups := "", ""
	if scope.Actions {
		caps = "cap_kill"
	}
	if scope.Containers {
		groups = "docker"
	}
	want := map[string]string{"User": "hunt-agent", "Group": "hunt-agent",
		"SupplementaryGroups": groups, "AmbientCapabilities": caps,
		"CapabilityBoundingSet": caps, "NoNewPrivileges": "yes"}
	for key, expected := range want {
		value, found := m[key]
		if key == "AmbientCapabilities" || key == "CapabilityBoundingSet" {
			value = strings.ToLower(value)
		}
		if !found || value != expected {
			return fmt.Errorf("effective systemd %s conflicts with the requested scope; review the service overrides", key)
		}
	}
	return nil
}

// Translate references to installed artifacts. Unknown references in administrator
// directives require manual review (e.g. an opaque Environment value).
// Replace whole identifiers and path components. An administrator's similarly
// named executable or credential is not an installed artifact.
func replaceReference(line, from, to string, dir bool) string {
	var out strings.Builder
	for {
		at := strings.Index(line, from)
		if at < 0 {
			out.WriteString(line)
			return out.String()
		}
		rest := line[at+len(from):]
		left := at == 0 || strings.ContainsRune("= \t\"'>:-", rune(line[at-1]))
		right := rest == "" || strings.ContainsRune(" \t\"'<:\r", rune(rest[0])) || dir && rest[0] == '/'
		out.WriteString(line[:at])
		if left && right {
			out.WriteString(to)
		} else {
			out.WriteString(from)
		}
		line = rest
	}
}

func serviceText(body string, old, next Paths) (string, error) {
	lines := strings.Split(body, "\n")
	for i, line := range lines {
		t := strings.TrimSpace(line)
		if strings.HasPrefix(t, "#") || strings.HasPrefix(t, "Description=") || strings.HasPrefix(t, "Documentation=") || strings.HasPrefix(t, "description=") {
			lines[i] = strings.NewReplacer("DevDock", "Hunt", "devdock", "hunt").Replace(line)
			continue
		}
		if strings.HasPrefix(t, "Environment=") && strings.Contains(strings.ToLower(line), "devdock") {
			return "", fmt.Errorf("ambiguous legacy reference in service environment")
		}
		for _, ref := range [][2]string{{old.Bin, next.Bin}, {old.State, next.State}, {filepath.Dir(old.Config), filepath.Dir(next.Config)}, {"/var/log/" + oldAgent + ".log", openrcLog}, {"/Library/Logs/" + oldAgent + ".log", "/Library/Logs/hunt-agent.log"}, {oldLaunchLabel + "-update", "dev.hunt.agent-update"}, {oldLaunchLabel, "dev.hunt.agent"}} {
			line = replaceReference(line, ref[0], ref[1], ref[0] == old.State || ref[0] == filepath.Dir(old.Config))
		}
		for _, key := range []string{"User=", "Group=", "command_user=", "name="} {
			if strings.HasPrefix(t, key) {
				line = replaceReference(line, oldAgent, "hunt-agent", false)
			}
		}
		if strings.Contains(strings.ToLower(line), "devdock") {
			return "", fmt.Errorf("unsupported legacy reference in service definition")
		}
		lines[i] = line
	}
	return strings.Join(lines, "\n"), nil
}

func (h *handoff) definition(src, dst string, old, next Paths) error {
	b, err := os.ReadFile(src)
	if err != nil {
		return err
	}
	text, err := serviceText(string(b), old, next)
	if err != nil {
		return err
	}
	info, err := os.Lstat(src)
	if err != nil {
		return err
	}
	st := info.Sys().(*syscall.Stat_t)
	return h.file(src, dst, []byte(text), int(st.Uid), int(st.Gid), true)
}

func (s *serviceHandoff) inspectActivity(m map[string]string) error {
	switch m["ActiveState"] {
	case "active":
		s.active = true
	case "inactive":
	case "failed":
		if !s.oneShot || m["Type"] != "oneshot" {
			return fmt.Errorf("failed service %s requires review", s.old)
		}
	case "activating":
		// An updater executing this handoff is activating until we return.
		if !s.oneShot || m["Type"] != "oneshot" || m["InvocationID"] == "" || m["InvocationID"] != os.Getenv("INVOCATION_ID") {
			return fmt.Errorf("%s is changing state", s.old)
		}
	default:
		return fmt.Errorf("unstable service state for %s", s.old)
	}
	return nil
}

func (h *handoff) systemdUnit(s *serviceHandoff, old, next Paths) error {
	m, err := systemdProperties(unitName(s.old))
	if err != nil {
		return err
	}
	if m["LoadState"] != "loaded" || m["FragmentPath"] != s.old || m["NeedDaemonReload"] != "no" {
		return fmt.Errorf("cannot verify effective unit %s", s.old)
	}
	dst, err := systemdProperties(unitName(s.new))
	if err != nil {
		return err
	}
	if dst["LoadState"] != "not-found" || dst["DropInPaths"] != "" {
		return fmt.Errorf("destination unit already exists: %s", s.new)
	}
	switch m["UnitFileState"] {
	case "enabled":
		s.enabled = true
	case "disabled", "static":
	default:
		return fmt.Errorf("unsupported enablement for %s", s.old)
	}
	if err := s.inspectActivity(m); err != nil {
		return err
	}
	if err := absent(s.new + ".d"); err != nil {
		return err
	}
	local := s.old + ".d"
	entries, err := os.ReadDir(local)
	if err != nil && !os.IsNotExist(err) {
		return err
	}
	if err == nil {
		meta, err := os.Lstat(local)
		if err != nil {
			return err
		}
		owner := meta.Sys().(*syscall.Stat_t)
		if err := h.directory(local, s.new+".d", int(owner.Uid), int(owner.Gid)); err != nil {
			return err
		}
		h.Retire = append(h.Retire, handoffStep{Kind: "remove", Path: local})
	}
	localCount := 0
	shared := strings.TrimPrefix(filepath.Ext(s.old), ".") + ".d"
	for _, src := range strings.Fields(m["DropInPaths"]) {
		switch {
		case filepath.Dir(src) == local:
			dst := filepath.Join(s.new+".d", filepath.Base(src))
			if err := h.definition(src, dst, old, next); err != nil {
				return err
			}
			s.drops = append(s.drops, dst)
			localCount++
		case filepath.Base(filepath.Dir(src)) == shared:
			// The manager applies type-wide settings to both names. Verify
			// the replacement inherited this exact file after daemon-reload.
			s.drops = append(s.drops, src)
		default:
			return fmt.Errorf("external unit-specific drop-in %s requires review", src)
		}
	}
	if localCount != len(entries) {
		return fmt.Errorf("unverified files in %s", local)
	}
	root := filepath.Dir(s.old)
	err = filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.Type()&os.ModeSymlink == 0 {
			return nil
		}
		target, err := os.Readlink(path)
		if err != nil {
			return err
		}
		resolved := target
		if !filepath.IsAbs(resolved) {
			resolved = filepath.Join(filepath.Dir(path), target)
		}
		if filepath.Clean(resolved) != s.old {
			return nil
		}
		parent := filepath.Base(filepath.Dir(path))
		if filepath.Base(path) != unitName(s.old) || !(strings.HasSuffix(parent, ".wants") || strings.HasSuffix(parent, ".requires") || strings.HasSuffix(parent, ".upholds")) {
			return fmt.Errorf("custom alias at %s requires manual migration", path)
		}
		dest := filepath.Join(filepath.Dir(path), unitName(s.new))
		if err := absent(dest); err != nil {
			return err
		}
		newTarget := strings.TrimSuffix(target, unitName(s.old)) + unitName(s.new)
		s.links = append(s.links, handoffStep{Kind: "link", Path: dest, Source: newTarget}, handoffStep{Kind: "unlink", Path: path, Source: target})
		return nil
	})
	if err != nil {
		return err
	}
	if s.enabled != (len(s.links) > 0) {
		return fmt.Errorf("cannot account for boot links of %s", s.old)
	}
	return nil
}

func launchStatus(path string) (bool, error) {
	out, err := output("launchctl", "print", "system/"+unitName(path))
	if exited(err, 113) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	for _, line := range strings.Split(out, "\n") {
		if source, ok := strings.CutPrefix(strings.TrimSpace(line), "path = "); ok {
			if source == path {
				return true, nil
			}
			break
		}
	}
	return false, fmt.Errorf("cannot verify loaded plist for %s", unitName(path))
}

func launchOverride(out, label string) (string, error) {
	for _, line := range strings.Split(out, "\n") {
		key, v, ok := strings.Cut(strings.TrimSpace(line), " => ")
		if !ok || key != "\""+label+"\"" {
			continue
		}
		switch strings.TrimRight(v, ",;") {
		case "enabled", "false":
			return "on", nil
		case "disabled", "true":
			return "off", nil
		}
		return "", fmt.Errorf("unrecognized override for %s", label)
	}
	return "", nil
}

func (h *handoff) inspectService(manager string, s *serviceHandoff, old, next Paths) error {
	switch manager {
	case "systemd":
		if err := h.systemdUnit(s, old, next); err != nil {
			return err
		}
	case "launchd":
		var err error
		if s.active, err = launchStatus(s.old); err != nil {
			return err
		}
		if loaded, err := launchStatus(s.new); err != nil || loaded {
			return fmt.Errorf("cannot reserve launchd label %s", unitName(s.new))
		}
		disabled, err := output("launchctl", "print-disabled", "system")
		if err != nil {
			return err
		}
		target, err := launchOverride(disabled, unitName(s.new))
		if err != nil || target != "" {
			return fmt.Errorf("existing destination override for %s", s.new)
		}
		setting, err := launchOverride(disabled, unitName(s.old))
		if err != nil {
			return err
		}
		label, err := output("/usr/bin/plutil", "-extract", "Label", "raw", "-o", "-", s.old)
		if err != nil || label != unitName(s.old) {
			return fmt.Errorf("unexpected plist label at %s", s.old)
		}
		body, err := output("/usr/bin/plutil", "-convert", "xml1", "-o", "-", s.old)
		if err != nil {
			return err
		}
		if setting != "" {
			cmd := exec.Command("/usr/bin/plutil", "-replace", "Disabled", "-bool", strconv.FormatBool(setting == "off"), "-o", "-", "-")
			cmd.Stdin = strings.NewReader(body)
			xml, err := cmd.Output()
			if err != nil {
				return err
			}
			body = string(xml)
		}
		text, err := serviceText(body, old, next)
		if err != nil {
			return err
		}
		info, err := os.Lstat(s.old)
		if err != nil {
			return err
		}
		st := info.Sys().(*syscall.Stat_t)
		return h.file(s.old, s.new, []byte(text), int(st.Uid), int(st.Gid), true)
	case "openrc":
		overrides, err := openRCOverrides(s.old, s.changeScope)
		if err != nil {
			return err
		}
		if s.changeScope {
			if _, err := openRCOverrides(s.new, true); err != nil {
				return err
			}
		}
		down, err := stopped(manager, unitName(s.old))
		if err != nil {
			return err
		}
		s.active = !down
		etc := filepath.Dir(filepath.Dir(s.old))
		s.levels, err = openRCLevels(s.old, unitName(s.new))
		if err != nil {
			return err
		}
		for _, name := range overrides {
			if err := h.definition(filepath.Join(etc, "conf.d", name), filepath.Join(etc, "conf.d", "hunt-agent"+strings.TrimPrefix(name, oldAgent)), old, next); err != nil {
				return err
			}
		}
	}
	return h.definition(s.old, s.new, old, next)
}

// Read every membership before changing service state. During migration the
// replacement name must also be free in each runlevel.
func openRCLevels(unit, replacement string) ([]string, error) {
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
		if replacement != "" {
			if err := absent(filepath.Join(level, replacement)); err != nil {
				return nil, err
			}
		}
		link := filepath.Join(level, unitName(unit))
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

func stateStep(kind, manager, path, want, prior, level string) handoffStep {
	return handoffStep{Kind: kind, Args: []string{manager, path, want, level}, Undo: []string{manager, path, prior, level}}
}

func serviceState(kind string, args []string) error {
	manager, path, on, level := args[0], args[1], args[2] == "on", args[3]
	name := unitName(path)
	if kind == "running" {
		if manager == "launchd" {
			loaded, err := launchStatus(path)
			if err != nil || loaded == on {
				return err
			}
			if !on {
				return stopAndVerify(manager, name)
			}
			// -F loads a disabled service for this session, preserving its boot setting.
			return sh("launchctl", "load", "-F", path)
		}
		if !on {
			return stopAndVerify(manager, name)
		}

		if manager == "openrc" {
			return sh("rc-service", name, "start")
		}
		return sh("systemctl", "start", name)
	}
	if manager == "openrc" {
		found, err := present(filepath.Join(filepath.Dir(filepath.Dir(path)), "runlevels", level, name))
		if err != nil || found == on {
			return err
		}
		op := "del"
		if on {
			op = "add"
		}
		return sh("rc-update", op, name, level)
	}
	return fmt.Errorf("unsupported service state %s for %s", kind, manager)
}

func (h *handoff) planServices(manager string, old, next Paths, ack, nonce string, u svcUser, changeScope bool) error {
	main := serviceHandoff{old: old.unitPath(manager), new: next.unitPath(manager), changeScope: changeScope}
	if err := h.inspectService(manager, &main, old, next); err != nil {
		return err
	}
	units := []serviceHandoff{main}
	// The existing updater and each trigger keep their own definitions and boot states.
	for path := range updaterFiles(manager, next) {
		legacy := strings.NewReplacer("hunt-agent", oldAgent, "dev.hunt.agent", oldLaunchLabel).Replace(path)
		found, err := present(legacy)
		if err != nil {
			return err
		}
		if err := absent(path); err != nil {
			return err
		}
		if !found {
			continue
		}
		s := serviceHandoff{old: legacy, new: path, oneShot: strings.HasSuffix(path, "-update.service")}
		if err := h.inspectService(manager, &s, old, next); err != nil {
			return err
		}
		units = append(units, s)
	}
	if manager != "systemd" {
		log := openrcLog
		if manager == "launchd" {
			log = "/Library/Logs/hunt-agent.log"
		}
		src := strings.Replace(log, "hunt-agent", oldAgent, 1)
		if err := absent(log); err != nil {
			return err
		}
		if exists, err := present(src); err != nil {
			return err
		} else if exists {
			if err := h.file(src, log, nil, u.uid, u.gid, true); err != nil {
				return err
			}
		} else {
			h.Prepare = append(h.Prepare, handoffStep{Kind: "file", Path: log, Body: []byte{}, Mode: 0640, UID: u.uid, GID: u.gid})
		}
	}
	return h.activateServices(manager, units, ack, nonce)
}

func (h *handoff) activateServices(manager string, units []serviceHandoff, ack, nonce string) error {
	main := units[0]
	reload := handoffStep{Kind: "command", Args: []string{"systemctl", "daemon-reload"}}
	if manager == "systemd" {
		h.Prepare = append([]handoffStep{{Kind: "command", Undo: reload.Args}}, h.Prepare...)
		h.Prepare = append(h.Prepare, reload)
		for _, s := range units {
			h.Prepare = append(h.Prepare, handoffStep{Kind: "effective", Path: s.new, Args: s.drops})
		}
	}
	// Stop only the old listener for the same-port probe. Keep its boot state,
	// executable, service account and keys available until commit.
	if main.active {
		h.Prepare = append(h.Prepare, stateStep("running", manager, main.old, "off", "on", ""))
	}
	for _, s := range h.Prepare {
		if s.Kind == "file" && s.Source != "" {
			h.Prepare = append(h.Prepare, handoffStep{Kind: "check", Source: s.Source, Digest: s.Digest})
		}
	}

	h.Prepare = append(h.Prepare, stateStep("running", manager, main.new, "on", "off", ""), handoffStep{Kind: "verified", Path: ack, Source: nonce})
	if !main.active {
		h.Prepare = append(h.Prepare, stateStep("running", manager, main.new, "off", "on", ""))
	}
	for i, s := range units {
		if manager == "openrc" {
			for _, level := range s.levels {
				h.Prepare = append(h.Prepare, stateStep("boot", manager, s.new, "on", "off", level), stateStep("boot", manager, s.old, "off", "on", level))
			}
		} else if manager == "systemd" {
			h.Prepare = append(h.Prepare, s.links...)
		}

		if i != 0 && s.active && !s.oneShot {
			h.Prepare = append(h.Prepare, stateStep("running", manager, s.new, "on", "off", ""))
			off := stateStep("running", manager, s.old, "off", "on", "")
			if manager == "launchd" {
				// Booting out the job executing this updater may terminate us.
				// Retirement is durable and resumes from this record on retry.
				h.Retire = append(h.Retire, off)
			} else {
				h.Prepare = append(h.Prepare, off)
			}
		}
	}
	if manager == "systemd" {
		h.Prepare = append(h.Prepare, handoffStep{Kind: "command", Args: reload.Args, Undo: reload.Args})
		h.Retire = append(h.Retire, reload)
	}
	return nil
}
