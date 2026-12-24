package main

// What a snapshot holds. Nothing runs in the background: rates (CPU %, network speed) come
// from the difference with the previous request, so an agent nobody asks costs nothing.

import (
	"cmp"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"net"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

type Host struct {
	Hostname  string `json:"hostname"`
	OS        string `json:"os"`       // linux, darwin
	Distro    string `json:"distro"`   // "Ubuntu 24.04.1 LTS", "macOS 15.2"
	DistroID  string `json:"distroId"` // ubuntu, debian, fedora, alpine, arch, macos
	Kernel    string `json:"kernel"`
	Arch      string `json:"arch"`
	CPUModel  string `json:"cpuModel"`
	Cores     int    `json:"cores"`
	MemTotal  uint64 `json:"memTotal"`
	BootTime  int64  `json:"bootTime"`  // unix seconds
	Virt      string `json:"virt"`      // bare, vm, container
	Model     string `json:"model"`     // hardware model when known
	MachineID string `json:"machineId"` // salted hash: tells machines apart without exposing the id
}

type CPU struct {
	Usage float64    `json:"usage"` // % of all cores
	Load  [3]float64 `json:"load"`
}

type Mem struct {
	Total     uint64  `json:"total"`
	Used      uint64  `json:"used"`
	Cache     *uint64 `json:"cache,omitempty"`
	Available uint64  `json:"available"`
	SwapTotal uint64  `json:"swapTotal"`
	SwapUsed  uint64  `json:"swapUsed"`
}

type Disk struct {
	Mount string `json:"mount"`
	FS    string `json:"fs"`
	Total uint64 `json:"total"`
	Used  uint64 `json:"used"`
}

type Iface struct {
	Name  string   `json:"name"`
	RX    float64  `json:"rx"` // bytes/s
	TX    float64  `json:"tx"`
	Addrs []string `json:"addrs"`

	Virtual bool `json:"virtual,omitempty"` // its traffic is already counted on another interface here
}

type Proc struct {
	PPID  int     `json:"ppid,omitempty"`
	Start int64   `json:"start,omitempty"`
	PID   int     `json:"pid"`
	Name  string  `json:"name"`
	User  string  `json:"user"`
	CPU   float64 `json:"cpu"` // % of one core
	Mem   uint64  `json:"mem"` // bytes resident
}

type Port struct {
	Unit  string  `json:"unit,omitempty"`
	Start int64   `json:"start,omitempty"`
	CPU   float64 `json:"cpu,omitempty"`
	Mem   uint64  `json:"mem,omitempty"`
	Addr  string  `json:"addr,omitempty"`
	User  string  `json:"user,omitempty"`
	Port  int     `json:"port"`
	Proto string  `json:"proto"`
	PID   int     `json:"pid,omitempty"`
	Name  string  `json:"name,omitempty"`
}

type Snapshot struct {
	LegacyInstall bool `json:"legacyInstall,omitempty"`

	Updater    bool        `json:"updater"`
	PidStart   bool        `json:"pidStart"` // process actions take "pid:start"
	Services   []Service   `json:"services,omitempty"`
	DiskIO     *DiskIO     `json:"diskIO,omitempty"`
	DockerDisk *DockerDisk `json:"dockerDisk,omitempty"`
	Version    string      `json:"version"`
	Binary     string      `json:"binary"`
	At         int64       `json:"at"`
	Uptime     int64       `json:"uptime"`
	Scope      Scope       `json:"scope"`
	Host       *Host       `json:"host,omitempty"`
	CPU        *CPU        `json:"cpu,omitempty"`
	Mem        *Mem        `json:"mem,omitempty"`
	Disks      []Disk      `json:"disks,omitempty"`
	Net        []Iface     `json:"net,omitempty"`
	Processes  []Proc      `json:"processes,omitempty"`
	Ports      []Port      `json:"ports,omitempty"`
	Containers []Container `json:"containers,omitempty"`
	Errors     []string    `json:"errors,omitempty"` // what couldn't be read, for doctor and the master
}

type Collector struct {
	prevDisk    diskCounts
	prevService map[string]uint64
	mu          sync.Mutex
	prevAt      time.Time
	prevCPU     [2]uint64 // busy, total ticks
	prevTicks   [4]uint32 // macOS's raw counters
	prevNet     map[string][2]uint64
	prevProc    map[int]uint64 // pid -> cpu ticks
	host        *Host
	docker      *Docker
	parts       stuckReads
	mounts      stuckReads
}

func NewCollector() *Collector {
	return &Collector{prevNet: map[string][2]uint64{}, prevProc: map[int]uint64{}, docker: NewDocker()}
}

// Rates need an earlier reading. After a start or a long silence the first answer would say 0,
// or call the average of all that time "now", so take that reading here.
const (
	staleAfter = 2 * time.Minute
	rateGap    = 500 * time.Millisecond
)

func (c *Collector) Snapshot(s Scope) *Snapshot {
	c.mu.Lock()
	defer c.mu.Unlock()
	if time.Since(c.prevAt) > staleAfter {
		first := s
		first.Ports = false
		c.read(first)
		time.Sleep(rateGap)
	}
	return c.read(s)
}

// Every part that reads other processes, disks or commands has a deadline, so none can keep the lock.
// Docker's own calls have theirs.
func (c *Collector) read(s Scope) *Snapshot {
	now := time.Now()
	secs := now.Sub(c.prevAt).Seconds()
	if c.prevAt.IsZero() || secs <= 0 {
		secs = 0 // first call: no rates yet
	}
	snap := &Snapshot{Version: version, PidStart: true, At: now.Unix(), Scope: s}
	fail := func(what string, err error) {
		if err != nil {
			snap.Errors = append(snap.Errors, what+": "+err.Error())
		}
	}
	if s.System {
		var err error
		if c.host == nil {
			c.host, err = within(&c.parts, "host", partWait, func() (*Host, error) { return hostInfo(), nil })
			fail("host", err)
		}
		if c.host != nil {
			host := *c.host // the last answer may still be on its way out
			host.BootTime = bootTime()
			snap.Host = &host
			snap.Uptime = now.Unix() - host.BootTime
		}
		snap.CPU, err = within(&c.parts, "cpu", partWait, func() (*CPU, error) { return c.cpu(secs) })
		fail("cpu", err)
		snap.Mem, err = within(&c.parts, "memory", partWait, memory)
		fail("memory", err)
		snap.Disks, err = within(&c.parts, "disks", partWait, c.disks)
		fail("disks", err)
		snap.Net, err = within(&c.parts, "network", partWait, func() ([]Iface, error) { return c.network(secs) })
		fail("network", err)
		counts, err := within(&c.parts, "diskIO", partWait, machineDiskCounts)
		snap.DiskIO = c.diskRates(counts, secs)
		fail("diskIO", err)
	}
	if s.Processes {
		var err error
		snap.Processes, err = within(&c.parts, "processes", partWait, func() ([]Proc, error) { return c.processes(secs) })
		fail("processes", err)
		if runtime.GOOS == "linux" {
			snap.Services, err = within(&c.parts, "services", partWait, func() ([]Service, error) { return c.services("/sys/fs/cgroup/system.slice", secs) })
			fail("services", err)
		}
	}
	if s.Ports {
		var err error
		snap.Ports, err = within(&c.parts, "ports", partWait, ports)
		fail("ports", err)
	}
	setPortUsage(snap.Ports, snap.Processes)
	sort.Slice(snap.Ports, func(i, j int) bool {
		a, b := snap.Ports[i], snap.Ports[j]
		return cmp.Or(cmp.Compare(a.Port, b.Port), cmp.Compare(a.Proto, b.Proto), cmp.Compare(a.Addr, b.Addr), cmp.Compare(a.PID, b.PID),
			cmp.Compare(a.User, b.User), cmp.Compare(a.Unit, b.Unit), cmp.Compare(a.Name, b.Name)) < 0
	})
	snap.Processes = topProcs(snap.Processes, 20)
	if s.Containers {
		var err error
		snap.Containers, err = c.docker.Containers()
		fail("containers", err)
		if err == nil {
			snap.DockerDisk, err = c.docker.diskUsage()
			fail("dockerDisk", err)
		}
	}
	c.prevAt = now
	return snap
}

// rate turns two counter readings into a per-second value; counters that reset read as 0
func rate(cur, prev uint64, secs float64) float64 {
	if secs <= 0 || cur < prev {
		return 0
	}
	return float64(cur-prev) / secs
}

func setPortUsage(ports []Port, procs []Proc) {
	if len(procs) == 0 || len(ports) == 0 {
		return
	}
	owners := make(map[int]int)
	for _, port := range ports {
		if port.PID > 0 {
			owners[port.PID] = -1
		}
	}
	for i, p := range procs {
		if _, ok := owners[p.PID]; ok {
			owners[p.PID] = i
		}
	}
	for i, port := range ports {
		if n, ok := owners[port.PID]; ok && n >= 0 {
			ports[i].Start = procs[n].Start
			ports[i].CPU, ports[i].Mem = procs[n].CPU, procs[n].Mem
		}
	}
}

func topProcs(list []Proc, n int) []Proc {
	sort.Slice(list, func(i, j int) bool {
		if list[i].CPU != list[j].CPU {
			return list[i].CPU > list[j].CPU
		}
		return list[i].Mem > list[j].Mem
	})
	if len(list) <= n {
		return list
	}
	byMem := append([]Proc(nil), list...)
	sort.SliceStable(byMem, func(i, j int) bool { return byMem[i].Mem > byMem[j].Mem })
	heavy := map[int]bool{}
	for _, p := range byMem[:n] {
		heavy[p.PID] = true
	}
	top := list[:n]
	for _, p := range list[n:] {
		if heavy[p.PID] || codingAgents[p.Name] {
			top = append(top, p)
		}
	}
	return top
}

var codingAgents = map[string]bool{"claude": true, "codex": true, "gemini": true, "aider": true, "opencode": true, "amp": true, "cursor-agent": true}

// machineID hashes the OS's stable id with a fixed salt: the master can tell two machines
// apart (or spot a reinstall) without learning the raw id.
func machineID(raw string) string {
	if raw == "" {
		raw, _ = os.Hostname()
	}
	h := sha256.Sum256([]byte(machineDomain + raw))
	return hex.EncodeToString(h[:8])
}

func baseHost() *Host {
	h, _ := os.Hostname()
	return &Host{Hostname: h, OS: runtime.GOOS, Arch: runtime.GOARCH, Cores: runtime.NumCPU()}
}

func addrsOf(name string) []string {
	i, err := net.InterfaceByName(name)
	if err != nil {
		return nil
	}
	a, _ := i.Addrs()
	out := []string{}
	for _, x := range a {
		if ip, ok := x.(*net.IPNet); ok && runtime.GOOS == "darwin" && ip.IP.IsLinkLocalUnicast() {
			continue
		}
		out = append(out, x.String())
	}
	return out
}

var versionName = regexp.MustCompile(`^[0-9]+(\.[0-9]+)+$`)

func procName(name, command string) string {
	path, _, _ := strings.Cut(command, "\x00")
	if versionName.MatchString(filepath.Base(path)) && strings.EqualFold(filepath.Base(filepath.Dir(filepath.Dir(path))), "claude") {
		return "claude"
	}
	return name
}

func diskUsage(blocks, available, size uint64) (uint64, uint64) {
	return blocks * size, (blocks - min(available, blocks)) * size
}

func passwdNames(data string) map[string]string {
	names := map[string]string{}
	for _, line := range strings.Split(data, "\n") {
		f := strings.SplitN(line, ":", 4)
		if len(f) == 4 {
			names[f[2]] = f[0]
		}
	}
	return names
}

func tcpListeners(data string, users map[string]string, sockets map[string]Port) {
	for _, line := range strings.Split(data, "\n") {
		p := strings.Fields(line)
		if len(p) < 10 || p[3] != "0A" {
			continue
		}
		addrHex, hexPort, _ := strings.Cut(p[1], ":")
		port, err := strconv.ParseUint(hexPort, 16, 16)
		if err != nil {
			continue
		}
		ip, err := hex.DecodeString(addrHex)
		if err != nil || (len(ip) != net.IPv4len && len(ip) != net.IPv6len) {
			continue
		}
		for i := 0; i < len(ip); i += 4 { // /proc prints each 32-bit word in host byte order
			binary.BigEndian.PutUint32(ip[i:], binary.NativeEndian.Uint32(ip[i:]))
		}
		user := users[p[7]]
		if user == "" {
			user = p[7]
		}
		addr := ""
		if !net.IP(ip).IsUnspecified() {
			addr = net.IP(ip).String()
		}
		sockets[p[9]] = Port{Port: int(port), Proto: "tcp", User: user, Addr: addr}
	}
}

func uniqueListeners(inodes map[string]Port) []Port {
	seen := map[Port]bool{}
	var out []Port
	for _, p := range inodes {
		if !seen[p] {
			out = append(out, p)
			seen[p] = true
		}
	}
	return out
}

func lsofListeners(data string, command func(int) string) []Port {
	var out []Port
	seen := map[Port]bool{}
	var pid int
	var name, user string
	for _, l := range strings.Split(data, "\n") {
		if l == "" {
			continue
		}
		switch l[0] {
		case 'p':
			pid, _ = strconv.Atoi(l[1:])
			user = ""
		case 'L':
			user = l[1:]
		case 'c':
			name = l[1:]
			if versionName.MatchString(name) {
				name = procName(name, command(pid))
			}
		case 'n':
			addr, number, err := net.SplitHostPort(l[1:])
			if err != nil {
				continue
			}
			if addr == "*" {
				addr = ""
			}
			port, _ := strconv.Atoi(number)
			p := Port{Port: port, Proto: "tcp", PID: pid, Name: name, User: user, Addr: addr}
			if port > 0 && !seen[p] {
				seen[p] = true
				out = append(out, p)
			}
		}
	}
	return out
}
