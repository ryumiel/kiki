//go:build unix

package voice

import (
	"fmt"
	"os"
	"syscall"
)

func memorySingleLink(_ *os.File, info os.FileInfo) bool {
	stat, ok := info.Sys().(*syscall.Stat_t)
	return ok && stat.Nlink == 1
}

func memoryFileID(file *os.File, info os.FileInfo) (string, error) {
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok {
		return "", errMemory
	}
	return fmt.Sprintf("%d:%d", stat.Dev, stat.Ino), nil
}

func memoryAccess(f *os.File) (string, error) {
	info, err := f.Stat()
	if err != nil {
		return "", err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || info.Mode() != info.Mode().Perm() {
		return "", errMemory
	}
	acl, err := memoryAccessACL(f)
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%d:%d:%o:%s", stat.Uid, stat.Gid, info.Mode().Perm(), acl), nil
}
