package main

// The numbers Hunt shows for a machine, against answers worked out by hand.

import (
	"encoding/json"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestCPUTicks(t *testing.T) {
	// user nice system idle iowait irq softirq steal guest guest_nice: guest is part of user
	a, ok := cpuTicks("cpu  100 0 50 800 50 0 0 0 40 0\ncpu0 1 1 1 1")
	if !ok || a != [2]uint64{150, 1000} {
		t.Fatal(a, ok)
	}
	b, _ := cpuTicks("cpu  130 5 60 850 50 1 2 2 40 0")
	if b != [2]uint64{200, 1100} || cpuUsage(b, a) != 50 {
		t.Fatal(b, cpuUsage(b, a))
	}
	// steal moved back while idle moved on; and all counters started over
	for _, stat := range []string{"cpu  129 0 50 900 50 0 0 0", "cpu  1 0 1 8 0 0 0 0"} {
		cur, _ := cpuTicks(stat)
		if got := cpuUsage(cur, b); got != 0 {
			t.Fatalf("%s: %v", stat, got)
		}
	}
	if _, ok := cpuTicks(""); ok {
		t.Fatal("no /proc/stat")
	}
}

func TestMeminfo(t *testing.T) {
	const swap = "SwapTotal: 1000 kB\nSwapFree: 250 kB\n"
	for name, tc := range map[string]struct {
		file                       string
		used, available, swap, all uint64
	}{
		"available":       {"MemTotal: 8000 kB\nMemFree: 500 kB\nMemAvailable: 6000 kB\nBuffers: 100 kB\nCached: 5000 kB\nSReclaimable: 300 kB\n" + swap, 2000, 6000, 750, 8000},
		"before 3.14":     {"MemTotal: 8000 kB\nMemFree: 500 kB\nBuffers: 100 kB\nCached: 5000 kB\nSReclaimable: 300 kB\nShmem: 400 kB\n" + swap, 2500, 5500, 750, 8000},
		"container limit": {"MemTotal: 2000 kB\nMemFree: 500 kB\nMemAvailable: 6000 kB\nSwapTotal: 0 kB\nSwapFree: 90 kB\n", 0, 2000, 0, 2000},
	} {
		path := filepath.Join(t.TempDir(), "meminfo")
		if err := os.WriteFile(path, []byte(tc.file), 0600); err != nil {
			t.Fatal(err)
		}
		m, err := readMeminfo(path)
		if err != nil || m.Used != tc.used*1024 || m.Available != tc.available*1024 || m.SwapUsed != tc.swap*1024 || m.Total != tc.all*1024 {
			t.Errorf("%s: %+v %v", name, m, err)
		}
	}
	if _, err := readMeminfo(filepath.Join(t.TempDir(), "gone")); err == nil {
		t.Error("a missing file reads as a machine without memory")
	}
}

func TestMountPath(t *testing.T) {
	for in, want := range map[string]string{"/": "/", `/mnt/my\040disk`: "/mnt/my disk", `/mnt/a\134040b`: `/mnt/a\040b`} {
		if got := mountPath(in); got != want {
			t.Errorf("%s: %q", in, got)
		}
	}
}

func TestNetworkRates(t *testing.T) {
	c := NewCollector()
	rates := func(rx, tx uint64, secs, wantRX, wantTX float64) {
		t.Helper()
		if gotRX, gotTX := c.netRates("eth0", rx, tx, secs); gotRX != wantRX || gotTX != wantTX {
			t.Fatal(gotRX, gotTX)
		}
	}
	rates(9_000_000_000, 5_000, 3, 0, 0) // plugged in between two readings, with days of traffic counted
	rates(9_000_006_000, 8_000, 3, 2000, 1000)
	rates(9_000_006_500, 8_100, 0.5, 1000, 200) // polls are never evenly spaced
	rates(300, 8_200, 1, 0, 100)                // reset
}

func TestTrafficIsCountedOnce(t *testing.T) {
	root := t.TempDir()
	for name, spec := range map[string]string{"eth0": "device br0", "br0": "", "wg0": "", "eth1": "device", "vf0": "device eth1", "lone": ""} {
		dir := filepath.Join(root, name)
		os.MkdirAll(dir, 0700)
		hardware, master, _ := strings.Cut(spec, " ")
		if hardware != "" {
			os.Mkdir(filepath.Join(dir, "device"), 0700)
		}
		if master != "" {
			os.Symlink("../"+master, filepath.Join(dir, "master"))
		}
	}
	check := func(want string, names ...string) {
		t.Helper()
		var list []Iface
		for _, n := range names {
			list = append(list, Iface{Name: n, Virtual: virtualLink(root, n)})
		}
		var got []string
		for _, i := range markVirtual(list) {
			if !i.Virtual {
				got = append(got, i.Name)
			}
		}
		if strings.Join(got, " ") != want {
			t.Errorf("%v counted %v, want %s", names, got, want)
		}
	}
	check("eth0", "eth0", "br0", "wg0")
	check("eth1", "eth1", "vf0")
	check("lone", "lone") // a container's own link

	busy := func(name string, virtual bool, rx float64) Iface {
		return Iface{Name: name, Virtual: virtual, RX: rx}
	}
	for want, list := range map[string][]Iface{
		"eth0 ppp0":      {busy("eth0", false, 0), busy("ppp0", true, 50), busy("wg0", true, 40)}, // serial modem, cable out
		"ppp0":           {busy("ppp0", true, 50), busy("wg0", true, 40)},                         // and no card at all
		"eth0":           {busy("eth0", false, 60), busy("ppp0", true, 50)},                       // PPPoE, or a VPN
		"eth0 ppp0 wg0 ": {busy("eth0", true, 60), busy("ppp0", true, 50), busy("wg0", true, 1)},  // a container: as before
	} {
		got := ""
		for _, i := range markVirtual(list) {
			if !i.Virtual {
				got += i.Name + " "
			}
		}
		if strings.TrimSpace(got) != strings.TrimSpace(want) {
			t.Errorf("counted %s, want %s", got, want)
		}
	}
}

func TestLongLines(t *testing.T) {
	path := filepath.Join(t.TempDir(), "stat")
	os.WriteFile(path, []byte("cpu 1\nintr 9"+strings.Repeat(" 0", 100_000)+"\nbtime 1700000000\n"), 0600)
	if got := kv(path, " ")["btime"]; got != "1700000000" {
		t.Fatal(got)
	}
}

func TestTheFirstAnswerHasRates(t *testing.T) {
	c := NewCollector()
	var cpu, sys uint64
	c.docker.client = &http.Client{Transport: fixtureTransport(func(r *http.Request) (*http.Response, error) {
		body := `[{"Id":"123456789abc","State":"running"}]`
		if strings.HasSuffix(r.URL.Path, "/stats") {
			cpu, sys = cpu+50, sys+400 // half a core of four
			b, _ := json.Marshal(map[string]any{"cpu_stats": map[string]any{"cpu_usage": map[string]any{"total_usage": cpu}, "system_cpu_usage": sys, "online_cpus": 4}})
			body = string(b)
		} else if r.URL.Path == "/system/df" {
			body = "{}"
		}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(body))}, nil
	})}
	snapshot := func() float64 { return c.Snapshot(Scope{Containers: true}).Containers[0].CPU }
	if got := snapshot(); got != 50 {
		t.Fatal("just started:", got)
	}
	reads := cpu
	if got := snapshot(); got != 50 || cpu != reads+50 {
		t.Fatal("a fresh reading needs no second one:", got, cpu)
	}
	c.prevAt = time.Now().Add(-time.Hour)
	if snapshot(); cpu != reads+150 {
		t.Fatal("an hour old:", cpu)
	}
}

func TestUptimeFollowsTheClock(t *testing.T) {
	c := NewCollector()
	c.host = &Host{BootTime: 1, Cores: 1} // read before the clock was set
	s := c.Snapshot(Scope{System: true})
	if s.Uptime != s.At-s.Host.BootTime || s.Host.BootTime != bootTime() || s.Host.BootTime < 1_000_000_000 {
		t.Fatal(s.Uptime, s.Host.BootTime)
	}
}
