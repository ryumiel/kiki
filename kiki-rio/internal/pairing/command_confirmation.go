package pairing

import bolt "go.etcd.io/bbolt"

const commandConfirmationDefaultKey = "command-confirmation-default"

func (h *Host) CommandConfirmationDefault(value *bool) (bool, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.applyCommandConfirmationDefault(value)
}

func (c *installationConn) CommandConfirmationDefault(value *bool) (bool, error) {
	c.host.mu.Lock()
	defer c.host.mu.Unlock()
	if c.revoked.Load() || !c.shared || c.retired == nil {
		return false, ErrUnavailable
	}
	if _, tracked := c.host.connections[c.enrollment][c]; !tracked {
		return false, ErrUnavailable
	}
	return c.host.applyCommandConfirmationDefault(value)
}

func (h *Host) applyCommandConfirmationDefault(value *bool) (bool, error) {
	if value == nil {
		return h.commandConfirmationDefault()
	}
	return *value, h.setCommandConfirmationDefault(*value)
}

// commandConfirmationDefault reads the resolved value under the host lock.
func (h *Host) commandConfirmationDefault() (enabled bool, err error) {
	if !h.available() {
		return false, ErrUnavailable
	}
	err = h.db.View(func(tx *bolt.Tx) error {
		bucket := tx.Bucket([]byte(snapshotBucket))
		if bucket == nil {
			return ErrUnavailable
		}
		key := []byte(commandConfirmationDefaultKey)
		value := bucket.Get(key)
		if value == nil {
			if bucket.Bucket(key) != nil {
				return ErrUnavailable
			}
			enabled = true
			return nil
		}
		switch string(value) {
		case "true":
			enabled = true
		case "false":
		default:
			return ErrUnavailable
		}
		return nil
	})
	return enabled, err
}

// setCommandConfirmationDefault writes under the host lock. After an uncertain
// commit, the next operation reopens the database before using either setting.
func (h *Host) setCommandConfirmationDefault(enabled bool) error {
	if !h.available() {
		return ErrUnavailable
	}
	value := "false"
	if enabled {
		value = "true"
	}
	readyToCommit := false
	err := h.db.Update(func(tx *bolt.Tx) error {
		bucket := tx.Bucket([]byte(snapshotBucket))
		if bucket == nil {
			return ErrUnavailable
		}
		err := bucket.Put([]byte(commandConfirmationDefaultKey), []byte(value))
		readyToCommit = err == nil
		return err
	})
	if err != nil && readyToCommit {
		h.confirmationWriteUnknown = true
	}
	return err
}
