package main

// The kernel's own CPU counters, called the way golang.org/x/sys calls libSystem without cgo.
// ps's %cpu is a decaying average: summed over processes it was up to 10 points off.

import (
	"fmt"
	"sync"
	"syscall"
	"unsafe"
)

//go:linkname syscall_syscall6 syscall.syscall6
func syscall_syscall6(fn, a1, a2, a3, a4, a5, a6 uintptr) (r1, r2 uintptr, err syscall.Errno)

//go:cgo_import_dynamic libc_mach_host_self mach_host_self "/usr/lib/libSystem.B.dylib"
//go:cgo_import_dynamic libc_host_statistics host_statistics "/usr/lib/libSystem.B.dylib"
var libc_mach_host_self_trampoline_addr, libc_host_statistics_trampoline_addr uintptr

// each call takes another reference to the port, so ask once
var hostPort = sync.OnceValue(func() uintptr {
	r, _, _ := syscall_syscall6(libc_mach_host_self_trampoline_addr, 0, 0, 0, 0, 0, 0)
	return r
})

// Ticks since boot: user, system, idle, nice. They wrap at 32 bits.
func hostTicks() (t [4]uint32, err error) {
	const cpuLoadInfo = 3 // HOST_CPU_LOAD_INFO
	n := uint32(len(t))
	r, _, _ := syscall_syscall6(libc_host_statistics_trampoline_addr, hostPort(), cpuLoadInfo, uintptr(unsafe.Pointer(&t)), uintptr(unsafe.Pointer(&n)), 0, 0)
	if int32(r) != 0 {
		return t, fmt.Errorf("host_statistics answered %d", int32(r))
	}
	return t, nil
}
