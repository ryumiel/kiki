package voice

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

func syntheticDarwinSource(t *testing.T) string {
	t.Helper()
	dir, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "synthetic.json")
	if err := os.WriteFile(path, []byte(syntheticPrivateSource), 0600); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestPersonalSourceDarwinNative(t *testing.T) {
	path := syntheticDarwinSource(t)
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	if token, err := readPlatformPersonalSource(ctx, path); err != nil || token != syntheticPersonalToken {
		t.Fatal("private synthetic source was rejected")
	}
	link := path + "-alias"
	if err := os.Symlink(path, link); err != nil {
		t.Fatal(err)
	}
	for _, invalid := range []string{filepath.Base(path), path + "/../synthetic.json", link} {
		if token, err := readPlatformPersonalSource(ctx, invalid); err == nil || token != "" {
			t.Fatal("unsafe synthetic path accepted")
		}
	}
	rejectInvalidNativeSource(t, ctx, path)
	if err := os.WriteFile(path, []byte(syntheticPrivateSource), 0600); err != nil {
		t.Fatal(err)
	}
	dir := filepath.Dir(path)
	if err := os.Chmod(dir, 0777); err != nil {
		t.Fatal(err)
	}
	if token, err := readPlatformPersonalSource(ctx, path); err == nil || token != "" {
		t.Fatal("untrusted ancestor mode accepted")
	}
	if err := os.Chmod(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(path, 0644); err != nil {
		t.Fatal(err)
	}
	if token, err := readPlatformPersonalSource(ctx, path); err == nil || token != "" {
		t.Fatal("non-private file mode accepted")
	}
}

func TestPersonalSourceDarwinNativeACL(t *testing.T) {
	for _, tc := range []struct {
		name, entry string
		leaf, safe  bool
	}{
		{"allow-leaf", "everyone allow read", true, false},
		{"allow-ancestor", "everyone allow read", false, false},
		{"deny-ancestor", "everyone deny delete", false, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			path := syntheticDarwinSource(t)
			target := filepath.Dir(path)
			if tc.leaf {
				target = path
			}
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
			defer cancel()
			if out, err := exec.CommandContext(ctx, "/bin/chmod", "+a", tc.entry, target).CombinedOutput(); err != nil {
				t.Fatalf("cannot prepare native synthetic ACL: %v %s", err, out)
			}
			t.Cleanup(func() {
				cleanupCtx, stopCleanup := context.WithTimeout(context.Background(), 15*time.Second)
				defer stopCleanup()
				if out, err := exec.CommandContext(cleanupCtx, "/bin/chmod", "-a", tc.entry, target).CombinedOutput(); err != nil {
					t.Errorf("cannot remove native synthetic ACL: %v %s", err, out)
				}
			})
			if token, err := readPlatformPersonalSource(ctx, path); (err == nil && token == syntheticPersonalToken) != tc.safe {
				t.Fatal("native ACL trust did not match expectation")
			}
		})
	}
}

func TestPersonalSourceDarwinNativeHeldIdentity(t *testing.T) {
	path := syntheticDarwinSource(t)
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	token, err := readDarwinPersonalSource(ctx, path, func() {
		if err := os.Rename(path, path+".moved"); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(syntheticPrivateSource), 0600); err != nil {
			t.Fatal(err)
		}
	})
	if err == nil || token != "" {
		t.Fatal("held credential accepted a substituted path")
	}
}
