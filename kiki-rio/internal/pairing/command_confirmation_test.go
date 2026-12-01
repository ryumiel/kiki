package pairing

import (
	"errors"
	"testing"
	"time"

	bolt "go.etcd.io/bbolt"
)

func TestCommandConfirmationDefaultPersistsExplicitFalse(t *testing.T) {
	host, _, _ := managementFixture(t)
	if got, err := host.commandConfirmationDefault(); err != nil || !got {
		t.Fatalf("missing setting: %t, %v", got, err)
	}
	if err := host.setCommandConfirmationDefault(false); err != nil {
		t.Fatal(err)
	}
	if err := host.Close(); err != nil {
		t.Fatal(err)
	}
	db, err := openPairingDB(host.path)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = db.Close() })
	host.db = db
	host.store = openFixtureStore(t, boltBackend{db}, time.Now)
	if got, err := host.commandConfirmationDefault(); err != nil || got {
		t.Fatalf("persisted false: %t, %v", got, err)
	}
	if err := host.setCommandConfirmationDefault(true); err != nil {
		t.Fatal(err)
	}
	if got, err := host.commandConfirmationDefault(); err != nil || !got {
		t.Fatalf("explicit true: %t, %v", got, err)
	}
	if got, err := host.Installations(); err != nil || len(got) != 2 {
		t.Fatalf("paired installations: %d, %v", len(got), err)
	}
}

func TestInvalidStoredCommandConfirmationDefaultIsUnavailable(t *testing.T) {
	host, _, _ := managementFixture(t)
	for _, raw := range []string{"", "null", "TRUE"} {
		if err := host.db.Update(func(tx *bolt.Tx) error {
			return tx.Bucket([]byte(snapshotBucket)).Put([]byte(commandConfirmationDefaultKey), []byte(raw))
		}); err != nil {
			t.Fatal(err)
		}
		if _, err := host.commandConfirmationDefault(); !errors.Is(err, ErrUnavailable) {
			t.Fatalf("stored value %q: %v", raw, err)
		}
	}
}
