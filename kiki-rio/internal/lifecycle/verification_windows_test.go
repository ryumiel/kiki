package lifecycle

import (
	"crypto/rand"
	"encoding/hex"
	"errors"
	"testing"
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
	fixture := func() native {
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
	a, b := fixture(), fixture()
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
