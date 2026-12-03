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

	newDirectory := func(t *testing.T, pattern string) string {
		t.Helper()
		dir, err := os.MkdirTemp("/private/tmp", pattern)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() {
			socket := filepath.Join(dir, "control.sock")
			if _, err := os.Lstat(socket); err == nil {
				if out, err := run(dir, "y\n", "stop"); err != nil {
					t.Errorf("stop fixture in %s: %v: %s", dir, err, out)
					return
				}
			} else if !os.IsNotExist(err) {
				t.Errorf("inspect fixture socket in %s: %v", dir, err)
				return
			}
			if err := os.RemoveAll(dir); err != nil {
				t.Error(err)
			}
		})
		return dir
	}

	t.Run("rejects invalid directory before management", func(t *testing.T) {
		dir := newDirectory(t, "kiki-rio.")
		long := newDirectory(t, "kiki-rio."+strings.Repeat("x", 90))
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

	t.Run("starts and stops two independent managed sidecars", func(t *testing.T) {
		a, b := newDirectory(t, "kiki-rio."), newDirectory(t, "kiki-rio.")
		start := func(dir string) lifecycle.Status {
			t.Helper()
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
		stop := func(dir string) {
			t.Helper()
			out, err := run(dir, "y\n", "stop")
			if err != nil || !bytes.HasSuffix(out, []byte("Rio stopped.\n")) {
				t.Fatalf("stop: %v: %s", err, out)
			}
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
		assertStillReady(b, second)
		restarted := start(a)
		stop(b)
		assertStillReady(a, restarted)
		stop(a)
	})
}
