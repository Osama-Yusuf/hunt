package main

import (
	"bufio"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strconv"
	"strings"
)

type DiskIO struct {
	Read  float64 `json:"read,omitempty"`
	Write float64 `json:"write,omitempty"`
}
type Service struct {
	Name string  `json:"name,omitempty"`
	Mem  uint64  `json:"mem,omitempty"`
	CPU  float64 `json:"cpu,omitempty"`
	Pids uint64  `json:"pids,omitempty"`
}

const clkTck = 100 // USER_HZ, 100 on every Linux distro we target

func statProc(stat string, boot int64, page uint64) (Proc, uint64, bool) {
	open, close := strings.IndexByte(stat, '('), strings.LastIndexByte(stat, ')')
	if open < 0 || close < open {
		return Proc{}, 0, false
	}
	f := strings.Fields(stat[close+1:])
	if len(f) < 22 {
		return Proc{}, 0, false
	}
	ppid, e1 := strconv.Atoi(f[1])
	start, e2 := strconv.ParseInt(f[19], 10, 64)
	ut, e3 := strconv.ParseUint(f[11], 10, 64)
	st, e4 := strconv.ParseUint(f[12], 10, 64)
	rss, e5 := strconv.ParseUint(f[21], 10, 64)
	if boot > 0 {
		start = boot + start/clkTck
	} else {
		start = 0
	}
	return Proc{Name: stat[open+1 : close], PPID: ppid, Start: start, Mem: rss * page}, ut + st, e1 == nil && e2 == nil && e3 == nil && e4 == nil && e5 == nil
}

// BSD ps prints [[days-]hours:]minutes:seconds, with hundredths for CPU time.
func psSeconds(v string) (float64, error) {
	days, rest, ok := strings.Cut(v, "-")
	var total float64
	if ok {
		n, err := strconv.Atoi(days)
		if err != nil {
			return 0, err
		}
		total = float64(n) * 86400
		v = rest
	}
	var clock float64
	for _, part := range strings.Split(v, ":") {
		n, err := strconv.ParseFloat(part, 64)
		if err != nil {
			return 0, err
		}
		clock = clock*60 + n
	}
	return total + clock, nil
}

func (c *Collector) psRows(data string, now, boot int64, secs float64) []Proc {
	var out []Proc
	seen := map[int]uint64{}
	for _, line := range strings.Split(data, "\n") {
		f := strings.Fields(line)
		if len(f) < 7 {
			continue
		}
		pid, e1 := strconv.Atoi(f[0])
		ppid, e2 := strconv.Atoi(f[1])
		age, e3 := psSeconds(f[3])
		cpu, e4 := psSeconds(f[4])
		rss, e5 := strconv.ParseUint(f[5], 10, 64)
		if e1 != nil || e2 != nil || e3 != nil || e4 != nil || e5 != nil {
			continue
		}
		path := strings.Join(f[6:], " ")
		ticks := uint64(cpu*100 + 0.5)
		p := Proc{PID: pid, PPID: ppid, Start: max(boot, now-int64(age)), User: f[2], Mem: rss * 1024, Name: procName(filepath.Base(path), path)}
		if prev, ok := c.prevProc[pid]; ok {
			p.CPU = rate(ticks, prev, secs)
		}
		seen[pid] = ticks
		out = append(out, p)
	}
	c.prevProc = seen
	return out
}

func kv(path, sep string) map[string]string {
	m := map[string]string{}
	f, err := os.Open(path)
	if err != nil {
		return m
	}
	defer f.Close()
	sc := bufio.NewScanner(f)
	sc.Buffer(nil, 1<<20) // the intr line of /proc/stat passes the usual 64 KB on big servers
	for sc.Scan() {
		if k, v, ok := strings.Cut(sc.Text(), sep); ok {
			m[strings.TrimSpace(k)] = strings.Trim(strings.TrimSpace(v), `"`)
		}
	}
	return m
}

// busy and total ticks from the first line of /proc/stat
func cpuTicks(stat string) (t [2]uint64, ok bool) {
	line, _, _ := strings.Cut(stat, "\n")
	f := strings.Fields(line)
	if len(f) < 5 || f[0] != "cpu" {
		return t, false
	}
	for i, v := range f[1:min(len(f), 9)] { // user nice system idle iowait irq softirq steal; guest is already in user
		n, _ := strconv.ParseUint(v, 10, 64)
		t[1] += n
		if i != 3 && i != 4 {
			t[0] += n
		}
	}
	return t, true
}

// Steal and iowait can go backwards, and a core that goes offline takes its ticks along.
func cpuUsage(cur, prev [2]uint64) float64 {
	if cur[1] <= prev[1] || cur[0] < prev[0] {
		return 0
	}
	return min(100, float64(cur[0]-prev[0])/float64(cur[1]-prev[1])*100)
}

func readMeminfo(path string) (*Mem, error) {
	m := kv(path, ":")
	parseKB := func(k string) (uint64, error) {
		n, err := strconv.ParseUint(strings.TrimSuffix(m[k], " kB"), 10, 64)
		return n * 1024, err
	}
	kb := func(k string) uint64 { n, _ := parseKB(k); return n }
	if kb("MemTotal") == 0 {
		return nil, fmt.Errorf("no /proc/meminfo")
	}
	out := &Mem{Total: kb("MemTotal"), SwapTotal: kb("SwapTotal")}
	buffers, eb := parseKB("Buffers")
	cached, ec := parseKB("Cached")
	reclaimable, er := parseKB("SReclaimable")
	if eb == nil && ec == nil && er == nil {
		cache := buffers + cached + reclaimable
		out.Cache = &cache
	}
	available, err := parseKB("MemAvailable")
	if err != nil { // before Linux 3.14: what free counted, less shared memory, which can't be dropped
		files := buffers + cached + reclaimable
		available = kb("MemFree") + files - min(files, kb("Shmem"))
	}
	out.Available = min(available, out.Total)
	out.Used = out.Total - out.Available
	out.SwapUsed = out.SwapTotal - min(kb("SwapFree"), out.SwapTotal)
	return out, nil
}

var mountEscapes = strings.NewReplacer(`\040`, " ", `\011`, "\t", `\012`, "\n", `\134`, `\`)

// /proc/mounts writes blanks and backslashes in octal
func mountPath(s string) string { return mountEscapes.Replace(s) }

// An interface seen for the first time has no rate yet: its counter may hold days of traffic.
func (c *Collector) netRates(name string, rx, tx uint64, secs float64) (float64, float64) {
	prev, ok := c.prevNet[name]
	c.prevNet[name] = [2]uint64{rx, tx}
	if !ok {
		return 0, 0
	}
	return rate(rx, prev[0], secs), rate(tx, prev[1], secs)
}

// A bridge, bond, VLAN or tunnel has no hardware behind it, and Azure's fast path is a second
// card under the first: their traffic is already counted on the card that carries it.
func virtualLink(root, name string) bool {
	hardware := func(n string) bool {
		_, err := os.Stat(filepath.Join(root, n, "device"))
		return err == nil
	}
	if !hardware(name) {
		return true
	}
	master, err := os.Readlink(filepath.Join(root, name, "master"))
	return err == nil && hardware(filepath.Base(master))
}

// A serial modem's ppp has no hardware either: it counts while no card (eth0 in a container) could
// be carrying it. In a container nothing has hardware, so everything counts.
func markVirtual(list []Iface) []Iface {
	if !slices.ContainsFunc(list, func(i Iface) bool {
		return (!i.Virtual || strings.HasPrefix(i.Name, "eth")) && i.RX+i.TX > 0
	}) {
		for i := range list {
			if strings.HasPrefix(list[i].Name, "ppp") {
				list[i].Virtual = false
			}
		}
	}
	if !slices.ContainsFunc(list, func(i Iface) bool { return !i.Virtual }) {
		for i := range list {
			list[i].Virtual = false
		}
	}
	return list
}

type diskCounts map[string][2]uint64

var wholeDisk = regexp.MustCompile("^(sd[a-z]+|hd[a-z]+|vd[a-z]+|xvd[a-z]+|nvme[0-9]+n[0-9]+|mmcblk[0-9]+)$")

func readDiskStats(path string) (diskCounts, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	return diskStats(string(data)), nil
}

func diskStats(data string) diskCounts {
	out := diskCounts{}
	for _, l := range strings.Split(data, "\n") {
		f := strings.Fields(l)
		if len(f) < 14 || !wholeDisk.MatchString(f[2]) {
			continue
		}
		r, e := strconv.ParseUint(f[5], 10, 64)
		w, e2 := strconv.ParseUint(f[9], 10, 64)
		if e == nil && e2 == nil {
			out[f[2]] = [2]uint64{r * 512, w * 512}
		}
	}
	return out
}

var ioDriver = regexp.MustCompile(`<class IOBlockStorageDriver, id (0x[0-9a-fA-F]+),`)
var ioBytes = regexp.MustCompile(`"Bytes \((Read|Write)\)"=([0-9]+)`)

func ioRegistry(data string) diskCounts {
	out := diskCounts{}
	id := ""
	for _, line := range strings.Split(data, "\n") {
		if strings.HasPrefix(line, "+-o ") {
			id = ""
			if m := ioDriver.FindStringSubmatch(line); m != nil {
				id = m[1]
			}
		}
		if id == "" || !strings.HasPrefix(strings.TrimSpace(line), `"Statistics" =`) {
			continue
		}
		var pair [2]uint64
		matches := ioBytes.FindAllStringSubmatch(line, -1)
		if len(matches) != 2 {
			continue
		}
		for _, m := range matches {
			i := 0
			if m[1] == "Write" {
				i = 1
			}
			pair[i], _ = strconv.ParseUint(m[2], 10, 64)
		}
		out[id] = pair
	}
	return out
}

func (c *Collector) diskRates(cur diskCounts, secs float64) *DiskIO {
	out := DiskIO{}
	for k, v := range cur {
		if prev, ok := c.prevDisk[k]; ok {
			out.Read += rate(v[0], prev[0], secs)
			out.Write += rate(v[1], prev[1], secs)
		}
	}
	c.prevDisk = cur
	if len(cur) == 0 {
		return nil
	}
	return &out
}

func (c *Collector) services(root string, secs float64) ([]Service, error) {
	controllers, err := os.ReadFile(filepath.Join(root, "cgroup.controllers"))
	if os.IsNotExist(err) || (err == nil && !slices.Contains(strings.Fields(string(controllers)), "memory")) {
		c.prevService = nil
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var out []Service
	seen := map[string]uint64{}
	var readErr error
	err = filepath.WalkDir(root, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			readErr = err
			return nil
		}
		if !d.IsDir() || path == root || strings.HasSuffix(d.Name(), ".slice") {
			return nil
		}
		if !strings.Contains(d.Name(), ".") {
			return filepath.SkipDir
		}
		number := func(file string) (uint64, error) {
			b, e := os.ReadFile(filepath.Join(path, file))
			if e != nil {
				return 0, e
			}
			return strconv.ParseUint(strings.TrimSpace(string(b)), 10, 64)
		}
		pids, e := number("pids.current")
		if os.IsNotExist(e) {
			return filepath.SkipDir
		}
		if e != nil {
			readErr = e
			return filepath.SkipDir
		}
		if pids == 0 {
			return filepath.SkipDir
		}
		mem, e := number("memory.current")
		if os.IsNotExist(e) {
			return filepath.SkipDir
		}
		if e != nil {
			readErr = e
			return filepath.SkipDir
		}
		b, e := os.ReadFile(filepath.Join(path, "cpu.stat"))
		if e != nil {
			readErr = e
			return filepath.SkipDir
		}
		for _, line := range strings.Split(string(b), "\n") {
			f := strings.Fields(line)
			if len(f) != 2 || f[0] != "usage_usec" {
				continue
			}
			ticks, e := strconv.ParseUint(f[1], 10, 64)
			if e != nil {
				break
			}
			s := Service{Name: d.Name(), Pids: pids, Mem: mem}
			if prev, ok := c.prevService[path]; ok {
				s.CPU = rate(ticks, prev, secs) / 10000
			}
			seen[path] = ticks
			out = append(out, s)
			return filepath.SkipDir
		}
		readErr = fmt.Errorf("missing cgroup CPU usage")
		return filepath.SkipDir
	})
	c.prevService = seen
	sort.SliceStable(out, func(i, j int) bool { return out[i].Mem > out[j].Mem })
	heavy := map[string]bool{}
	for _, s := range out[:min(20, len(out))] {
		heavy[s.Name] = true
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].CPU > out[j].CPU })
	top := out[:0]
	for i, s := range out {
		if i < 20 || heavy[s.Name] {
			top = append(top, s)
		}
	}
	if err != nil {
		return top, err
	}
	return top, readErr
}
