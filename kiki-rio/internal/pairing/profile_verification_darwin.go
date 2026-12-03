//go:build cgo && rio_pairing_verification

package pairing

import (
	"errors"
	"io"
	"os"
	"path/filepath"
	"syscall"
)

const verificationRootEnv = "KIKI_RIO_VERIFY_PAIRING_DIR"

func privateRoot() (string, error) {
	root := os.Getenv(verificationRootEnv)
	if filepath.Dir(root) != "/private/tmp" || filepath.Clean(root) != root {
		return "", ErrInvalidProfile
	}
	resolved, err := filepath.EvalSymlinks(root)
	if err != nil || resolved != root || checkDirectory(root, true) != nil {
		return "", ErrInvalidProfile
	}
	return root, nil
}

func (p Profile) verificationFile(role string) (string, error) {
	switch role {
	case "host", clientSlot, replacementSlot, deviceSlot:
	default:
		return "", ErrInvalidProfile
	}
	// OpenProfile binds the directory to the validated run root. The
	// opened profile keeps that binding independently of later env changes.
	if !filepath.IsAbs(p.directory) || checkDirectory(p.directory, true) != nil {
		return "", ErrInvalidProfile
	}
	path := filepath.Join(p.directory, role+".fixture")
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return path, errSecretAbsent
	}
	if err != nil || !info.Mode().IsRegular() || info.Mode().Perm() != 0600 ||
		info.Sys().(*syscall.Stat_t).Uid != uint32(os.Geteuid()) || checkPathACL(path) != nil {
		return "", ErrInvalidProfile
	}
	return path, nil
}

func (p Profile) load(role string) ([]byte, error) {
	path, err := p.verificationFile(role)
	if err != nil {
		return nil, err
	}
	file, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		return nil, ErrInvalidProfile
	}
	defer file.Close()
	const maxSecret = 65536
	data, err := io.ReadAll(io.LimitReader(file, maxSecret+1))
	if err != nil || len(data) == 0 || len(data) > maxSecret {
		clear(data)
		return nil, ErrInvalidProfile
	}
	return data, nil
}

func (p Profile) save(role string, data []byte, replace bool) error {
	path, err := p.verificationFile(role)
	if (replace && err != nil) || (!replace && !errors.Is(err, errSecretAbsent)) {
		return ErrInvalidProfile
	}
	pending, err := os.CreateTemp(p.directory, ".pairing-*")
	if err != nil {
		return err
	}
	defer os.Remove(pending.Name())
	_, written := pending.Write(data)
	if written == nil {
		written = pending.Sync()
	}
	closed := pending.Close()
	if err := errors.Join(written, closed); err != nil {
		return err
	}
	// Link fails if a concurrent creator has already published this slot.
	if !replace {
		return os.Link(pending.Name(), path)
	}
	return os.Rename(pending.Name(), path)
}

func (p Profile) remove(role string) error {
	path, err := p.verificationFile(role)
	if err != nil {
		return err
	}
	return os.Remove(path)
}
