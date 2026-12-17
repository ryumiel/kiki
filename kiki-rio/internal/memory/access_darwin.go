package memory

import (
	"os"
	"unsafe"

	"golang.org/x/sys/unix"
)

// Read the extended security attribute from the open file, including
// inherited entries. A truncated result cannot prove equivalent access.
func memoryAccessACL(f *os.File) (string, error) {
	attrs := unix.Attrlist{Bitmapcount: unix.ATTR_BIT_MAP_COUNT, Commonattr: unix.ATTR_CMN_EXTENDED_SECURITY}
	var buf struct {
		Size uint32
		Data [65536]byte
	}
	_, _, err := unix.Syscall6(unix.SYS_FGETATTRLIST, f.Fd(), uintptr(unsafe.Pointer(&attrs)), uintptr(unsafe.Pointer(&buf)), unsafe.Sizeof(buf), unix.FSOPT_REPORT_FULLSIZE, 0)
	if err != 0 || buf.Size < 4 || buf.Size > uint32(unsafe.Sizeof(buf)) {
		return "", errMemory
	}
	return string(buf.Data[:buf.Size-4]), nil
}
