package pairing

import bolt "go.etcd.io/bbolt"

const lanAddressKey = "lan-address"

func (h *Host) LANAddress() (address string, err error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return "", ErrUnavailable
	}
	err = h.db.View(func(tx *bolt.Tx) error {
		bucket := tx.Bucket([]byte(snapshotBucket))
		if bucket == nil {
			return ErrUnavailable
		}
		address = string(bucket.Get([]byte(lanAddressKey)))
		return nil
	})
	return address, err
}

func (h *Host) SetLANAddress(address string) error {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return ErrUnavailable
	}
	return h.setLANAddress(address, h.db.Update)
}

// setLANAddress runs under the host lock after the current handle is verified.
func (h *Host) setLANAddress(address string, update func(func(*bolt.Tx) error) error) error {
	readyToCommit := false
	err := update(func(tx *bolt.Tx) error {
		bucket := tx.Bucket([]byte(snapshotBucket))
		if bucket == nil {
			return ErrUnavailable
		}
		var err error
		if address == "" {
			err = bucket.Delete([]byte(lanAddressKey))
		} else {
			err = bucket.Put([]byte(lanAddressKey), []byte(address))
		}
		readyToCommit = err == nil
		return err
	})
	if err != nil && readyToCommit {
		h.lanWriteUnknown = true
	}
	return err
}
