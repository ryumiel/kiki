package main

import (
	"path/filepath"

	"golang.org/x/sys/windows"
)

func fixtureStoragePaths() (string, string, error) {
	base, err := windows.KnownFolderPath(windows.FOLDERID_LocalAppData, 0)
	return filepath.Join(base, "KikiRioPairing"), "", err
}
