package pairing

import bolt "go.etcd.io/bbolt"

const commandConfirmationDefaultKey = "command-confirmation-default"

// The claim uses only a value verified against this open DB. Recovery opens
// a different DB handle, so an old value cannot authorize a claim.
type commandConfirmationClaim struct {
	db      *bolt.DB
	enabled bool
}

func (h *Host) CommandConfirmationDefault(value *bool) (bool, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.applyCommandConfirmationDefault(value)
}

func (c *installationConn) CommandConfirmationDefault(value *bool) (bool, error) {
	c.host.mu.Lock()
	defer c.host.mu.Unlock()
	if !c.confirmationSettingsAvailableLocked() {
		return false, ErrUnavailable
	}
	return c.host.applyCommandConfirmationDefault(value)
}

func (c *installationConn) confirmationSettingsAvailableLocked() bool {
	_, tracked := c.host.connections[c.enrollment][c]
	return tracked && !c.revoked.Load() && c.shared && c.retired != nil
}

// ClaimCommandConfirmationDefault orders a saved-program write with origin
// listener closure and both local and paired updates of the inherited default.
func (c *installationConn) ClaimCommandConfirmationDefault(expected bool, claim func() bool) bool {
	return c.claimSavedProgramAttachment(&expected, claim)
}

// ClaimSavedProgramAttachment orders a write with origin listener closure when
// the program uses a fixed confirmation policy.
func (c *installationConn) ClaimSavedProgramAttachment(claim func() bool) bool {
	return c.claimSavedProgramAttachment(nil, claim)
}

// The callback only claims the writer in memory. It must not perform I/O or
// re-enter the host or listener.
func (c *installationConn) claimSavedProgramAttachment(expected *bool, claim func() bool) bool {
	h := c.host
	h.mu.Lock()
	defer h.mu.Unlock()
	if !c.confirmationSettingsAvailableLocked() || c.listener == nil {
		return false
	}
	if expected != nil && (h.db == nil || h.confirmationClaim.db != h.db ||
		h.store.pending != nil || h.lanWriteUnknown || h.confirmationWriteUnknown ||
		h.confirmationClaim.enabled != *expected) {
		return false
	}
	// Close commits l.closed before Retire takes Host.mu to revoke the
	// individual connections, so both locks are required for the claim.
	listener := c.listener
	listener.mu.Lock()
	defer listener.mu.Unlock()
	return !listener.closed && claim()
}

func (h *Host) applyCommandConfirmationDefault(value *bool) (bool, error) {
	if value == nil {
		return h.commandConfirmationDefault()
	}
	return *value, h.setCommandConfirmationDefault(*value)
}

// commandConfirmationDefault reads the resolved value under the host lock.
func (h *Host) commandConfirmationDefault() (enabled bool, err error) {
	h.confirmationClaim = commandConfirmationClaim{}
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
	if err == nil {
		h.confirmationClaim = commandConfirmationClaim{db: h.db, enabled: enabled}
	}
	return enabled, err
}

// setCommandConfirmationDefault writes under the host lock. After an uncertain
// commit, the next operation reopens the database before using either setting.
func (h *Host) setCommandConfirmationDefault(enabled bool) error {
	h.confirmationClaim = commandConfirmationClaim{}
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
	if err == nil {
		h.confirmationClaim = commandConfirmationClaim{db: h.db, enabled: enabled}
	} else if readyToCommit {
		h.confirmationWriteUnknown = true
	}
	return err
}
