//go:build darwin && cgo && !rio_pairing_verification

package pairing

import (
	"os"
	"path/filepath"
	"testing"
)

func TestCheckLoginKeychainFileModesAndSymlink(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "login.keychain-db")
	if err := os.WriteFile(path, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}

	for _, mode := range []os.FileMode{0644, 0664, 0646} {
		if err := os.Chmod(path, mode); err != nil {
			t.Fatal(err)
		}
		err := checkLoginKeychainFile(path)
		if mode == 0644 && err != nil {
			t.Errorf("mode %04o should be accepted: %v", mode, err)
		}
		if mode != 0644 && err == nil {
			t.Errorf("mode %04o should be rejected", mode)
		}
	}

	if err := os.Chmod(path, 0644); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(dir, "keychain-link")
	if err := os.Symlink(path, link); err != nil {
		t.Fatal(err)
	}
	if err := checkLoginKeychainFile(link); err == nil {
		t.Error("symlink should be rejected")
	}
}
