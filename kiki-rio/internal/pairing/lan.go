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
	return h.db.Update(func(tx *bolt.Tx) error {
		bucket := tx.Bucket([]byte(snapshotBucket))
		if bucket == nil {
			return ErrUnavailable
		}
		if address == "" {
			return bucket.Delete([]byte(lanAddressKey))
		}
		return bucket.Put([]byte(lanAddressKey), []byte(address))
	})
}
