package main

import (
	"errors"
	"fmt"
	"os/user"
	"strconv"
)

func freeServiceID() (int, error) {
	for id := 999; id >= 100; id-- {
		n := strconv.Itoa(id)
		_, ue := user.LookupId(n)
		_, ge := user.LookupGroupId(n)
		var missingUser user.UnknownUserIdError
		var missingGroup user.UnknownGroupIdError
		if ue != nil && !errors.As(ue, &missingUser) {
			return 0, ue
		}
		if ge != nil && !errors.As(ge, &missingGroup) {
			return 0, ge
		}
		if ue != nil && ge != nil {
			return id, nil
		}
	}
	return 0, fmt.Errorf("no free system UID and GID")
}

func (h *handoff) planAccount(old svcUser, requested *Config) (svcUser, error) {
	next := old
	if old.uid <= 0 || old.gid <= 0 {
		return next, fmt.Errorf("legacy user must have a dedicated UID and GID")
	}
	next.name = "hunt-agent"
	var noUser user.UnknownUserError
	if _, err := user.Lookup(next.name); !errors.As(err, &noUser) {
		return next, fmt.Errorf("cannot reserve %s user", next.name)
	}
	var noGroup user.UnknownGroupError
	if _, err := user.LookupGroup(next.name); !errors.As(err, &noGroup) {
		return next, fmt.Errorf("cannot reserve %s group", next.name)
	}
	group, err := user.LookupGroup(old.name)
	if err != nil || group.Gid != strconv.Itoa(old.gid) {
		return next, fmt.Errorf("legacy user has a different primary group")
	}
	uid, err := freeServiceID()
	if err != nil {
		return next, err
	}
	next.uid, next.gid = uid, uid
	// The numeric IDs and random GECOS field are recorded before addgroup/adduser.
	// Recovery can recognize an interrupted creation without adopting another user.
	h.Prepare = append(h.Prepare, handoffStep{Kind: "group", Path: next.name, GID: uid},
		handoffStep{Kind: "account", Path: next.name, UID: uid, GID: uid, Source: "Hunt migration " + newToken()})
	account, err := user.Lookup(old.name)
	if err != nil {
		return next, err
	}
	groups, err := account.GroupIds()
	if err != nil {
		return next, err
	}
	for _, gid := range groups {
		if gid == account.Gid {
			continue
		}
		g, err := user.LookupGroupId(gid)
		if err != nil {
			return next, err
		}
		h.copyMembership(next.name, g.Name, requested)
	}
	return next, nil
}

func (h *handoff) copyMembership(account, group string, requested *Config) {
	if group == "docker" && requested != nil && !requested.Scope.Containers {
		return
	}
	cmd := []string{"addgroup", account, group}
	if has("usermod") {
		cmd = []string{"usermod", "-aG", group, account}
	}
	h.Prepare = append(h.Prepare, handoffStep{Kind: "command", Args: cmd})
}

func accountStep(s handoffStep, undo bool) error {
	return changeAccount(s, undo, user.Lookup, user.LookupGroup)
}

func changeAccount(s handoffStep, undo bool, lookup func(string) (*user.User, error), group func(string) (*user.Group, error)) error {
	del := undo || len(s.Args) > 0 && s.Args[0] == "remove"
	if s.Kind == "group" {
		if del {
			g, err := group(s.Path)
			var missing user.UnknownGroupError
			if errors.As(err, &missing) {
				return nil
			}
			if err != nil {
				return err
			}
			if g.Gid != strconv.Itoa(s.GID) {
				return fmt.Errorf("unrelated group %s", s.Path)
			}
			if has("groupdel") {
				return sh("groupdel", s.Path)
			}
			return sh("delgroup", s.Path)
		}
		gid := strconv.Itoa(s.GID)
		if has("groupadd") {
			return sh("groupadd", "--system", "-g", gid, s.Path)
		}
		return sh("addgroup", "-S", "-g", gid, s.Path)
	}
	if del {
		u, err := lookup(s.Path)
		var missing user.UnknownUserError
		if errors.As(err, &missing) {
			return nil
		}
		if err != nil {
			return err
		}
		if u.Uid != strconv.Itoa(s.UID) || (s.Source != "" && (u.Gid != strconv.Itoa(s.GID) || u.Name != s.Source)) {
			return fmt.Errorf("unrelated account %s", s.Path)
		}
		if has("userdel") {
			return sh("userdel", s.Path)
		}
		return sh("deluser", s.Path)
	}
	uid := strconv.Itoa(s.UID)
	if has("useradd") {
		return sh("useradd", "--system", "-u", uid, "-g", s.Path, "-c", s.Source, "-M", "-d", "/nonexistent", "-s", "/usr/sbin/nologin", s.Path)
	}
	return sh("adduser", "-S", "-D", "-H", "-u", uid, "-G", s.Path, "-g", s.Source, "-h", "/nonexistent", "-s", "/sbin/nologin", s.Path)
}
