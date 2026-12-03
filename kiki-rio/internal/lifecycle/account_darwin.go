//go:build cgo && !rio_control_verification

package lifecycle

import (
	"errors"
	"os"
	"os/user"
	"path/filepath"
	"strconv"
)

func newNative() (native, error) {
	return accountNative(user.Current)
}

func accountNative(currentAccount func() (*user.User, error)) (native, error) {
	account, err := currentAccount()
	if err != nil {
		return native{}, err
	}
	if account.Uid != strconv.Itoa(os.Geteuid()) || !filepath.IsAbs(account.HomeDir) {
		return native{}, errors.New("Rio requires the effective account's absolute home directory")
	}
	home := filepath.Clean(account.HomeDir)
	parents := []string{filepath.Join(home, "Library")}
	for path := home; ; path = filepath.Dir(path) {
		parents = append(parents, path)
		if path == "/" {
			break
		}
	}
	// All ancestors are checked before a directory is created or a socket is used.
	for i := len(parents) - 1; i >= 0; i-- {
		if err := safeDirectory(parents[i], false); err != nil {
			return native{}, err
		}
	}
	path := filepath.Join(home, "Library", "KikiRio")
	if err := os.Mkdir(path, 0700); err != nil && !errors.Is(err, os.ErrExist) {
		return native{}, err
	}
	return nativeInDirectory(path)
}
