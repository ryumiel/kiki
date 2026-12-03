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

func TestConfirmationWriteClaimOrdersLocalAndPairedUpdates(t *testing.T) {
	for _, source := range []string{"local", "paired"} {
		t.Run(source, func(t *testing.T) {
			host, credential, _ := managementFixture(t)
			conn, _ := managementPeer(t, host)
			conn.listener = newConversationIngress(t, host)
			conn.shared = true
			if host.admit(credential, conn) != "ok" || !conn.ClaimPairingAttachment() {
				t.Fatal("unable to bind the protected fixture attachment")
			}
			set := host.CommandConfirmationDefault
			if source == "paired" {
				set = conn.CommandConfirmationDefault
			}
			off, on := false, true
			if _, err := set(&off); err != nil {
				t.Fatal(err)
			}
			if got, err := conn.CommandConfirmationDefault(nil); err != nil || got {
				t.Fatalf("prepare inherited off: %t %v", got, err)
			}
			if _, err := set(&on); err != nil {
				t.Fatal(err)
			}
			if conn.ClaimCommandConfirmationDefault(off, func() bool {
				t.Error("settings-first called the writer claim")
				return true
			}) {
				t.Fatal("settings-first allowed a stale write")
			}
			if _, err := set(&off); err != nil {
				t.Fatal(err)
			}
			started, updated := make(chan struct{}), make(chan error, 1)
			if !conn.ClaimCommandConfirmationDefault(off, func() bool {
				if host.mu.TryLock() {
					host.mu.Unlock()
					t.Error("writer claim is outside the settings lock")
				}
				go func() {
					close(started)
					_, err := set(&on)
					updated <- err
				}()
				<-started
				return true
			}) {
				t.Fatal("writer-first lost its valid claim")
			}
			select {
			case err := <-updated:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(time.Second):
				t.Fatal("claim retained host lock after returning")
			}
			if conn.ClaimCommandConfirmationDefault(off, func() bool { return true }) {
				t.Fatal("subsequent claim reused the superseded default")
			}
		})
	}
}
