//go:build cgo && rio_control_verification

package lifecycle

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"syscall"

	"golang.org/x/sys/unix"
)

const verificationTempRoot = "/private/tmp"
const verificationDirectoryEnv = "KIKI_RIO_VERIFY_CONTROL_DIR"

func newNative() (native, error) {
	n, err := verificationNative(os.Getenv(verificationDirectoryEnv))
	if err != nil {
		return native{}, fmt.Errorf("%s: %w", verificationDirectoryEnv, err)
	}
	return n, nil
}

func verificationNative(path string) (native, error) {
	if filepath.Clean(path) != path || filepath.Dir(path) != verificationTempRoot {
		return native{}, errors.New("expected an absolute, clean directory directly under /private/tmp")
	}
	for _, ancestor := range []string{"/", "/private"} {
		if err := safeDirectory(ancestor, false); err != nil {
			return native{}, err
		}
	}
	// The sticky bit protects the owned directory entry from other users
	// while still allowing each runner to create a private directory.
	fi, err := os.Lstat(verificationTempRoot)
	if err != nil {
		return native{}, err
	}
	stat, ok := fi.Sys().(*syscall.Stat_t)
	if !fi.IsDir() || !ok || stat.Uid != 0 || fi.Mode()&os.ModeSticky == 0 {
		return native{}, errors.New("verification requires a root-owned sticky /private/tmp")
	}
	if err := checkACL(verificationTempRoot); err != nil {
		return native{}, err
	}
	n, err := nativeInDirectory(path)
	if err != nil {
		return native{}, err
	}
	if err := unix.Faccessat(unix.AT_FDCWD, path, unix.R_OK|unix.W_OK|unix.X_OK, unix.AT_EACCESS); err != nil {
		return native{}, fmt.Errorf("access verification directory: %w", err)
	}
	return n, nil
}
