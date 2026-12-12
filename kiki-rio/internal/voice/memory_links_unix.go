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
