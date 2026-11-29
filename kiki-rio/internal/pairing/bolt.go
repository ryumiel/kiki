package pairing

import (
	"bytes"
	"encoding/gob"
	"errors"

	bolt "go.etcd.io/bbolt"
)

const (
	snapshotBucket = "rio-pairing"
	snapshotKey    = "snapshot"
)

// The host will own opening and protecting the database. The adapter only
// accesses an initialized snapshot on the supplied handle.
type boltBackend struct {
	db *bolt.DB
}

func (b boltBackend) load() (state snapshot, err error) {
	err = b.db.View(func(tx *bolt.Tx) error {
		state, err = readSnapshot(tx)
		return err
	})
	return state, err
}

func (b boltBackend) commit(previous, next snapshot, check func() error) error {
	readyToCommit := false
	err := b.db.Update(func(tx *bolt.Tx) error {
		current, err := readSnapshot(tx)
		if err != nil {
			return errors.Join(errCommitUnknown, err)
		}
		if !current.equal(previous) {
			return errors.Join(errCommitUnknown, errUnexpectedSnapshot)
		}
		if err := putSnapshot(tx.Bucket([]byte(snapshotBucket)), next); err != nil {
			return errors.Join(errCommitNotApplied, err)
		}
		if check != nil {
			if err := check(); err != nil {
				return err
			}
		}
		readyToCommit = true
		return nil
	})
	switch {
	case err == nil:
		return nil
	case readyToCommit:
		return errors.Join(errCommitUnknown, err)
	case errors.Is(err, errCommitUnknown), errors.Is(err, errRejected):
		return err
	default:
		return errors.Join(errCommitNotApplied, err)
	}
}

func readSnapshot(tx *bolt.Tx) (snapshot, error) {
	var state snapshot
	bucket := tx.Bucket([]byte(snapshotBucket))
	if bucket == nil {
		return state, errInvalidSnapshot
	}
	data := bytes.NewReader(bucket.Get([]byte(snapshotKey)))
	if err := gob.NewDecoder(data).Decode(&state); err != nil || data.Len() != 0 || !state.valid() {
		return snapshot{}, errInvalidSnapshot
	}
	return state, nil
}

func putSnapshot(bucket *bolt.Bucket, state snapshot) error {
	var encoded bytes.Buffer
	if err := gob.NewEncoder(&encoded).Encode(state); err != nil {
		return err
	}
	return bucket.Put([]byte(snapshotKey), encoded.Bytes())
}
