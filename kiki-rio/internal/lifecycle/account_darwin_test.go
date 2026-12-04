//go:build cgo && !rio_control_verification

package lifecycle

import (
	"os"
	"os/user"
	"path/filepath"
	"strconv"
	"testing"
)

func TestDarwinDistributionControlEndpoint(t *testing.T) {
	parent, err := filepath.EvalSymlinks(os.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	home, err := os.MkdirTemp(parent, "kr.")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := os.RemoveAll(home); err != nil {
			t.Error(err)
		}
	})
	if err := os.Mkdir(filepath.Join(home, "Library"), 0700); err != nil {
		t.Fatal(err)
	}
	override := filepath.Join(home, "override")
	t.Setenv("KIKI_RIO_VERIFY_CONTROL_DIR", override)
	n, err := accountNative(func() (*user.User, error) {
		return &user.User{Uid: strconv.Itoa(os.Geteuid()), HomeDir: home}, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	want := filepath.Join(home, "Library", "KikiRio", "control.sock")
	if n.socketPath() != want {
		t.Fatalf("distribution socket = %q, want %q", n.socketPath(), want)
	}
	if _, err := os.Lstat(override); !os.IsNotExist(err) {
		t.Fatalf("distribution changed verification path: %v", err)
	}
}
