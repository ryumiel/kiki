package voice

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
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
				t.Error(err)
			}
		}
		if err := os.Remove(dir); err != nil {
			t.Error(err)
		}
	})
	path := filepath.Join(dir, "synthetic.json")
	if err := os.WriteFile(path, []byte(syntheticPrivateSource), 0600); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestPersonalSourceWindowsNative(t *testing.T) {
	path := syntheticWindowsSource(t)
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	if token, err := readPlatformPersonalSource(ctx, path); err != nil || token != syntheticPersonalToken {
		t.Fatal("private synthetic fixed-NTFS file was not accepted")
	}
	for _, invalid := range []string{"synthetic.json", path + ":alternate", path + ".", filepath.Join(filepath.Dir(path), "CON.json")} {
		if token, err := readPlatformPersonalSource(ctx, invalid); err == nil || token != "" {
			t.Fatal("ambiguous synthetic path accepted")
		}
	}
	if err := os.WriteFile(path, make([]byte, maxPersonalSourceBytes+1), 0600); err != nil {
		t.Fatal(err)
	}
	if token, err := readPlatformPersonalSource(ctx, path); err == nil || token != "" {
		t.Fatal("oversized synthetic source accepted")
	}
}

func TestPersonalSourceWindowsNativeTrust(t *testing.T) {
	system, err := windowsSystemDirectory()
	if err != nil {
		t.Fatal(err)
	}
	for _, test := range []struct {
		name, rights string
		leaf         bool
	}{
		{"leaf-read", "R", true},
		{"ancestor-delete", "DE", false},
	} {
		t.Run(test.name, func(t *testing.T) {
			path := syntheticWindowsSource(t)
			granted := path
			if !test.leaf {
				granted = filepath.Dir(path)
			}
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
			defer cancel()
			if out, err := exec.CommandContext(ctx, filepath.Join(system, "icacls.exe"), granted,
				"/grant", "*S-1-1-0:("+test.rights+")").CombinedOutput(); err != nil {
				t.Fatalf("could not prepare synthetic ACL: %v %s", err, out)
			}
			if token, err := readPlatformPersonalSource(ctx, path); err == nil || token != "" {
				t.Fatal("source with untrusted ACL grant accepted")
			}
		})
	}
	t.Run("reparse", func(t *testing.T) {
		path := syntheticWindowsSource(t)
		alias := filepath.Join(filepath.Dir(path), "reparse.json")
		if err := os.Symlink(path, alias); err != nil {
			t.Skipf("host cannot create a synthetic reparse fixture: %v", err)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		defer cancel()
		if token, err := readPlatformPersonalSource(ctx, alias); err == nil || token != "" {
			t.Fatal("reparse point accepted as a private source")
		}
	})
}

func TestPersonalSourceWindowsNativeHeldIdentity(t *testing.T) {
	path := syntheticWindowsSource(t)
	marker := path + ".opened"
	release := path + ".release"
	// The production script is unchanged. Pause the test instance just
	// after it has opened and checked the handle, before reading any bytes.
	const anchor = "$stream = [IO.FileStream]::new($handle, [IO.FileAccess]::Read)"
	script := strings.Replace(inspectWindowsPersonalSource, anchor, anchor+`
    [IO.File]::WriteAllText($path + '.opened', '')
    while (![IO.File]::Exists($path + '.release')) { Start-Sleep -Milliseconds 10 }
`, 1)
	if script == inspectWindowsPersonalSource {
		t.Fatal("could not instrument the synthetic source")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	result := make(chan bool, 1)
	go func() {
		token, err := readWindowsPersonalSource(ctx, path, script)
		result <- err == nil && token == syntheticPersonalToken
	}()
	for {
		if _, err := os.Stat(marker); err == nil {
			break
		}
		select {
		case <-ctx.Done():
			t.Fatal("native inspection did not hold the source")
		case <-result:
			t.Fatal("native inspection returned before the handle barrier")
		case <-time.After(10 * time.Millisecond):
		}
	}
	if os.Rename(path, path+".moved") == nil {
		t.Fatal("synthetic source could be replaced while its handle was held")
	}
	if err := os.WriteFile(release, nil, 0600); err != nil {
		t.Fatal(err)
	}
	select {
	case ok := <-result:
		if !ok {
			t.Fatal("held source did not finish reading the original bytes")
		}
	case <-ctx.Done():
		t.Fatal("native inspection did not release the source")
	}
}
