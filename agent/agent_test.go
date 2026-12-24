package main

import (
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// an agent on a free port with a fresh identity, and a master key it trusts
func startAgent(t *testing.T, scope Scope) (addr string, master tls.Certificate, a *Agent, token string) {
	t.Helper()
	dir := t.TempDir()
	master, err := loadOrCreateIdentity(filepath.Join(dir, "master"))
	if err != nil {
		t.Fatal(err)
	}
	p := Paths{Config: filepath.Join(dir, "config.json"), State: filepath.Join(dir, "state")}
	cert, err := loadOrCreateIdentity(p.State)
	if err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr = ln.Addr().String()
	ln.Close()
	token = newToken()
	_ = savePairing(p.State, &Pairing{Token: token, Expires: time.Now().Add(time.Hour)})
	cfg := &Config{Listen: addr, MasterFP: fingerprint(master.Certificate[0]), Networks: "private", Scope: scope}
	a = &Agent{cfg: cfg, p: p, cert: cert, agentFP: fingerprint(cert.Certificate[0]), collect: NewCollector(), started: time.Now()}
	go a.Serve()
	for i := 0; i < 50; i++ {
		if c, err := net.Dial("tcp", addr); err == nil {
			c.Close()
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	return
}

func client(cert *tls.Certificate) *http.Client {
	cfg := &tls.Config{InsecureSkipVerify: true} // the test checks the agent's key by hand below
	if cert != nil {
		cfg.Certificates = []tls.Certificate{*cert}
	}
	return &http.Client{Timeout: 5 * time.Second, Transport: &http.Transport{TLSClientConfig: cfg}}
}

func TestOnlyThePinnedMasterGetsIn(t *testing.T) {
	addr, master, _, _ := startAgent(t, RecommendedScope())
	if _, err := client(nil).Get("https://" + addr + "/v1/info"); err == nil {
		t.Fatal("a client without a certificate got in")
	}
	stranger, _ := loadOrCreateIdentity(t.TempDir())
	if _, err := client(&stranger).Get("https://" + addr + "/v1/info"); err == nil {
		t.Fatal("a client with an unknown certificate got in")
	}
	r, err := client(&master).Get("https://" + addr + "/v1/info")
	if err != nil || r.StatusCode != 200 {
		t.Fatalf("the master was refused: %v", err)
	}
}

func TestPairingProvesTheTokenOnce(t *testing.T) {
	addr, master, a, token := startAgent(t, RecommendedScope())
	c := client(&master)
	pair := func(hint string) (*http.Response, map[string]string) {
		r, err := c.Post("https://"+addr+"/v1/pair", "application/json", strings.NewReader(`{"tokenHint":"`+hint+`"}`))
		if err != nil {
			t.Fatal(err)
		}
		var m map[string]string
		_ = json.NewDecoder(r.Body).Decode(&m)
		return r, m
	}
	if r, _ := pair("00000000"); r.StatusCode != 403 {
		t.Fatalf("a wrong token hint got %d", r.StatusCode)
	}
	r, m := pair(token[:8])
	if r.StatusCode != 200 {
		t.Fatalf("pairing failed: %v", m)
	}
	// the master checks the proof against the key it actually saw in the handshake
	seen := fingerprint(r.TLS.PeerCertificates[0].Raw)
	if seen != a.agentFP || m["proof"] != pairProof(token, seen, fingerprint(master.Certificate[0])) {
		t.Fatal("the proof doesn't bind the agent's key")
	}
	if r, _ := pair(token[:8]); r.StatusCode != 409 {
		t.Fatalf("a second pairing got %d", r.StatusCode)
	}
	if loadPairing(a.p.State).Token != "" {
		t.Fatal("the token was kept after pairing")
	}
}

func TestScopeLimitsTheSnapshot(t *testing.T) {
	addr, master, _, _ := startAgent(t, Scope{System: true})
	r, err := client(&master).Get("https://" + addr + "/v1/snapshot")
	if err != nil {
		t.Fatal(err)
	}
	b, _ := io.ReadAll(r.Body)
	var s map[string]any
	_ = json.Unmarshal(b, &s)
	for _, k := range []string{"processes", "ports", "containers"} {
		if _, ok := s[k]; ok {
			t.Errorf("%s was shared outside the scope", k)
		}
	}
	if s["host"] == nil || s["mem"] == nil {
		t.Errorf("system wasn't shared: %s", b)
	}
}

func TestPrivateNetworksOnly(t *testing.T) {
	for ip, want := range map[string]bool{"192.168.1.5": true, "10.2.3.4": true, "100.101.7.23": true, "172.20.0.1": true, "fe80::1": true,
		"8.8.8.8": false, "100.128.0.1": false, "172.32.0.1": false, "2001:4860::1": false} {
		if got := allowedIP(net.ParseIP(ip), "private"); got != want {
			t.Errorf("%s: got %v", ip, got)
		}
	}
}

func TestUpdatesNeedAValidSignature(t *testing.T) {
	pub, priv, _ := ed25519.GenerateKey(rand.Reader)
	key := base64.StdEncoding.EncodeToString(pub)
	body := []byte(`{"version":"9.9.9","expires":"` + time.Now().Add(time.Hour).Format(time.RFC3339) + `","assets":{}}`)
	sig := []byte(base64.StdEncoding.EncodeToString(ed25519.Sign(priv, body)))
	if _, err := verifyManifest(body, sig, key); err != nil {
		t.Fatalf("a good manifest failed: %v", err)
	}
	tampered := []byte(strings.Replace(string(body), "9.9.9", "9.9.8", 1))
	if _, err := verifyManifest(tampered, sig, key); err == nil {
		t.Fatal("a tampered manifest passed")
	}
	if _, err := verifyManifest(body, sig, ""); err == nil {
		t.Fatal("a build without a release key accepted an update")
	}
	old := []byte(`{"version":"9.9.9","expires":"2020-01-01T00:00:00Z","assets":{}}`)
	if _, err := verifyManifest(old, []byte(base64.StdEncoding.EncodeToString(ed25519.Sign(priv, old))), key); err == nil {
		t.Fatal("an expired manifest passed")
	}
	if !newer("1.10.0", "1.9.3") || newer("1.2.0", "1.2.0") || newer("0.9", "1.0") {
		t.Fatal("version order is wrong")
	}
}

func TestCommandHint(t *testing.T) {
	t.Setenv("HUNT_AGENT_HOME", "")
	if got := defaultPaths().commandHint("pair"); got != "sudo '/usr/local/bin/hunt-agent' pair" {
		t.Fatalf("system pairing hint: %s", got)
	}

	home := filepath.Join(t.TempDir(), "Hunt's $trial")
	cwd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	rel, err := filepath.Rel(cwd, home)
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("HUNT_AGENT_HOME", rel)
	if err := os.Mkdir(home, 0o700); err != nil {
		t.Fatal(err)
	}
	p := paths()
	script := "#!/bin/sh\nprintf '%s\\n' \"$HUNT_AGENT_HOME\" \"$0\" \"$@\"\n"
	if err := os.WriteFile(p.Bin, []byte(script), 0o700); err != nil {
		t.Fatal(err)
	}
	hint := p.commandHint("doctor --fix")
	t.Setenv("HUNT_AGENT_HOME", "")
	cmd := exec.Command("sh", "-c", hint)
	cmd.Dir = t.TempDir()
	out, err := cmd.CombinedOutput()
	if err != nil || string(out) != home+"\n"+filepath.Join(home, "hunt-agent")+"\ndoctor\n--fix\n" {
		t.Fatalf("trial doctor hint: %q, %v", out, err)
	}
}

func TestMain(m *testing.M) {
	os.Setenv("HUNT_AGENT_HOME", os.TempDir())
	os.Exit(m.Run())
}

func TestActionsNeedAFreshSignatureForThisAgent(t *testing.T) {
	priv, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	der, _ := x509.MarshalPKIXPublicKey(&priv.PublicKey)
	key := base64.StdEncoding.EncodeToString(der)
	now := time.Now()
	action := "process-stop"
	signed := func(fp, target string, exp time.Time) *ActionReq {
		n := make([]byte, 16)
		rand.Read(n)
		r := &ActionReq{Action: action, Target: target, Nonce: hex.EncodeToString(n), Expires: exp.Unix()}
		h := sha256.Sum256(actionMessage(fp, r))
		sig, _ := ecdsa.SignASN1(rand.Reader, priv, h[:])
		r.Sig = base64.StdEncoding.EncodeToString(sig)
		return r
	}
	for _, name := range []string{"process-hup", "docker-prune-images", "docker-prune-dangling", "docker-prune-build", "docker-prune-containers"} {
		action = name
		target := ""
		if action == "process-hup" {
			target = "123"
		}
		req := signed("agentA", target, now.Add(time.Minute))
		if verifyAction(key, "agentB", req, now) == nil || verifyAction(key, "agentA", req, now) != nil || verifyAction(key, "agentA", req, now) == nil {
			t.Fatal(name)
		}
	}
	action = "process-stop"
	good := signed("agentA", "123", now.Add(30*time.Second))
	if err := verifyAction(key, "agentA", good, now); err != nil {
		t.Fatalf("a good action was refused: %v", err)
	}
	if verifyAction(key, "agentA", good, now) == nil {
		t.Fatal("a replayed action passed")
	}
	if verifyAction(key, "agentB", signed("agentA", "123", now.Add(30*time.Second)), now) == nil {
		t.Fatal("an action signed for another machine passed")
	}
	moved := signed("agentA", "123", now.Add(30*time.Second))
	moved.Target = "1"
	if verifyAction(key, "agentA", moved, now) == nil {
		t.Fatal("an action with a swapped target passed")
	}
	if verifyAction(key, "agentA", signed("agentA", "123", now.Add(-time.Second)), now) == nil {
		t.Fatal("an expired action passed")
	}
	if verifyAction(key, "agentA", signed("agentA", "123", now.Add(10*time.Minute)), now) == nil {
		t.Fatal("an action valid for 10 minutes passed")
	}
	other, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	oder, _ := x509.MarshalPKIXPublicKey(&other.PublicKey)
	if verifyAction(base64.StdEncoding.EncodeToString(oder), "agentA", signed("agentA", "123", now.Add(30*time.Second)), now) == nil {
		t.Fatal("an action signed by another key passed")
	}
	if verifyAction("", "agentA", signed("agentA", "123", now.Add(30*time.Second)), now) == nil {
		t.Fatal("an agent without an action key accepted an action")
	}
}

func TestRootNeverWritesThroughAPlantedLink(t *testing.T) {
	dir := t.TempDir()
	victim := filepath.Join(dir, "sudoers")
	os.WriteFile(victim, []byte("keep"), 0o644)
	state := filepath.Join(dir, "state")
	os.MkdirAll(state, 0o700)
	os.Symlink(victim, filepath.Join(state, "key.pem"))
	os.Symlink(victim, filepath.Join(state, "pairing.json"))
	if _, err := loadOrCreateIdentity(state); err != nil {
		t.Fatal(err)
	}
	if err := writeJSON(filepath.Join(state, "pairing.json"), map[string]int{"x": 1}, 0o600); err != nil {
		t.Fatal(err)
	}
	if b, _ := os.ReadFile(victim); string(b) != "keep" {
		t.Fatalf("written through the link: %q", b)
	}
}

func TestIdleCodingAgentsStayInTheList(t *testing.T) {
	list := []Proc{{PID: 2, Name: "claude"}, {PID: 3, Name: "bash"}, {PID: 4, Name: "nginx", CPU: 9}, {PID: 5, Name: "java", CPU: 5}}
	top := topProcs(list, 2)
	if len(top) != 3 || top[0].PID != 4 || top[1].PID != 5 || top[2].Name != "claude" {
		t.Fatalf("got %+v", top)
	}
}

func TestListenerUsers(t *testing.T) {
	users := passwdNames("root:x:0:0::/:/bin/sh\nsvc:x:101:101::/:/bin/false")
	sockets := map[string]Port{}
	tcpListeners("0: 0100007F:1F90 0:0 0A 0:0 0:0 0 101 0 222\n1: B80D0120000000000000000001000000:0016 0:0 0A 0:0 0:0 0 999 0 333\n2: 0:0001 0:0 01 0:0 0:0 0 0 0 444", users, sockets)
	if len(sockets) != 2 || sockets["222"] != (Port{Port: 8080, Proto: "tcp", User: "svc", Addr: "127.0.0.1"}) || sockets["333"].User != "999" || sockets["333"].Addr != "2001:db8::1" {
		t.Fatal(sockets)
	}
}

func TestDualStackListeners(t *testing.T) {
	sockets := map[string]Port{}
	tcpListeners("0: 00000000:0050 0:0 0A 0:0 0:0 0 101 0 1\n1: 0100007F:0050 0:0 0A 0:0 0:0 0 101 0 2", nil, sockets)
	tcpListeners("0: 00000000000000000000000000000000:0050 0:0 0A 0:0 0:0 0 101 0 3\n1: 00000000000000000000000001000000:0050 0:0 0A 0:0 0:0 0 101 0 4", nil, sockets)
	rows := uniqueListeners(sockets)
	if len(sockets) != 4 || len(rows) != 3 || !slices.Contains(rows, sockets["4"]) || !slices.Contains(rows, sockets["2"]) || !slices.Contains(rows, sockets["1"]) || sockets["1"].Addr != "" || sockets["3"].Addr != "" ||
		sockets["2"].Addr != "127.0.0.1" || sockets["4"].Addr != "::1" {
		t.Fatal(rows)
	}
}

func TestTopMemoryAndCPU(t *testing.T) {
	list := []Proc{{PID: 1, CPU: 9, Mem: 8}, {PID: 2, CPU: 7}, {PID: 3, Mem: 9}, {PID: 4, Name: "claude"}, {PID: 5}}
	got := topProcs(list, 2)
	if len(got) != 4 || got[0].PID != 1 || got[1].PID != 2 || got[2].PID != 3 || got[3].PID != 4 {
		t.Fatal(got)
	}
}

func TestClaudeVersionName(t *testing.T) {
	path := "/home/dev/.local/share/claude/versions/2.1.322"
	for _, cmd := range []string{path, path + "\x00--flag\x00"} {
		if procName("2.1.322", cmd) != "claude" {
			t.Fatal(cmd)
		}
	}
	for _, cmd := range []string{path + "-beta", "/opt/other/versions/2.1.322", "/bin/tool\x00" + path} {
		if procName("other", cmd) != "other" {
			t.Fatal(cmd)
		}
	}
}

func TestDiskAvailable(t *testing.T) {
	total, used := diskUsage(100, 5, 4096)
	if total != 100*4096 || used != 95*4096 || total-used != 5*4096 {
		t.Fatal(total, used)
	}
}

type fixtureTransport func(*http.Request) (*http.Response, error)

func (f fixtureTransport) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestContainerPublishedPorts(t *testing.T) {
	d := NewDocker()
	d.client = &http.Client{Transport: fixtureTransport(func(r *http.Request) (*http.Response, error) {
		body := `[{"Id":"123456789abc","Ports":[{"PrivatePort":80},{"PrivatePort":80,"PublicPort":8080,"Type":"tcp","IP":"192.0.2.1"},{"PublicPort":5353,"Type":"udp"}]}]`
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(body))}, nil
	})}
	list, err := d.Containers()
	if err != nil || len(list) != 1 || len(list[0].Ports) != 2 || list[0].Ports[0] != (publishedPort{"192.0.2.1", 8080, "tcp"}) || list[0].Ports[1] != (publishedPort{"", 5353, "udp"}) {
		t.Fatal(list, err)
	}
}

func TestLsofListenerNamesAndAddresses(t *testing.T) {
	data := "p12\nc2.1.322\nLsvc\nn[::1]:53\nn127.0.0.1:53\np13\ncserver\nn*:80"
	calls := 0
	ports := lsofListeners(data, func(pid int) string {
		calls++
		if pid != 12 {
			t.Fatalf("unexpected ps lookup for %d", pid)
		}
		return "/opt/claude/versions/2.1.322"
	})
	if calls != 1 || len(ports) != 3 || ports[0].Name != "claude" || ports[0].Addr != "::1" || ports[1].Addr != "127.0.0.1" ||
		ports[2].Name != "server" || ports[2].Addr != "" {
		t.Fatal(ports)
	}
}

func TestLoopbackOwnerAndOrder(t *testing.T) {
	for _, pair := range []string{"n127.0.0.1:631\nn[::1]:631", "n[::1]:631\nn127.0.0.1:631"} {
		data := "p12\ncservice\nLsvc\n" + pair + "\nn127.0.0.2:631\np13\ncservice\nLsvc\nn[::1]:631"
		rows := lsofListeners(data, nil)
		if len(rows) != 4 || rows[0].Addr == rows[1].Addr || rows[2].Addr != "127.0.0.2" ||
			rows[3].PID != 13 || rows[3].Addr != "::1" {
			t.Fatal(rows)
		}
	}
}

func TestProcessMetrics(t *testing.T) {
	p, ticks, ok := statProc("13 (a ) b) S 7 0 0 0 0 0 0 0 0 0 19 21 0 0 0 0 0 0 501 0 8", 1000, 4096)
	if !ok || p.Name != "a ) b" || p.PPID != 7 || p.Start != 1005 || p.Mem != 32768 || ticks != 40 {
		t.Fatal(p, ticks)
	}
	c := NewCollector()
	row := "13 7 svc 1-02:03:04 12:34.50 8 /some path/svc"
	got := c.psRows(row, 200000, 100000, 0)
	if len(got) != 1 || got[0].Start != 106216 || got[0].Mem != 8192 || got[0].PPID != 7 || got[0].CPU != 0 {
		t.Fatal(got)
	}
	got = c.psRows(strings.Replace(row, "34.50", "35.00", 1), 200002, 100000, 2)
	if got[0].CPU != 25 {
		t.Fatal(got)
	}
	early := c.psRows("1 0 root 19000-00:00:00 0:00.00 8 /kernel", 1700000000, 1699990000, 0)
	if len(early) != 1 || early[0].Start != 1699990000 {
		t.Fatal(early)
	}
	list := []Proc{{PID: 1, CPU: 4}, {PID: 2, CPU: 1, Mem: 8, Start: 123}, {PID: 3, Mem: 99}}
	ports := []Port{{PID: 2}, {PID: 2}, {PID: 9}, {}}
	setPortUsage(ports, list)
	for i, p := range ports {
		if i < 2 && (p.CPU != 1 || p.Mem != 8 || p.Start != 123) || i >= 2 && (p.CPU != 0 || p.Mem != 0) {
			t.Fatal(ports)
		}
	}
	top := topProcs(list, 1)
	if len(top) != 2 || top[0].PID != 1 || top[1].PID != 3 {
		t.Fatal(top)
	}
}

func TestServiceMetrics(t *testing.T) {
	root := t.TempDir()
	put := func(path, value string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(root, path), []byte(value), 0600); err != nil {
			t.Fatal(err)
		}
	}
	c := NewCollector()
	for _, path := range []string{root, filepath.Join(root, "absent.slice")} {
		if got, err := c.services(path, 0); err != nil || len(got) != 0 {
			t.Fatal(got, err)
		}
	}
	put("cgroup.controllers", "cpu memory pids")
	for _, name := range []string{"a.service", "b.service"} {
		if err := os.Mkdir(filepath.Join(root, name), 0700); err != nil {
			t.Fatal(err)
		}
	}
	put("a.service/pids.current", "2")
	put("b.service/pids.current", "0")
	put("a.service/memory.current", "47")
	put("a.service/cpu.stat", "usage_usec 1000")
	for i, want := range []float64{0, 50} {
		if i == 1 {
			put("a.service/cpu.stat", "usage_usec 1001000")
		}
		got, err := c.services(root, 2)
		if err != nil || len(got) != 1 || got[0] != (Service{"a.service", 47, want, 2}) {
			t.Fatal(got, err)
		}
	}
	put("a.service/memory.current", "invalid")
	if _, err := c.services(root, 1); err == nil {
		t.Fatal("invalid memory counter")
	}
	put("cgroup.controllers", "cpu pids")
	if got, err := c.services(root, 1); err != nil || len(got) != 0 {
		t.Fatal(got, err)
	}

}

func TestMachineDiskMetrics(t *testing.T) {
	var rows []string
	for _, name := range []string{"sda", "sda1", "loop1", "ram0", "dm-1", "nvme0n1", "nvme0n1p1"} {
		rows = append(rows, "8 0 "+name+" 1 0 20 0 1 0 30 0 0 0 0")
	}
	counts := diskStats(strings.Join(rows, "\n"))
	if len(counts) != 2 || counts["sda"] != [2]uint64{10240, 15360} {
		t.Fatal(counts)
	}
	c := NewCollector()
	out := c.diskRates(counts, 1)
	if *out != (DiskIO{}) {
		t.Fatal(out)
	}
	out = c.diskRates(diskCounts{"sda": {11240, 15760}, "sdb": {999, 999}}, 2)
	if *out != (DiskIO{500, 200}) {
		t.Fatal(out)
	}
	path := filepath.Join(t.TempDir(), "diskstats")
	if _, err := readDiskStats(path); !os.IsNotExist(err) {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(rows[1]), 0600); err != nil {
		t.Fatal(err)
	}
	empty, err := readDiskStats(path)
	if err != nil || c.diskRates(empty, 1) != nil {
		t.Fatal(empty, err)
	}
	counts = ioRegistry(`+-o IOBlockStorageDriver <class IOBlockStorageDriver, id 0xabc, registered>
 "Statistics" = {"Bytes (Write)"=62,"Other"=51,"Bytes (Read)"=41}`)
	if counts["0xabc"] != [2]uint64{41, 62} {
		t.Fatal(counts)
	}
}

func TestDockerMetrics(t *testing.T) {
	d := NewDocker()
	state := "exited"
	finishTime := "2020-01-01T00:00:00.123Z"
	inspects := 0
	var calls atomic.Int32
	response := make(chan int, 2)
	d.client = &http.Client{Transport: fixtureTransport(func(r *http.Request) (*http.Response, error) {
		body := ""
		switch r.URL.Path {
		case "/system/df":
			if !slices.Equal(r.URL.Query()["type"], []string{"image", "container", "build-cache"}) {
				t.Error(r.URL.RawQuery)
			}
			calls.Add(1)
			select {
			case status := <-response:
				if status == 409 {
					return &http.Response{StatusCode: status, Body: io.NopCloser(strings.NewReader(`{"message":"a disk usage operation is already running"}`))}, nil
				}
				if status != 200 {
					return &http.Response{StatusCode: status, Body: http.NoBody}, nil
				}
			case <-time.After(2 * time.Second):
				return nil, fmt.Errorf("snapshot blocked on disk refresh")
			}
			body = `{"LayersSize":40,"Images":[{"Id":"used","Size":20},{"Id":"free","Size":32,"SharedSize":7}],"Containers":[{"ImageID":"used","State":"paused","SizeRw":9},{"State":"exited","SizeRw":11}],"BuildCache":[{"Size":4},{"Size":6,"InUse":true}]}`
		case "/containers/json":
			body = `[{"Id":"123456789abc","State":"` + state + `","Created":7}]`
		case "/containers/123456789abc/json":
			inspects++
			body = `{"State":{"FinishedAt":"` + finishTime + `"}}`
		case "/containers/123456789abc/stats":
			body = "{}"
		default:
			t.Errorf("unexpected path %s", r.URL.Path)
		}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(body))}, nil
	})}
	c := NewCollector()
	c.docker = d
	snapshot := func() *Snapshot { return c.Snapshot(Scope{Containers: true}) }
	for i := 0; i < 3; i++ {
		s := snapshot()
		if s.DockerDisk != nil || len(s.Errors) != 0 {
			t.Fatal(s)
		}
	}
	awaitRefresh := func() {
		t.Helper()
		deadline := time.Now().Add(2 * time.Second)
		for time.Now().Before(deadline) {
			d.diskMu.Lock()
			busy := d.diskRefreshing
			d.diskMu.Unlock()
			if !busy {
				return
			}
			time.Sleep(time.Millisecond)
		}
		t.Fatal("disk refresh did not finish")
	}
	response <- 200
	awaitRefresh()
	s := snapshot()
	wantDisk := DockerDisk{diskBucket{40, 25}, diskBucket{20, 11}, diskBucket{10, 4}}
	if s.DockerDisk == nil || *s.DockerDisk != wantDisk || len(s.Errors) != 0 || calls.Load() != 1 {
		t.Fatal(s, calls.Load())
	}
	ageDisk := func(age time.Duration) { d.diskMu.Lock(); d.diskAt = time.Now().Add(-age); d.diskMu.Unlock() }
	ageDisk(9 * time.Minute)
	snapshot()
	d.diskMu.Lock()
	refreshing := d.diskRefreshing
	d.diskMu.Unlock()
	if refreshing {
		t.Fatal("early disk refresh")
	}
	ageDisk(10 * time.Minute)
	if stale := snapshot(); stale.DockerDisk != s.DockerDisk || len(stale.Errors) != 0 {
		t.Fatal(stale)
	}
	response <- 500
	awaitRefresh()
	if failed := snapshot(); failed.DockerDisk != s.DockerDisk || !slices.Equal(failed.Errors, []string{"dockerDisk: docker answered 500"}) || calls.Load() != 2 {
		t.Fatal(failed, calls.Load())
	}
	retry := func(status int) {
		t.Helper()
		ageDisk(59 * time.Second)
		snapshot()
		d.diskMu.Lock()
		busy := d.diskRefreshing
		d.diskMu.Unlock()
		if busy {
			t.Fatal("disk refresh retried before one minute")
		}
		ageDisk(time.Minute)
		snapshot()
		response <- status
		awaitRefresh()
	}
	retry(409)
	if skipped := snapshot(); skipped.DockerDisk != s.DockerDisk || len(skipped.Errors) != 0 || calls.Load() != 3 {
		t.Fatal(skipped)
	}
	retry(200)
	if recovered := snapshot(); recovered.DockerDisk == nil || *recovered.DockerDisk != wantDisk || len(recovered.Errors) != 0 || calls.Load() != 4 {
		t.Fatal(recovered, calls.Load())
	}
	for i, s := range []string{"exited", "exited", "running", "exited"} {
		state = s
		got, err := d.Containers()
		want := int64(1577836800)
		if state == "running" {
			want = 0
		}
		if err != nil || len(got) != 1 || got[0].FinishedAt != want || got[0].Created != 7 || inspects != 1+i/3 {
			t.Fatal(got, err, inspects)
		}
	}
	cached := d.finished["123456789abc"]
	finishTime = "2020-01-01T00:00:01Z"
	for _, age := range []time.Duration{9 * time.Minute, 10 * time.Minute} {
		cached.checked = time.Now().Add(-age)
		d.finished["123456789abc"] = cached
		got, err := d.Containers()
		want := int64(1577836800)
		if age == 10*time.Minute {
			want++
		}
		if err != nil || len(got) != 1 || got[0].FinishedAt != want {
			t.Fatal(got, err)
		}
	}
}

func TestDockerImageTotalFallback(t *testing.T) {
	for _, tc := range []struct {
		json  string
		total int64
	}{
		{`{"Images":[{"Size":12},{"Size":8}]}`, 20},
		{`{"LayersSize":0,"Images":[{"Size":12}]}`, 12}, // older Podman always says 0
	} {
		var df engineDF
		if err := json.Unmarshal([]byte(tc.json), &df); err != nil {
			t.Fatal(err)
		}
		if got := df.summary().Images.Total; got != tc.total {
			t.Fatal(got)
		}
	}

}

func TestPruneReplies(t *testing.T) {
	for action, path := range prunePaths {
		d := NewDocker()
		d.client = &http.Client{Transport: fixtureTransport(func(r *http.Request) (*http.Response, error) {
			if r.Method != "POST" || r.URL.RequestURI() != path {
				t.Error(r.Method, r.URL)
			}
			switch action {
			case "docker-prune-images", "docker-prune-dangling":
				want := `{"dangling":["false"]}`
				if action == "docker-prune-dangling" {
					want = `{"dangling":["true"]}`
				}
				if r.URL.Path != "/images/prune" || r.URL.Query().Get("filters") != want {
					t.Error(r.URL)
				}
			case "docker-prune-build":
				if path != "/build/prune?all=true" {
					t.Error(path)
				}
			case "docker-prune-containers":
				if path != "/containers/prune" {
					t.Error(path)
				}
			default:
				t.Error(action)
			}
			return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(`{"SpaceReclaimed":456}`))}, nil
		})}
		if reply, err := d.prune(path); err != nil || reply != 456 {
			t.Error(reply, err)
		}
	}
}

func TestDoctorChecksExternallySupervisedAgent(t *testing.T) {
	root := t.TempDir()
	p := Paths{filepath.Join(root, "config.json"), filepath.Join(root, "state"), filepath.Join(root, "hunt-agent")}
	// Port zero has no listener: a supervised agent should reach that diagnostic.
	if err := writeJSON(p.Config, &Config{MasterFP: strings.Repeat("a", 64), Listen: ":0", ServiceMode: "unmanaged"}, 0640); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(p.State, 0700); err != nil {
		t.Fatal(err)
	}
	key := filepath.Join(p.State, "key.pem")
	fixtureFile(t, key, "private", 0600)
	if err := savePairing(p.State, &Pairing{Paired: true}); err != nil {
		t.Fatal(err)
	}
	t.Setenv("HUNT_AGENT_HOME", "")
	t.Setenv("PATH", root)
	var report strings.Builder
	if code := diagnose(p, true, false, os.Geteuid(), &report); code != 1 {
		t.Fatalf("expected one listener failure: %s", report.String())
	}
	for _, expected := range []string{"private key permissions", "paired with Hunt", "nothing listening on port 0", "1 problem(s)"} {
		if !strings.Contains(report.String(), expected) {
			t.Fatalf("missing %q: %s", expected, report.String())
		}
	}
}
