package pairing

import (
	"encoding/binary"
	"encoding/hex"
	"errors"
	"sync"
)

type coreGrantLease struct {
	mu      sync.Mutex
	revoked chan struct{}
}

func (g *coreGrantLease) admit(begin func() bool) bool {
	g.mu.Lock()
	defer g.mu.Unlock()
	select {
	case <-g.revoked:
		return false
	default:
		return begin()
	}
}

// SetCoreRelay is invoked only by the same-user local management service.
// Management handles identify exact enrollment generations, not device names.
func (h *Host) SetCoreRelay(handle string, enabled bool) ([]<-chan struct{}, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return nil, ErrUnavailable
	}
	var ref EnrollmentRef
	for id, record := range h.store.state.Installations {
		if h.revocationHandle(id, record.Generation) == handle {
			if ref.installation != "" {
				return nil, ErrUnavailable
			}
			ref = EnrollmentRef{id, record.Generation}
		}
	}
	if ref.installation == "" {
		return nil, ErrInstallationNotFound
	}
	err := h.store.setCoreRelay(ref, enabled)
	var retired []<-chan struct{}
	if !enabled && (err == nil || errors.Is(err, errCommitUnknown)) {
		retired = h.retireCoreGrant(ref)
	}
	if errors.Is(err, errRejected) {
		return nil, ErrInstallationNotFound
	}
	if err != nil {
		return retired, ErrUnavailable
	}
	return retired, nil
}

func (h *Host) coreGrantForEnrollment(ref EnrollmentRef) *coreGrantLease {
	if h.coreGrants == nil {
		h.coreGrants = make(map[EnrollmentRef]*coreGrantLease)
	}
	if h.coreGrants[ref] == nil {
		h.coreGrants[ref] = &coreGrantLease{revoked: make(chan struct{})}
	}
	return h.coreGrants[ref]
}

func (h *Host) retireCoreGrant(ref EnrollmentRef) []<-chan struct{} {
	if grant := h.coreGrants[ref]; grant != nil {
		grant.mu.Lock()
		close(grant.revoked)
		grant.mu.Unlock()
		delete(h.coreGrants, ref)
	}
	var retired []<-chan struct{}
	for conn := range h.connections[ref] {
		if conn.coreRetired != nil {
			retired = append(retired, conn.coreRetired)
		}
	}
	return retired
}

// ClaimCoreRelay grants one voice attachment its separately revocable Core
// authority. A live connection cannot acquire a grant issued after reconnect.
func (c *installationConn) ClaimCoreRelay() (coreRef, name string, revoked <-chan struct{}, admit func(func() bool) bool, finished func()) {
	h := c.host
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() || c.coreGrant == nil || c.revoked.Load() ||
		c.retired == nil || c.coreRetired != nil || h.coreGrants[c.enrollment] != c.coreGrant {
		return "", "", nil, nil, nil
	}
	input := binary.BigEndian.AppendUint64(h.pin[:32:32], c.enrollment.generation)
	input = append(input, c.enrollment.installation...)
	digest := proof("enrollment core relay reference", input)
	c.coreRetired = make(chan struct{})
	return hex.EncodeToString(digest[:16]), c.deviceName, c.coreGrant.revoked, c.coreGrant.admit, func() {
		h.mu.Lock()
		defer h.mu.Unlock()
		c.finishCoreRelay()
	}
}

// Caller holds host.mu.
func (c *installationConn) finishCoreRelay() {
	if c.coreRetired != nil {
		close(c.coreRetired)
		c.coreRetired = nil
	}
}
