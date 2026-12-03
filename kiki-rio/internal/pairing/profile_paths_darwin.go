//go:build cgo

package pairing

/*
#include <errno.h>
#include <stdlib.h>
#include <sys/acl.h>

static int rio_private_path_acl(const char *path) {
	acl_t acl = acl_get_link_np(path, ACL_TYPE_EXTENDED);
	if (!acl) return errno == ENOENT ? 0 : errno;
	acl_entry_t entry;
	int result = 0;
	for (int which = ACL_FIRST_ENTRY; ; which = ACL_NEXT_ENTRY) {
		if (acl_get_entry(acl, which, &entry) != 0) {
			if (errno != EINVAL) result = errno;
			break;
		}
		acl_tag_t tag;
		if (acl_get_tag_type(entry, &tag) != 0 || tag != ACL_EXTENDED_DENY) {
			result = EACCES;
			break;
		}
	}
	acl_free(acl);
	return result;
}

*/
import "C"

import (
	"errors"
	"os"
	"syscall"
	"unsafe"
)

func lockClientFile(f *os.File) error {
	return syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
}

func privateDirectory(path string) error {
	if err := os.Mkdir(path, 0700); err != nil && !errors.Is(err, os.ErrExist) {
		return err
	}
	return checkDirectory(path, true)
}

func checkDirectory(path string, private bool) error {
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	uid := uint32(os.Geteuid())
	if !ok || !info.IsDir() || (stat.Uid != uid && stat.Uid != 0) || info.Mode().Perm()&0022 != 0 ||
		(private && (stat.Uid != uid || info.Mode().Perm() != 0700)) {
		return ErrInvalidProfile
	}
	return checkPathACL(path)
}

func checkPathACL(path string) error {
	name := C.CString(path)
	defer C.free(unsafe.Pointer(name))
	if C.rio_private_path_acl(name) != 0 {
		return ErrInvalidProfile
	}
	return nil
}
