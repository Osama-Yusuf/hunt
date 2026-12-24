package main

// Actions: anything that changes the machine. Being Hunt (mutual TLS) is not enough:
// each request also carries a signature from Hunt's Secure Enclave key, which needs
// Touch ID for every single use. So a stolen master key file, or malware on the Mac
// calling Hunt's API, still can't act without a finger on the sensor.
//
// Signed text: actionDomain\n<agent fingerprint>\n<action>\n<target>\n<nonce>\n<expires unix>
// Bound to this agent, one action, one target, used once, valid at most 60 seconds.

import (
	"crypto/ecdsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

type ActionReq struct {
	Action  string `json:"action"`
	Target  string `json:"target"`
	Nonce   string `json:"nonce"`
	Expires int64  `json:"expires"`
	Sig     string `json:"sig"`
}

func actionMessage(agentFP string, r *ActionReq) []byte {
	return []byte(fmt.Sprintf(actionDomain+"\n%s\n%s\n%s\n%s\n%d", agentFP, r.Action, r.Target, r.Nonce, r.Expires))
}

var used = struct {
	sync.Mutex
	m map[string]int64
}{m: map[string]int64{}}

var (
	nonceRe     = regexp.MustCompile(`^[0-9a-f]{32}$`)
	containerRe = regexp.MustCompile(`^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}$`)
)

// verifyAction checks everything except whether the action itself is allowed
func verifyAction(key, agentFP string, r *ActionReq, now time.Time) error {
	pub, err := parseActionKey(key)
	if err != nil {
		return err
	}
	if !nonceRe.MatchString(r.Nonce) {
		return fmt.Errorf("bad nonce")
	}
	if r.Expires < now.Unix() || r.Expires > now.Add(60*time.Second).Unix() {
		return fmt.Errorf("expired, or valid for too long: check both clocks")
	}
	sig, err := base64.StdEncoding.DecodeString(r.Sig)
	if err != nil {
		return fmt.Errorf("bad signature")
	}
	h := sha256.Sum256(actionMessage(agentFP, r))
	if !ecdsa.VerifyASN1(pub, h[:], sig) {
		return fmt.Errorf("bad signature")
	}
	used.Lock()
	defer used.Unlock()
	for n, exp := range used.m {
		if exp < now.Unix() {
			delete(used.m, n)
		}
	}
	if _, seen := used.m[r.Nonce]; seen {
		return fmt.Errorf("already used")
	}
	used.m[r.Nonce] = r.Expires
	return nil
}

func parseActionKey(key string) (*ecdsa.PublicKey, error) {
	der, err := base64.StdEncoding.DecodeString(key)
	if err != nil || key == "" {
		return nil, fmt.Errorf("no action key: actions are off")
	}
	k, err := x509.ParsePKIXPublicKey(der)
	pub, ok := k.(*ecdsa.PublicKey)
	if err != nil || !ok {
		return nil, fmt.Errorf("the action key isn't a P-256 key")
	}
	return pub, nil
}

func (a *Agent) action(w http.ResponseWriter, r *http.Request) {
	var req ActionReq
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4096)).Decode(&req); err != nil {
		reply(w, 400, map[string]string{"error": "bad request"})
		return
	}
	if !a.cfg.Scope.Actions {
		reply(w, 403, map[string]string{"error": "actions aren't allowed on this machine"})
		return
	}
	if err := verifyAction(a.cfg.ActionKey, a.agentFP, &req, time.Now()); err != nil {
		log.Printf("refused %s %s: %v", req.Action, req.Target, err)
		reply(w, 403, map[string]string{"error": "refused: " + err.Error()})
		return
	}
	result := map[string]any{"ok": "true"}
	var err error
	if path, ok := prunePaths[req.Action]; ok {
		if !a.cfg.Scope.Containers || req.Target != "" {
			err = fmt.Errorf("cleanup requires containers scope and an empty target")
		} else {
			_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(postTimeout + 10*time.Second))
			var freed uint64
			freed, err = NewDocker().prune(path)
			result["spaceReclaimed"] = freed
		}
	} else {
		_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(actionWait + 10*time.Second))
		done := make(chan error, 1)
		go func() { done <- a.do(req.Action, req.Target) }()
		select {
		case err = <-done:
		case <-time.After(actionWait):
			err = errStillGoing
			go func() { log.Printf("action %s %s, late: %v", req.Action, req.Target, errOr(<-done, "done")) }()
		}
	}
	log.Printf("action %s %s: %v", req.Action, req.Target, errOr(err, "done")) // the journal is the audit trail
	if err != nil {
		reply(w, 400, map[string]string{"error": err.Error()})
		return
	}
	reply(w, 200, result)
}

// Hunt gives up on the reply after 70 s. A stack that needs longer keeps going here.
var actionWait = 60 * time.Second
var errStillGoing = errors.New("still working on it after a minute: the server carries on, so look again shortly")

func errOr(err error, s string) any {
	if err != nil {
		return err
	}
	return s
}

// Both systems work a start time out from the clock, so two readings can be a second or two apart
func sameStart(a, b int64) bool { return a-b <= 2 && b-a <= 2 }

func (a *Agent) do(action, target string) error {
	switch action {
	case "agent-update":
		if target != "" {
			return fmt.Errorf("update requires an empty target")
		}
		return requestUpdate(a.p.State, updaterInstalled(a.p))
	case "process-stop", "process-kill", "process-hup":
		id, started, hasStart := strings.Cut(target, ":") // an older Hunt sends the pid alone
		pid, err := strconv.ParseInt(id, 10, 32)
		if err != nil || pid <= 1 {
			return fmt.Errorf("bad process id")
		}
		if hasStart {
			start, err := strconv.ParseInt(started, 10, 64)
			if err != nil || start <= 0 {
				return fmt.Errorf("bad process start time")
			}
			if !sameStart(start, procStart(int(pid))) {
				return fmt.Errorf("process %d isn't the one you picked: that one has ended", pid)
			}
		}
		sig := syscall.SIGTERM
		if action == "process-hup" {
			sig = syscall.SIGHUP
		}
		if action == "process-kill" {
			sig = syscall.SIGKILL
		}
		return syscall.Kill(int(pid), sig)
	case "container-stop", "container-start", "container-restart":
		if !a.cfg.Scope.Containers {
			return fmt.Errorf("containers aren't shared on this machine")
		}
		if !containerRe.MatchString(target) {
			return fmt.Errorf("bad container id")
		}
		return NewDocker().post("/containers/"+target+"/"+action[len("container-"):], nil)
	case "stack-stop", "stack-start", "stack-restart":
		// every container of one compose project, by its label; what compose itself would touch
		if !a.cfg.Scope.Containers {
			return fmt.Errorf("containers aren't shared on this machine")
		}
		if !containerRe.MatchString(target) {
			return fmt.Errorf("bad stack name")
		}
		d := NewDocker()
		list, err := d.Containers()
		if err != nil {
			return err
		}
		n := 0
		for _, c := range list {
			if c.Project == target {
				if err := d.post("/containers/"+c.ID+"/"+action[len("stack-"):], nil); err != nil {
					return fmt.Errorf("%s: %v", c.Name, err)
				}
				n++
			}
		}
		if n == 0 {
			return fmt.Errorf("no stack called %s", target)
		}
		return nil
	}
	return fmt.Errorf("unknown action %q", action)
}
