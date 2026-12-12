//go:build unix

package voice

import (
	"os"
	"syscall"
)

func memorySingleLink(_ *os.File, info os.FileInfo) bool {
	stat, ok := info.Sys().(*syscall.Stat_t)
	return ok && stat.Nlink == 1
}
