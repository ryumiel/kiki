package memory

import (
	"os"

	"golang.org/x/sys/unix"
)

// Compare the access ACL after applying the original mode. A directory
// default ACL may have created extra entries on the new file.
func memoryAccessACL(f *os.File) (string, error) {
	var acl [65536]byte
	n, err := unix.Fgetxattr(int(f.Fd()), "system.posix_acl_access", acl[:])
	if err == unix.ENODATA || err == unix.ENOTSUP {
		return "", nil
	}
	if err != nil {
		return "", err
	}
	return string(acl[:n]), nil
}
