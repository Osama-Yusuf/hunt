package main

// macOS: stock commands do the reading, except for CPU (cpu_darwin.go).
// Each is cheap (ps, sysctl, vm_stat, netstat, df, lsof) and runs only when the master asks.

import (
	"context"
	"encoding/binary"
	"fmt"
	"os/exec"
	"strconv"
	"strings"
	"syscall"
	"time"
)

func cmd(name string, args ...string) string {
	out, _ := commandOutput(name, args...)
	return string(out)
}

func commandOutput(name string, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	return exec.CommandContext(ctx, name, args...).Output()
}

func hostInfo() *Host {
	h := baseHost()
	h.DistroID = "macos"
	h.Distro = "macOS " + strings.TrimSpace(cmd("/usr/bin/sw_vers", "-productVersion"))
	v := strings.Split(cmd("/usr/sbin/sysctl", "-n", "kern.osrelease", "machdep.cpu.brand_string", "hw.memsize", "hw.model", "kern.hv_vmm_present"), "\n")
	get := func(i int) string {
		if i < len(v) {
			return strings.TrimSpace(v[i])
		}
		return ""
	}
	h.Kernel, h.CPUModel, h.Model = get(0), get(1), get(3)
	h.MemTotal, _ = strconv.ParseUint(get(2), 10, 64)
	h.BootTime = bootTime()
	h.Virt = "bare"
	if get(4) == "1" {
		h.Virt = "vm"
	}
	id := ""
	for _, l := range strings.Split(cmd("/usr/sbin/ioreg", "-rd1", "-c", "IOPlatformExpertDevice"), "\n") {
		if strings.Contains(l, "IOPlatformUUID") {
			id = strings.Trim(strings.TrimSpace(l[strings.LastIndex(l, "=")+1:]), `"`)
		}
	}
	h.MachineID = machineID(id)
	return h
}

func (c *Collector) cpu(secs float64) (*CPU, error) {
	ticks, err := hostTicks()
	if err != nil {
		return nil, err
	}
	usage := c.ticked(ticks)
	out := &CPU{}
	if secs > 0 {
		out.Usage = usage
	}
	l := strings.Fields(strings.Trim(strings.TrimSpace(cmd("/usr/sbin/sysctl", "-n", "vm.loadavg")), "{}"))
	for i := 0; i < 3 && i < len(l); i++ {
		out.Load[i], _ = strconv.ParseFloat(l[i], 64)
	}
	return out, nil
}

// CPU % since the last ticks. It adds what each counter moved by, so a 32-bit wrap doesn't show.
func (c *Collector) ticked(ticks [4]uint32) float64 {
	cur := c.prevCPU
	for i, n := range ticks {
		moved := uint64(n - c.prevTicks[i])
		cur[1] += moved
		if i != 2 {
			cur[0] += moved
		}
	}
	usage := cpuUsage(cur, c.prevCPU)
	c.prevCPU, c.prevTicks = cur, ticks
	return usage
}

func memory() (*Mem, error) {
	vm := cmd("/usr/bin/vm_stat")
	page := uint64(16384)
	if _, rest, ok := strings.Cut(vm, "page size of "); ok {
		page, _ = strconv.ParseUint(strings.Fields(rest)[0], 10, 64)
	}
	pages := map[string]uint64{}
	for _, l := range strings.Split(vm, "\n") {
		if k, v, ok := strings.Cut(l, ":"); ok {
			if n, err := strconv.ParseUint(strings.TrimSuffix(strings.TrimSpace(v), "."), 10, 64); err == nil {
				pages[k] = n
			}
		}
	}
	counts := strings.Fields(cmd("/usr/sbin/sysctl", "-n", "hw.memsize", "vm.page_pageable_internal_count", "vm.page_purgeable_count"))
	if len(counts) != 3 {
		return nil, fmt.Errorf("missing memory counters")
	}
	total, _ := strconv.ParseUint(counts[0], 10, 64)
	internal, _ := strconv.ParseUint(counts[1], 10, 64)
	purgeable, _ := strconv.ParseUint(counts[2], 10, 64)
	used := (internal - min(internal, purgeable) + pages["Pages wired down"] + pages["Pages occupied by compressor"]) * page
	out := &Mem{Total: total, Used: min(used, total)}
	if n, ok := pages["File-backed pages"]; ok && page > 0 {
		cache := n * page
		out.Cache = &cache
	}
	out.Available = total - out.Used
	sw := cmd("/usr/sbin/sysctl", "-n", "vm.swapusage") // "total = 2048.00M  used = 1024.50M  free = ..."
	mb := func(k string) uint64 {
		if _, rest, ok := strings.Cut(sw, k+" = "); ok {
			n, _ := strconv.ParseFloat(strings.TrimSuffix(strings.Fields(rest)[0], "M"), 64)
			return uint64(n * 1024 * 1024)
		}
		return 0
	}
	out.SwapTotal, out.SwapUsed = mb("total"), mb("used")
	return out, nil
}

// APFS volumes share their container's space: "/" reports used as total minus free,
// which matches Finder; external drives under /Volumes are listed as they are.
func (c *Collector) disks() ([]Disk, error) {
	var out []Disk
	for _, l := range strings.Split(cmd("/bin/df", "-kPl"), "\n") {
		f := strings.Fields(l)
		if len(f) < 6 || !strings.HasPrefix(f[0], "/dev/disk") {
			continue
		}
		mount := strings.Join(f[5:], " ")
		if mount != "/" && !strings.HasPrefix(mount, "/Volumes/") || mount == "/Volumes/Recovery" || strings.HasPrefix(mount, "/Volumes/dmg.") {
			continue
		}
		total, _ := strconv.ParseUint(f[1], 10, 64)
		if mount != "/" && total < 4<<20 { // ponytail: under 4 GB is an installer or disk image, not a drive
			continue
		}
		avail, _ := strconv.ParseUint(f[3], 10, 64)
		size, used := diskUsage(total, avail, 1024)
		out = append(out, Disk{Mount: mount, FS: "apfs", Total: size, Used: used})
	}
	return out, nil
}

func (c *Collector) network(secs float64) ([]Iface, error) {
	return c.netRows(cmd("/usr/sbin/netstat", "-ibn"), secs, addrsOf), nil
}

func (c *Collector) netRows(data string, secs float64, addrsOf func(string) []string) []Iface {
	var out []Iface
	for _, l := range strings.Split(data, "\n") {
		f := strings.Fields(l)
		if len(f) < 10 || !strings.HasPrefix(f[2], "<Link#") || (!strings.HasPrefix(f[0], "en") && !strings.HasPrefix(f[0], "utun")) {
			continue
		}
		name := strings.TrimSuffix(f[0], "*")
		// count from the end: the address column may be empty
		rx, _ := strconv.ParseUint(f[len(f)-5], 10, 64)
		tx, _ := strconv.ParseUint(f[len(f)-2], 10, 64)
		addrs := addrsOf(name)
		if strings.HasPrefix(name, "utun") && len(addrs) == 0 {
			continue
		}
		if rx == 0 && tx == 0 && !strings.HasPrefix(name, "utun") {
			continue
		}
		i := Iface{Name: name, Addrs: addrs, Virtual: strings.HasPrefix(name, "utun")}
		i.RX, i.TX = c.netRates(name, rx, tx, secs)
		out = append(out, i)
	}
	return markVirtual(out)
}

func (c *Collector) processes(secs float64) ([]Proc, error) {
	data := cmd("/bin/ps", "-Ao", "pid=,ppid=,user=,etime=,time=,rss=,comm=")
	return c.psRows(data, time.Now().Unix(), bootTime(), secs), nil
}

// When a process started, in the snapshot's form; 0 when it's gone
func procStart(pid int) int64 {
	age, err := psSeconds(strings.TrimSpace(cmd("/bin/ps", "-o", "etime=", "-p", strconv.Itoa(pid))))
	if err != nil {
		return 0
	}
	return max(bootTime(), time.Now().Unix()-int64(age))
}

func bootTime() int64 {
	raw, err := syscall.Sysctl("kern.boottime")
	if err != nil || len(raw) < 8 {
		return 0
	}
	// kern.boottime is a timeval; the first native word holds Unix seconds.
	return int64(binary.NativeEndian.Uint64([]byte(raw)))
}

func ports() ([]Port, error) {
	data := cmd("/usr/sbin/lsof", "-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcLn")
	return lsofListeners(data, func(pid int) string {
		return strings.TrimSpace(cmd("/bin/ps", "-o", "comm=", "-p", strconv.Itoa(pid)))
	}), nil
}

func machineDiskCounts() (diskCounts, error) {
	data, err := commandOutput("/usr/sbin/ioreg", "-c", "IOBlockStorageDriver", "-r", "-w0", "-d", "1")
	if err != nil {
		return nil, err
	}
	return ioRegistry(string(data)), nil
}
