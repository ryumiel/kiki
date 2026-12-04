package voice

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"golang.org/x/sys/windows"
)

func syntheticWindowsSource(t *testing.T) string {
	t.Helper()
	// The general-purpose Temp directory may itself grant unrelated accounts
	// mutation rights. Use a sibling under its existing parent and let the
	// production trust reader verify every component, including this one.
	parent := filepath.Dir(filepath.Clean(os.TempDir()))
	dir, err := os.MkdirTemp(parent, "kiki-rio-native-source-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		entries, _ := os.ReadDir(dir)
		for _, entry := range entries {
			if err := os.Remove(filepath.Join(dir, entry.Name())); err != nil {
				t.Error("could not remove a synthetic fixture file")
			}
		}
		if err := os.Remove(dir); err != nil {
			t.Error("could not remove the synthetic fixture directory")
		}
	})
	path := filepath.Join(dir, "synthetic.json")
	if err := os.WriteFile(path, []byte(syntheticPrivateSource), 0600); err != nil {
		t.Fatal(err)
	}
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		t.Fatal(err)
	}
	// Windows ignores Unix mode bits here. Make the synthetic file private
	// and owned by the current user even when running as an administrator.
	private, err := windows.SecurityDescriptorFromString("D:P(A;;FA;;;" + user.User.Sid.String() + ")")
	if err != nil {
		t.Fatal(err)
	}
	acl, _, err := private.DACL()
	if err != nil {
		t.Fatal(err)
	}
	if err := windows.SetNamedSecurityInfo(path, windows.SE_FILE_OBJECT,
		windows.OWNER_SECURITY_INFORMATION|windows.DACL_SECURITY_INFORMATION|windows.PROTECTED_DACL_SECURITY_INFORMATION,
		user.User.Sid, nil, acl, nil); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestPersonalSourceWindowsNative(t *testing.T) {
	t.Run("cold", func(t *testing.T) {
		ctx, cancel := context.WithTimeout(t.Context(), 6*time.Second)
		defer cancel()
		path := syntheticWindowsSource(t)
		token, err := readPlatformPersonalSource(ctx, path)
		if err != nil || token != syntheticPersonalToken {
			t.Fatalf("private synthetic fixed-NTFS source rejected: %v", err)
		}
	})
	t.Run("shared", func(t *testing.T) {
		t.Run("paths-and-json", func(t *testing.T) {
			path := syntheticWindowsSource(t)
			for _, invalid := range []string{"synthetic.json", path + ":alternate", path + ".", filepath.Join(filepath.Dir(path), "CON.json")} {
				expectWindowsSourceRejected(t, invalid)
			}
			rejectInvalidNativeSource(t, t.Context(), path)
			for _, data := range []string{
				`{"tokens":{"access_token":"synthetic","ACCESS_TOKEN":"other"}}`,
				`{"tokens":{"access_token":"synthetic"},"nested":` + strings.Repeat("[", 101) + "0" + strings.Repeat("]", 101) + "}",
			} {
				if err := os.WriteFile(path, []byte(data), 0600); err != nil {
					t.Fatal(err)
				}
				expectWindowsSourceRejected(t, path)
			}
		})
		t.Run("trust", testWindowsNativeTrust)
		t.Run("held-identity", func(t *testing.T) {
			path := syntheticWindowsSource(t)
			moved := path + ".moved"
			token, err := readWindowsPersonalSource(t.Context(), path, func() {
				if err := os.Rename(path, moved); !errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
					t.Fatalf("expected a sharing violation while the source handle was held: %v", err)
				}
			})
			if err != nil || token != syntheticPersonalToken {
				t.Fatalf("read from held handle failed: %v", err)
			}
			if err := os.Rename(path, moved); err != nil {
				t.Fatal("synthetic identity still held after read")
			}
		})
	})
}
