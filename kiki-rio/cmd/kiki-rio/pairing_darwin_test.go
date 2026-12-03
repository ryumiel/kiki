//go:build cgo && !rio_pairing_verification

package main

import (
	"errors"
	"os"
	"os/user"
	"path/filepath"
	"strconv"
)

func fixtureStoragePaths() (string, string, error) {
	account, err := user.Current()
	if err != nil || account.Uid != strconv.Itoa(os.Geteuid()) || !filepath.IsAbs(account.HomeDir) {
		return "", "", errors.New("cannot verify fixture effective account")
	}
	library := filepath.Join(account.HomeDir, "Library")
	root, keychain := filepath.Join(library, "KikiRioPairing"), filepath.Join(library, "Keychains", "login.keychain-db")
	return root, keychain, nil
}
