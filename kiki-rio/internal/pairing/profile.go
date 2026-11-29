package pairing

import (
	"errors"
	"os"
	"path/filepath"
)

var errSecretAbsent = errors.New("pairing secret is absent")

// Profile names are local selectors within the current user's private Rio root.
type Profile struct {
	directory string
	name      string
}

func (p Profile) lockClient() (*os.File, error) {
	if p.directory == "" {
		return nil, ErrInvalidProfile
	}
	f, err := os.OpenFile(filepath.Join(p.directory, "client.lock"), os.O_CREATE|os.O_RDWR, 0600)
	if err != nil {
		return nil, ErrInvalidProfile
	}
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() {
		_ = f.Close()
		return nil, ErrInvalidProfile
	}
	if err := lockClientFile(f); err != nil {
		_ = f.Close()
		return nil, ErrUnavailable
	}
	return f, nil
}

func ValidProfile(name string) bool {
	if len(name) == 0 || len(name) > 48 || name[0] == '-' {
		return false
	}
	for _, ch := range name {
		if (ch < 'a' || ch > 'z') && (ch < '0' || ch > '9') && ch != '-' {
			return false
		}
	}
	return true
}

func OpenProfile(name string) (Profile, error) {
	if !ValidProfile(name) {
		return Profile{}, ErrInvalidProfile
	}
	root, err := privateRoot()
	if err != nil {
		return Profile{}, ErrInvalidProfile
	}
	directory := filepath.Join(root, name)
	if err := privateDirectory(directory); err != nil {
		return Profile{}, ErrInvalidProfile
	}
	return Profile{directory: directory, name: name}, nil
}
