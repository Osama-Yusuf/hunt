package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func signedAction(t *testing.T, a *Agent, action, target string) []byte {
	t.Helper()
	priv, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	der, _ := x509.MarshalPKIXPublicKey(&priv.PublicKey)
	a.cfg.ActionKey = base64.StdEncoding.EncodeToString(der)
	n := make([]byte, 16)
	rand.Read(n)
	r := &ActionReq{Action: action, Target: target, Nonce: hex.EncodeToString(n), Expires: time.Now().Add(50 * time.Second).Unix()}
	h := sha256.Sum256(actionMessage(a.agentFP, r))
	sig, _ := ecdsa.SignASN1(rand.Reader, priv, h[:])
	r.Sig = base64.StdEncoding.EncodeToString(sig)
	b, _ := json.Marshal(r)
	return b
}

// fakeDocker answers on a socket with one stack of n containers that each take a while to stop
func fakeDocker(t *testing.T, n int, stop time.Duration) *atomic.Int32 {
	t.Helper()
	dir, err := os.MkdirTemp("", "hd") // t.TempDir is too long for a socket's path
	if err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("unix", filepath.Join(dir, "d"))
	if err != nil {
		t.Fatal(err)
	}
	stopped := &atomic.Int32{}
	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, "/stop") {
			time.Sleep(stop)
			stopped.Add(1)
			w.WriteHeader(204)
		} else if r.URL.Path == "/containers/json" {
			list := []map[string]any{}
			for i := range n {
				list = append(list, map[string]any{"Id": fmt.Sprintf("c%d", i), "Labels": map[string]string{"com.docker.compose.project": "shop"}})
			}
			json.NewEncoder(w).Encode(list)
		} else {
			io.WriteString(w, "{}")
		}
	})}
	go srv.Serve(ln)
	t.Cleanup(func() { srv.Close(); os.RemoveAll(dir) })
	t.Setenv("DOCKER_HOST", "unix://"+filepath.Join(dir, "d"))
	return stopped
}

func postAction(t *testing.T, action, target string) (int, string) {
	t.Helper()
	addr, master, a, _ := startAgent(t, Scope{Containers: true, Actions: true})
	c := client(&master)
	c.Timeout = 70 * time.Second // Hunt's own limit
	r, err := c.Post("https://"+addr+"/v1/action", "application/json", bytes.NewReader(signedAction(t, a, action, target)))
	if err != nil {
		t.Fatal(err)
	}
	defer r.Body.Close()
	b, _ := io.ReadAll(r.Body)
	return r.StatusCode, string(b)
}

func TestASlowStackStopStillGetsItsAnswer(t *testing.T) {
	if testing.Short() {
		t.Skip("takes 32 s: longer than the server's usual write timeout")
	}
	stopped := fakeDocker(t, 2, 16*time.Second)
	if code, body := postAction(t, "stack-stop", "shop"); code != 200 || stopped.Load() != 2 {
		t.Fatal(code, body, stopped.Load())
	}
}

func TestAStackThatOutlastsHuntSaysSoAndCarriesOn(t *testing.T) {
	was := actionWait
	actionWait = 100 * time.Millisecond
	defer func() { actionWait = was }()
	stopped := fakeDocker(t, 3, 200*time.Millisecond)
	if code, body := postAction(t, "stack-stop", "shop"); code != 400 || !strings.Contains(body, "still working on it") {
		t.Fatal(code, body)
	}
	for i := 0; stopped.Load() < 3; i++ {
		if i > 300 {
			t.Fatal("stopped only", stopped.Load())
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func TestASlowContainerStopOutlastsTheDockerClient(t *testing.T) {
	if postTimeout <= actionWait {
		t.Fatal("the Docker call gives up before Hunt does")
	}
}
