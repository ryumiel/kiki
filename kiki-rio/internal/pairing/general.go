package pairing

import (
	"bytes"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"

	"github.com/ryumiel/kiki/kiki-rio/internal/general"
	bolt "go.etcd.io/bbolt"
)

var generalKey = []byte("general-settings/1")

func readGeneral(b *bolt.Bucket) (general.Snapshot, error) {
	var s general.Snapshot
	raw := b.Get(generalKey)
	if json.Unmarshal(raw, &s) != nil || !s.Valid() {
		return general.Snapshot{}, ErrUnavailable
	}
	// Only the canonical encoding written here is valid, including empty fields.
	encoded, _ := json.Marshal(s)
	if !bytes.Equal(raw, encoded) {
		return general.Snapshot{}, ErrUnavailable
	}
	return s, nil
}

func writeGeneral(b *bolt.Bucket, settings general.Settings) (general.Snapshot, error) {
	var nonce [16]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		return general.Snapshot{}, err
	}
	s := general.Snapshot{Revision: hex.EncodeToString(nonce[:]), Settings: settings}
	raw, err := json.Marshal(s)
	if err != nil {
		return general.Snapshot{}, err
	}
	return s, b.Put(generalKey, raw)
}

func initializeGeneral(db *bolt.DB) error {
	return db.Update(func(tx *bolt.Tx) error {
		b := tx.Bucket([]byte(snapshotBucket))
		if b == nil || b.Bucket(generalKey) != nil {
			return ErrUnavailable
		}
		if b.Get(generalKey) == nil {
			_, err := writeGeneral(b, general.Settings{Detail: "brief"})
			return err
		}
		_, err := readGeneral(b)
		return err
	})
}

// A failed metadata flush may leave a valid revision visible in the OS cache.
// Do not admit it until the reopened database has synchronized successfully.
func recoverGeneral(db *bolt.DB, syncDB func() error) error {
	if err := syncDB(); err != nil {
		return err
	}
	return db.View(func(tx *bolt.Tx) error {
		b := tx.Bucket([]byte(snapshotBucket))
		if b == nil {
			return ErrUnavailable
		}
		_, err := readGeneral(b)
		return err
	})
}

// GeneralSettings orders reads and conditional replacement with enrollment
// retirement. Only this connection's host can select the backing store.
func (c *installationConn) GeneralSettings(next *general.Snapshot) (general.Snapshot, string) {
	h := c.host
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return general.Snapshot{}, "unavailable"
	}
	if !c.confirmationSettingsAvailableLocked() {
		return general.Snapshot{}, "forbidden"
	}
	var current general.Snapshot
	result := "ok"
	apply := h.db.View
	if next != nil {
		if !next.Valid() {
			return general.Snapshot{}, "invalid"
		}
		apply = h.db.Update
	}
	pending := false
	err := apply(func(tx *bolt.Tx) error {
		b := tx.Bucket([]byte(snapshotBucket))
		if b == nil {
			return ErrUnavailable
		}
		var err error
		current, err = readGeneral(b)
		if err != nil || next == nil {
			return err
		}
		if current.Revision != next.Revision {
			result = "conflict"
			return nil
		}
		current, err = writeGeneral(b, next.Settings)
		pending = err == nil
		return err
	})
	if err != nil {
		h.generalWriteUnknown = pending
		return general.Snapshot{}, "unavailable"
	}
	if result != "ok" {
		return general.Snapshot{}, result
	}
	return current, result
}
