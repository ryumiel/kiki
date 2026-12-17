package testgit

import (
	"io/fs"
	"os"
	"os/exec"
	"strings"
	"sync"
	"testing"
	"testing/fstest"
)

func Run(t *testing.T, root string, args ...string) string {
	t.Helper()
	cmd := exec.Command("git", append([]string{"-C", root, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false"}, args...)...)
	b, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("fixture git %v: %s", err, b)
	}
	return strings.TrimSpace(string(b))
}

// Only the snapshot survives the creating test. Each caller gets new files
// (including the index, refs and objects) and a private writable origin.
type Seed struct {
	once             sync.Once
	checkout, origin fstest.MapFS
}

func Snapshot(t *testing.T, source fs.FS) fstest.MapFS {
	t.Helper()
	snapshot := fstest.MapFS{}
	err := fs.WalkDir(source, ".", func(name string, entry fs.DirEntry, err error) error {
		if err != nil || name == "." {
			return err
		}
		info, err := entry.Info()
		if err != nil {
			return err
		}
		file := &fstest.MapFile{Mode: info.Mode()}
		switch {
		case info.IsDir():
			// Preserve empty Git directories as well.
		case info.Mode().IsRegular():
			file.Data, err = fs.ReadFile(source, name)
			if err != nil {
				return err
			}
		default:
			// Let Git recreate template links without following them.
			return &fs.PathError{Op: "snapshot", Path: name, Err: fs.ErrInvalid}
		}
		snapshot[name] = file
		return nil
	})
	if err != nil {
		t.Logf("using fresh Git fixtures: %v", err)
		return nil
	}
	return snapshot
}

func (seed *Seed) Repositories(t *testing.T, fresh func(*testing.T) (string, string)) (string, string) {
	t.Helper()
	// The first caller already owns a private checkout and matching remote.
	// Only immutable copies are shared with subsequent callers.
	var first, remote string
	seed.once.Do(func() {
		p, origin := fresh(t)
		first, remote = p, origin
		seed.checkout = Snapshot(t, os.DirFS(p))
		if seed.checkout != nil {
			seed.origin = Snapshot(t, os.DirFS(origin))
		}
	})
	if first != "" {
		return first, remote
	}
	if seed.origin == nil {
		return fresh(t)
	}
	root, origin := t.TempDir(), t.TempDir()
	if err := os.CopyFS(root, seed.checkout); err != nil {
		t.Fatal(err)
	}
	if err := os.CopyFS(origin, seed.origin); err != nil {
		t.Fatal(err)
	}
	Run(t, root, "remote", "set-url", "origin", origin)
	return root, origin
}
