package lifecycle

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"os"
	"testing"

	"golang.org/x/sys/windows"
)

func TestWindowsManagementNamespace(t *testing.T) {
	const valid = "0123456789abcdef0123456789abcdef"
	for _, tc := range []struct {
		name, value, suffix      string
		present, fixture, reject bool
	}{
		{name: "ordinary distribution"},
		{name: "distribution rejects fixture selector", value: valid, present: true, reject: true},
		{name: "distribution rejects empty selector", present: true, reject: true},
		{name: "fixture requires selector", fixture: true, reject: true},
		{name: "fixture selects private suffix", value: valid, suffix: "-verify-" + valid, present: true, fixture: true},
		{name: "fixture rejects uppercase alias", value: "0123456789ABCDEF0123456789ABCDEF", present: true, fixture: true, reject: true},
		{name: "fixture rejects pipe syntax", value: valid[:29] + "/..", present: true, fixture: true, reject: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, err := managementSuffix(tc.value, tc.present, tc.fixture)
			if got != tc.suffix || (err != nil) != tc.reject {
				t.Fatalf("managementSuffix = %q, %v; want %q, rejection %t", got, err, tc.suffix, tc.reject)
			}
		})
	}
}

func TestWindowsVerificationLocksByNamespace(t *testing.T) {
	if !verificationBuild {
		t.Skip("requires the Windows Rio verification build")
	}
	a, b := verificationNative(t), verificationNative(t)
	for _, kind := range []string{"startup", "lease"} {
		t.Run(kind, func(t *testing.T) {
			first, err := a.lock(kind)
			if err != nil {
				t.Fatal(err)
			}
			defer first.Close()
			if duplicate, err := a.lock(kind); !errors.Is(err, errBusy) {
				if duplicate != nil {
					duplicate.Close()
				}
				t.Fatalf("same namespace did not remain exclusive: %v", err)
			}
			second, err := b.lock(kind)
			if err != nil {
				t.Fatalf("namespace B was blocked by A: %v", err)
			}
			defer second.Close()
		})
	}
}

func TestWindowsVerificationRetiresUnconfirmedChild(t *testing.T) {
	const child = "KIKI_RIO_TEST_UNCONFIRMED_CHILD"
	if name := os.Getenv(child); name != "" {
		// Announce actual entry without ever creating a management endpoint.
		ready, err := windows.OpenEvent(windows.EVENT_MODIFY_STATE, false, windows.StringToUTF16Ptr(name))
		if err != nil {
			t.Fatal(err)
		}
		defer windows.CloseHandle(ready)
		parent, err := windows.OpenProcess(windows.SYNCHRONIZE, false, uint32(os.Getppid()))
		if err != nil {
			t.Fatal(err)
		}
		defer windows.CloseHandle(parent)
		if err := windows.SetEvent(ready); err != nil {
			t.Fatal(err)
		}
		// The launcher must reap this child. If the test runner itself
		// crashes, do not leave the detached fixture behind.
		if _, err := windows.WaitForSingleObject(parent, windows.INFINITE); err != nil {
			t.Fatal(err)
		}
		return
	}
	if !verificationBuild {
		t.Skip("requires the Windows Rio verification build")
	}
	n := verificationNative(t)
	name := "Local\\KikiRioChildReady-" + os.Getenv(verificationNamespaceEnv)
	ready, err := windows.CreateEvent(nil, 1, 0, windows.StringToUTF16Ptr(name))
	if err != nil {
		t.Fatal(err)
	}
	defer windows.CloseHandle(ready)
	t.Setenv(child, name)
	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	var exited <-chan struct{}
	err = run(ctx, n, Config{Listen: "127.0.0.1:0", Provider: "deterministic"}, true, false,
		func(Config) (<-chan error, error) {
			done, err := n.spawn(executable, []string{"-test.run=^TestWindowsVerificationRetiresUnconfirmedChild$"})
			if err == nil {
				owned := *n.verificationLaunch
				exited = owned.exited
				t.Cleanup(func() {
					if err := owned.abort(); err != nil {
						t.Error(err)
					}
				})
				if state, err := windows.WaitForSingleObject(ready, uint32(messageTimeout.Milliseconds())); err != nil || state != windows.WAIT_OBJECT_0 {
					t.Fatalf("child did not reach readiness barrier: %d, %v", state, err)
				}
				cancel()
			}
			return done, err
		}, func(string) { t.Error("unconfirmed child reported readiness") })
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("expected canceled startup after spawn, got %v", err)
	}
	select {
	case <-exited:
	default:
		t.Fatal("failed Start returned before its owned child exited")
	}
	if _, err := inspect(t.Context(), n); !errors.Is(err, errAbsent) {
		t.Fatalf("unconfirmed child left a management endpoint: %v", err)
	}
}

func verificationNative(t *testing.T) native {
	t.Helper()
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		t.Fatal(err)
	}
	t.Setenv(verificationNamespaceEnv, hex.EncodeToString(id[:]))
	n, err := newNative()
	if err != nil {
		t.Fatal(err)
	}
	return n
}
