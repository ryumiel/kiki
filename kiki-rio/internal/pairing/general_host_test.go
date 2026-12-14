//go:build windows || (darwin && cgo)

package pairing

import (
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/general"
	bolt "go.etcd.io/bbolt"
)

func TestGeneralBeforeFirstAttachmentAndRestart(t *testing.T) {
	profile := newShortClient(t)
	host, err := OpenHost(profile)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		_ = host.Close()
		if err := profile.remove("host"); err != nil {
			t.Error(err)
		}
	})
	read := func(h *Host) general.Snapshot {
		t.Helper()
		var snapshot general.Snapshot
		if err := h.db.View(func(tx *bolt.Tx) error {
			var err error
			snapshot, err = readGeneral(tx.Bucket([]byte(snapshotBucket)))
			return err
		}); err != nil {
			t.Fatal(err)
		}
		return snapshot
	}
	initial := read(host)
	if !initial.Valid() || initial.Settings != (general.Settings{Detail: "brief"}) {
		t.Fatal(initial)
	}
	var committed general.Snapshot
	if err := host.db.Update(func(tx *bolt.Tx) error {
		var err error
		committed, err = writeGeneral(tx.Bucket([]byte(snapshotBucket)), general.Settings{Profile: "Min", Persona: "Warm", Detail: "detailed"})
		return err
	}); err != nil {
		t.Fatal(err)
	}
	if err := host.Close(); err != nil {
		t.Fatal(err)
	}
	reopened, err := OpenHost(profile)
	if err != nil {
		t.Fatal(err)
	}
	defer reopened.Close()
	if got := read(reopened); got != committed {
		t.Fatal(got)
	}
}
