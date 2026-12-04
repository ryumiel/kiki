//go:build windows

package voice

import (
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"testing"

	"golang.org/x/sys/windows"
)

func expectWindowsSourceRejected(t *testing.T, path string) {
	t.Helper()
	if token, err := readPlatformPersonalSource(t.Context(), path); !errors.Is(err, errOpenAIAuthRequired) || token != "" {
		t.Fatalf("expected credential rejection, got error %v", err)
	}
}

func testWindowsNativeTrust(t *testing.T) {
	system, err := windows.GetSystemDirectory()
	if err != nil {
		t.Fatal("system ACL tool unavailable")
	}
	for _, fixture := range []struct {
		name, rights string
		leaf         bool
	}{
		{"leaf-read", "R", true},
		{"ancestor-delete", "DE", false},
	} {
		t.Run(fixture.name, func(t *testing.T) {
			path := syntheticWindowsSource(t)
			if token, err := readPlatformPersonalSource(t.Context(), path); err != nil || token != syntheticPersonalToken {
				t.Fatal("baseline source was not trusted")
			}
			target := path
			if !fixture.leaf {
				target = filepath.Dir(path)
			}
			if err := exec.CommandContext(t.Context(), filepath.Join(system, "icacls.exe"), target, "/grant", "*S-1-1-0:("+fixture.rights+")").Run(); err != nil {
				t.Fatal("cannot prepare synthetic ACL")
			}
			expectWindowsSourceRejected(t, path)
		})
	}
	t.Run("reparse", func(t *testing.T) {
		path := syntheticWindowsSource(t)
		alias := filepath.Join(filepath.Dir(path), "reparse.json")
		if err := os.Symlink(path, alias); err != nil {
			if errors.Is(err, windows.ERROR_PRIVILEGE_NOT_HELD) {
				t.Skip("host cannot create a synthetic reparse fixture")
			}
			t.Fatal(err)
		}
		expectWindowsSourceRejected(t, alias)
	})
}
