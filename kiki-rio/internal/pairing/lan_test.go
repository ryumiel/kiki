package pairing

import (
	"errors"
	"testing"

	bolt "go.etcd.io/bbolt"
)

func TestUncertainLANWriteReopensAuthoritativePolicy(t *testing.T) {
	const address = "192.168.77.2:17323"
	ambiguous := errors.New("fixture commit outcome unavailable")
	for _, tc := range []struct {
		name   string
		commit bool
		want   string
	}{
		{name: "rolled back"},
		{name: "committed", commit: true, want: address},
	} {
		t.Run(tc.name, func(t *testing.T) {
			host, existing, _ := managementFixture(t)
			before := host.db
			host.mu.Lock()
			err := host.setLANAddress(address, func(apply func(*bolt.Tx) error) error {
				if tc.commit {
					if err := before.Update(apply); err != nil {
						return err
					}
					return ambiguous
				}
				return before.Update(func(tx *bolt.Tx) error {
					if err := apply(tx); err != nil {
						return err
					}
					return ambiguous
				})
			})
			pending := host.lanWriteUnknown
			host.mu.Unlock()
			if !errors.Is(err, ambiguous) || !pending {
				t.Fatalf("expected unknown outcome, got %v", err)
			}
			if got, err := host.LANAddress(); err != nil || got != tc.want || host.db == before || host.lanWriteUnknown {
				t.Fatalf("authority after reopening: %q, %v", got, err)
			}
			if got, err := host.Installations(); err != nil || len(got) != 2 {
				t.Fatalf("pairing state changed: %d records, %v", len(got), err)
			}
			conn, _ := managementPeer(t, host, existing.ID)
			if got := host.admit(existing, conn); got != "ok" {
				t.Fatal("reopening affected an existing credential")
			}
			if err := host.SetLANAddress(""); err != nil {
				t.Fatalf("disable after recovery: %v", err)
			}
		})
	}
}
