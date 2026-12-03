//go:build cgo && rio_control_verification

package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
)

const verifyControlEnv = "KIKI_RIO_VERIFY_CONTROL_DIR"

type verificationFixture struct {
	dir          string
	mayBeRunning bool
}

func (f *verificationFixture) cleanup(stop func(string) error) error {
	if f.mayBeRunning {
		// A detached child can still publish its socket after its launcher fails.
		if err := stop(f.dir); err != nil {
			return fmt.Errorf("retained fixture in %s after unconfirmed retirement: %w", f.dir, err)
		}
	}
	return os.RemoveAll(f.dir)
}

func TestDarwinVerificationControl(t *testing.T) {
	binary := filepath.Join(t.TempDir(), "kiki-rio")
	build := exec.CommandContext(t.Context(), "go", "build", "-tags=rio_control_verification", "-o", binary, ".")
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("build verification sidecar: %v\n%s", err, out)
	}
	run := func(dir, input string, args ...string) ([]byte, error) {
		ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		defer cancel()
		cmd := exec.CommandContext(ctx, binary, args...)
		cmd.Env = append(cmd.Environ(), verifyControlEnv+"="+dir)
		cmd.Stdin = strings.NewReader(input)
		out, err := cmd.CombinedOutput()
		return out, errors.Join(err, ctx.Err())
	}
	readStatus := func(dir string) (lifecycle.Status, error) {
		var status lifecycle.Status
		out, err := run(dir, "", "status")
		if err != nil {
			return status, fmt.Errorf("status: %w: %s", err, out)
		}
		return status, json.Unmarshal(out, &status)
	}
	stopFixture := func(dir string) error {
		out, err := run(dir, "y\n", "stop")
		if err != nil {
			return fmt.Errorf("stop: %w: %s", err, out)
		}
		if !bytes.HasSuffix(out, []byte("Rio stopped.\n")) {
			return fmt.Errorf("stop did not confirm retirement: %s", out)
		}
		return nil
	}

	newFixture := func(t *testing.T, pattern string) *verificationFixture {
		t.Helper()
		dir, err := os.MkdirTemp("/private/tmp", pattern)
		if err != nil {
			t.Fatal(err)
		}
		fixture := &verificationFixture{dir: dir}
		t.Cleanup(func() {
			if err := fixture.cleanup(stopFixture); err != nil {
				t.Error(err)
			}
		})
		return fixture
	}

	t.Run("rejects invalid directory before management", func(t *testing.T) {
		dir := newFixture(t, "kiki-rio.").dir
		long := newFixture(t, "kiki-rio."+strings.Repeat("x", 90)).dir
		if err := os.Chmod(dir, 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.Mkdir(filepath.Join(dir, "nested"), 0700); err != nil {
			t.Fatal(err)
		}
		link := dir + ".link"
		if err := os.Symlink(dir, link); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() {
			if err := os.Remove(link); err != nil {
				t.Error(err)
			}
		})
		for _, invalid := range []struct {
			name string
			path string
		}{
			{"missing setting", ""},
			{"relative", filepath.Base(dir)},
			{"missing directory", dir + ".absent"},
			{"non-private directory", dir},
			{"nested path", filepath.Join(dir, "nested")},
			{"unclean path", dir + "/nested/.."},
			{"symlink", link},
			{"overlong socket path", long},
		} {
			t.Run(invalid.name, func(t *testing.T) {
				for _, command := range []string{"start", "status", "stop"} {
					out, err := run(invalid.path, "", command)
					var exit *exec.ExitError
					if !errors.As(err, &exit) || exit.ExitCode() != 1 || !bytes.Contains(out, []byte(verifyControlEnv+":")) {
						t.Fatalf("%s did not reject the directory: %v: %s", command, err, out)
					}
				}
			})
		}
		for _, dir := range []string{dir, filepath.Join(dir, "nested"), long} {
			for _, name := range []string{"control.sock", "startup.lock", "lease.lock"} {
				if _, err := os.Lstat(filepath.Join(dir, name)); !os.IsNotExist(err) {
					t.Fatalf("invalid invocation created %s in %s: %v", name, dir, err)
				}
			}
		}
		if _, err := os.Lstat(dir + ".absent"); !os.IsNotExist(err) {
			t.Fatalf("missing directory was created: %v", err)
		}
	})

	t.Run("retains a directory until retirement is confirmed", func(t *testing.T) {
		fixture := newFixture(t, "kiki-rio.")
		// Model a launcher that returned before the child published its socket.
		fixture.mayBeRunning = true
		err := fixture.cleanup(stopFixture)
		fixture.mayBeRunning = false // this test did not launch a child
		if err == nil {
			t.Fatal("cleanup accepted an absent socket as proof of retirement")
		}
		if _, err := os.Lstat(fixture.dir); err != nil {
			t.Fatalf("cleanup removed the directory before retirement: %v", err)
		}
	})

	t.Run("starts and stops two independent managed sidecars", func(t *testing.T) {
		a, b := newFixture(t, "kiki-rio."), newFixture(t, "kiki-rio.")
		start := func(fixture *verificationFixture) lifecycle.Status {
			t.Helper()
			fixture.mayBeRunning = true
			dir := fixture.dir
			out, err := run(dir, "", "start", "-provider", "deterministic", "-listen", "127.0.0.1:0")
			if err != nil {
				t.Fatalf("start: %v: %s", err, out)
			}
			status, err := readStatus(dir)
			if err != nil {
				t.Fatal(err)
			}
			address, err := netip.ParseAddrPort(status.Address)
			if err != nil || address.Addr() != netip.MustParseAddr("127.0.0.1") || address.Port() == 0 ||
				status.State != "ready" || status.Instance == "" || status.Provider != "deterministic" ||
				string(out) != "Kiki Rio v3 listening on "+status.Address+"\n" {
				t.Fatalf("launcher and status did not identify the same ready loopback service: %q, %+v", out, status)
			}
			for name, kind := range map[string]os.FileMode{
				"control.sock": os.ModeSocket, "startup.lock": 0, "lease.lock": 0,
			} {
				fi, err := os.Lstat(filepath.Join(dir, name))
				if err != nil || fi.Mode().Type() != kind || fi.Mode().Perm() != 0600 {
					t.Fatalf("private %s is missing or has unexpected mode: %v, %v", name, fi, err)
				}
			}
			return status
		}
		stop := func(fixture *verificationFixture) {
			t.Helper()
			dir := fixture.dir
			if err := stopFixture(dir); err != nil {
				t.Fatal(err)
			}
			fixture.mayBeRunning = false
			if _, err := os.Lstat(filepath.Join(dir, "control.sock")); !os.IsNotExist(err) {
				t.Fatalf("stopped instance retains its socket: %v", err)
			}
			if _, err := readStatus(dir); err == nil {
				t.Fatal("status succeeded after the private socket retired")
			}
		}
		assertStillReady := func(dir string, before lifecycle.Status) {
			t.Helper()
			after, err := readStatus(dir)
			if err != nil || after.State != "ready" || after.Instance != before.Instance || after.Address != before.Address {
				t.Fatalf("the other instance changed: %+v, %v", after, err)
			}
		}
		first, second := start(a), start(b)
		if first.Instance == second.Instance || first.Address == second.Address {
			t.Fatalf("expected distinct loopback instances: %+v, %+v", first, second)
		}
		stop(a)
		assertStillReady(b.dir, second)
		restarted := start(a)
		stop(b)
		assertStillReady(a.dir, restarted)
		stop(a)
	})
}
