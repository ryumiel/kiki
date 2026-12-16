//go:build unix

package sources

import (
	"fmt"
	"os"
	"syscall"
)

func memoryFileID(file *os.File, info os.FileInfo) (string, error) {
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok {
		return "", ErrInvalid
	}
	return fmt.Sprintf("%d:%d", stat.Dev, stat.Ino), nil
}
