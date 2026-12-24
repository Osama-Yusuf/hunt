package main

// Linux: everything from /proc and /sys, no commands run.

import (
	"bufio"
	"cmp"
	"fmt"
	"os"
	"os/user"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
)

func readFile(p string) string {
	b, _ := os.ReadFile(p)
	return strings.TrimSpace(string(b))
}

func hostInfo() *Host {
	h := baseHost()
	rel := kv("/etc/os-release", "=")
	h.Distro, h.DistroID = rel["PRETTY_NAME"], rel["ID"]
	h.Kernel = readFile("/proc/sys/kernel/osrelease")
	cpu := kv("/proc/cpuinfo", ":")
	h.CPUModel = cpu["model name"]
	if h.CPUModel == "" {
		h.CPUModel = cpu["Model"] // Raspberry Pi and other ARM boards
	}
	if m, err := memory(); err == nil {
		h.MemTotal = m.Total
	}
	h.BootTime = bootTime()
	h.Model = strings.TrimSpace(readFile("/sys/class/dmi/id/sys_vendor") + " " + readFile("/sys/class/dmi/id/product_name"))
	if h.Model == "" {
		h.Model = strings.TrimRight(readFile("/proc/device-tree/model"), "\x00")
	}
	h.Virt = virt(cpu["flags"], h.Model)
	h.MachineID = machineID(readFile("/etc/machine-id"))
	return h
}

func virt(flags, model string) string {
	if _, err := os.Stat("/.dockerenv"); err == nil {
		return "container"
	}
	if _, err := os.Stat("/run/.containerenv"); err == nil {
		return "container"
	}
	// systemd writes this for any container; /proc/1/environ is readable only as root
	if readFile("/run/systemd/container") != "" || strings.Contains(readFile("/proc/1/environ"), "container=") {
		return "container"
	}
	if dt := readFile("/sys/firmware/devicetree/base/compatible"); strings.Contains(dt, "dummy-virt") || strings.Contains(dt, ",virt") { // arm64 VMs: QEMU, OrbStack
		return "vm"
	}
	cg := readFile("/proc/1/cgroup")
	for _, k := range []string{"docker", "lxc", "kubepods", "containerd"} {
		if strings.Contains(cg, k) {
			return "container"
		}
	}
	m := strings.ToLower(model)
	for _, k := range []string{"kvm", "qemu", "vmware", "virtualbox", "hyper-v", "parallels", "xen", "bochs", "orbstack"} {
		if strings.Contains(m, k) {
			return "vm"
		}
	}
	if strings.Contains(" "+flags+" ", " hypervisor ") {
		return "vm"
	}
	return "bare"
}

func (c *Collector) cpu(secs float64) (*CPU, error) {
	cur, ok := cpuTicks(readFile("/proc/stat"))
	if !ok {
		return nil, fmt.Errorf("unexpected /proc/stat")
	}
	out := &CPU{}
	if secs > 0 {
		out.Usage = cpuUsage(cur, c.prevCPU)
	}
	c.prevCPU = cur
	l := strings.Fields(readFile("/proc/loadavg"))
	for i := 0; i < 3 && i < len(l); i++ {
		out.Load[i], _ = strconv.ParseFloat(l[i], 64)
	}
	return out, nil
}

func memory() (*Mem, error) {
	return readMeminfo("/proc/meminfo")
}

var realFS = map[string]bool{"ext2": true, "ext3": true, "ext4": true, "xfs": true, "btrfs": true, "zfs": true, "f2fs": true,
	"vfat": true, "exfat": true, "ntfs": true, "ntfs3": true, "fuseblk": true, "bcachefs": true, "nfs": true, "nfs4": true, "cifs": true}

func disks() ([]Disk, error) {
	f, err := os.Open("/proc/self/mounts")
	if err != nil {
		return nil, err
	}
	defer f.Close()
	var out []Disk
	seen := map[string]bool{}
	sc := bufio.NewScanner(f)
	for sc.Scan() {
		p := strings.Fields(sc.Text())
		if len(p) < 3 || !realFS[p[2]] || seen[p[0]] {
			continue
		}
		mount := mountPath(p[1])
		var st syscall.Statfs_t
		if syscall.Statfs(mount, &st) != nil || st.Blocks == 0 {
			continue
		}
		seen[p[0]] = true
		total, used := diskUsage(st.Blocks, st.Bavail, uint64(cmp.Or(st.Frsize, st.Bsize))) // blocks are counted in fragments
		out = append(out, Disk{Mount: mount, FS: p[2], Total: total, Used: used})
	}
	return out, nil
}

// virtual links that would double-count traffic
func skipIface(n string) bool {
	if n == "lo" {
		return true
	}
	for _, p := range []string{"veth", "br-", "docker", "virbr", "cni", "flannel", "cali", "vxlan"} {
		if strings.HasPrefix(n, p) {
			return true
		}
	}
	return false
}

func (c *Collector) network(secs float64) ([]Iface, error) {
	f, err := os.Open("/proc/net/dev")
	if err != nil {
		return nil, err
	}
	defer f.Close()
	var out []Iface
	sc := bufio.NewScanner(f)
	for sc.Scan() {
		name, rest, ok := strings.Cut(sc.Text(), ":")
		name = strings.TrimSpace(name)
		if !ok || skipIface(name) {
			continue
		}
		v := strings.Fields(rest)
		if len(v) < 9 {
			continue
		}
		rx, _ := strconv.ParseUint(v[0], 10, 64)
		tx, _ := strconv.ParseUint(v[8], 10, 64)
		i := Iface{Name: name, Addrs: addrsOf(name), Virtual: virtualLink("/sys/class/net", name)}
		i.RX, i.TX = c.netRates(name, rx, tx, secs)
		out = append(out, i)
	}
	return markVirtual(out), nil
}

var userCache = map[string]string{}

func userName(uid string) string {
	if n, ok := userCache[uid]; ok {
		return n
	}
	n := uid
	if u, err := user.LookupId(uid); err == nil {
		n = u.Username
	}
	userCache[uid] = n
	return n
}

func (c *Collector) processes(secs float64) ([]Proc, error) {
	dirs, err := filepath.Glob("/proc/[0-9]*")
	if err != nil {
		return nil, err
	}
	boot := bootTime()
	page := uint64(os.Getpagesize())
	seen := map[int]uint64{}
	var list []Proc
	for _, d := range dirs {
		pid, _ := strconv.Atoi(filepath.Base(d))
		stat := readFile(d + "/stat")
		p, ticks, ok := statProc(stat, boot, page)
		if !ok {
			continue
		}
		seen[pid] = ticks
		cpu := 0.0
		if prev, ok := c.prevProc[pid]; ok && secs > 0 && ticks >= prev {
			cpu = float64(ticks-prev) / clkTck / secs * 100
		}
		uid := ""
		if u := kv(d+"/status", ":")["Uid"]; u != "" {
			uid = strings.Fields(u)[0]
		}
		p.Name = linuxProcName(d, p.Name)
		p.PID = pid
		p.User = userName(uid)
		p.CPU = cpu
		list = append(list, p)
	}
	c.prevProc = seen
	return list, nil
}

func linuxProcName(dir, name string) string {
	if versionName.MatchString(name) {
		return procName(name, readFile(dir+"/cmdline"))
	}
	return name
}

// Moves when the clock is set, as on a board that boots without one
func bootTime() int64 {
	boot, _ := strconv.ParseInt(kv("/proc/stat", " ")["btime"], 10, 64)
	return boot
}

// Fall back to /proc on kernels without socket diagnostics.
func ports() ([]Port, error) {
	inodes := map[string]Port{}
	users := passwdNames(readFile("/etc/passwd"))
	groups, ok := dumpListeners(users, inodes)
	if !ok {
		for _, f := range []string{"/proc/net/tcp", "/proc/net/tcp6"} {
			tcpListeners(readFile(f), users, inodes)
		}
	}
	boot := bootTime()
	fds, _ := filepath.Glob("/proc/[0-9]*/fd/*")
	for _, fd := range fds {
		l, err := os.Readlink(fd)
		if err != nil || !strings.HasPrefix(l, "socket:[") {
			continue
		}
		inode := l[8 : len(l)-1]
		if p, ok := inodes[inode]; ok {
			p.PID, _ = strconv.Atoi(strings.Split(fd, "/")[2])
			dir := fmt.Sprintf("/proc/%d", p.PID)
			if owner, _, ok := statProc(readFile(dir+"/stat"), boot, 0); ok {
				p.Name, p.Start = linuxProcName(dir, owner.Name), owner.Start
			}
			inodes[inode] = p
		}
	}
	listenerGroups.label("/sys/fs/cgroup", groups, inodes)
	return uniqueListeners(inodes), nil
}

func machineDiskCounts() (diskCounts, error) { return readDiskStats("/proc/diskstats") }
