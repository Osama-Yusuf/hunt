package main

import (
	"encoding/binary"
	"fmt"
	"syscall"
	"unsafe"

	"golang.org/x/sys/unix"
)

// fgetattrlist returns a length, attribute reference and the ordered ACL.
// FSOPT_REPORT_FULLSIZE lets us retry when the ACL exceeds the first buffer.
func platformACL(fd int) ([]byte, error) {
	attrs := unix.Attrlist{Bitmapcount: unix.ATTR_BIT_MAP_COUNT, Commonattr: unix.ATTR_CMN_EXTENDED_SECURITY}
	b := make([]byte, 256)
	for {
		_, _, err := syscall.Syscall6(syscall.SYS_FGETATTRLIST, uintptr(fd),
			uintptr(unsafe.Pointer(&attrs)), uintptr(unsafe.Pointer(&b[0])), uintptr(len(b)), unix.FSOPT_REPORT_FULLSIZE, 0)
		if err != 0 {
			return nil, err
		}
		size := int(binary.NativeEndian.Uint32(b))
		if size < 12 || size > 16<<20 {
			return nil, fmt.Errorf("invalid ACL size %d", size)
		}
		if size <= len(b) {
			return b[:size], nil
		}
		b = make([]byte, size)
	}
}
