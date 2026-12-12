package pairing

import (
	"encoding/binary"
	"errors"
	"net"
	"sort"
	"sync/atomic"
)

var ErrInstallationNotFound = errors.New("pairing installation not found")

// Installation describes a saved pairing without exposing authentication data.
type Installation struct {
	ID     string `json:"id"`
	Device string `json:"device"`
	App    string `json:"app"`
}

func ValidInstallationID(id string) bool {
	_, ok := decodeSized(id, 16)
	return ok
}

func (h *Host) Installations() ([]Installation, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return nil, ErrUnavailable
	}
	installations := make([]Installation, 0, len(h.store.state.Installations))
	for id, record := range h.store.state.Installations {
		handle := h.revocationHandle(id, record.Generation)
		installations = append(installations, Installation{ID: handle, Device: record.DeviceName, App: record.AppName})
	}
	sort.Slice(installations, func(i, j int) bool { return installations[i].ID < installations[j].ID })
	return installations, nil
}

// Derive a stable management selector for this exact enrollment. The selector
// does not authorize a request. The same-user management transport does that.
func (h *Host) revocationHandle(id string, generation uint64) string {
	input := binary.BigEndian.AppendUint64(h.pin[:32:32], generation)
	input = append(input, id...)
	digest := proof("enrollment revocation handle", input)
	return base64url.EncodeToString(digest[:16])
}

// On success Revoke returns the retirement acknowledgements for voice
// attachments it closed. The caller must wait outside the management locks.
func (h *Host) Revoke(handle string) ([]<-chan struct{}, error) {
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
	err := h.store.revoke(ref.installation, ref.generation)
	var retirements []<-chan struct{}
	// A confirmed rollback preserves the connection. An unknown outcome may
	// already have revoked this installation, so fence its transports too.
	if err == nil || errors.Is(err, errCommitUnknown) {
		retirements = h.disconnect(ref)
	}
	if err == nil {
		h.confirmRevocation(ref)
	} else if errors.Is(err, errCommitUnknown) {
		h.pendingRevocation = &ref
	}
	if errors.Is(err, errRejected) {
		return nil, ErrInstallationNotFound
	}
	if err != nil {
		return nil, ErrUnavailable
	}
	return retirements, nil
}

// EnrollmentRef is comparable and opaque. It identifies one enrollment within
// a Rio pairing host, including across that enrollment's reconnects.
type EnrollmentRef struct {
	installation string
	generation   uint64
}

// EnrollmentIdentity describes the authenticated enrollment on an attachment.
// DeviceID is routing metadata. Revoked closes only after confirmed removal,
// even when all of the enrollment's transports are already gone.
type EnrollmentIdentity struct {
	Ref         EnrollmentRef
	DeviceID    [16]byte
	HasDeviceID bool
	Revoked     <-chan struct{}
}

func (h *Host) enrollmentIdentity(ref EnrollmentRef, device routingDeviceID) EnrollmentIdentity {
	if h.revocations == nil {
		h.revocations = make(map[EnrollmentRef]chan struct{})
	}
	signal := h.revocations[ref]
	if signal == nil {
		signal = make(chan struct{})
		h.revocations[ref] = signal
	}
	return EnrollmentIdentity{Ref: ref, DeviceID: device.Value, HasDeviceID: device.Present, Revoked: signal}
}

func (h *Host) confirmRevocation(ref EnrollmentRef) {
	h.retireCoreGrant(ref)
	if signal := h.revocations[ref]; signal != nil {
		close(signal)
		delete(h.revocations, ref)
	}
}

type installationConn struct {
	bufferedConn
	host        *Host
	enrollment  EnrollmentRef
	identity    EnrollmentIdentity
	appName     string
	deviceName  string
	listener    *protectedListener
	shared      bool
	deviceAware bool
	revoked     atomic.Bool
	retired     chan struct{} // Set and closed under host.mu.
	coreGrant   *coreGrantLease
	coreRetired chan struct{} // Set and closed under host.mu.
}

func (h *Host) track(enrollment EnrollmentRef, conn *installationConn) {
	if h.connections == nil {
		h.connections = make(map[EnrollmentRef]map[*installationConn]struct{})
	}
	if h.connections[enrollment] == nil {
		h.connections[enrollment] = make(map[*installationConn]struct{})
	}
	conn.enrollment = enrollment
	h.connections[enrollment][conn] = struct{}{}
}

func (h *Host) disconnect(enrollment EnrollmentRef) []<-chan struct{} {
	var retirements []<-chan struct{}
	for conn := range h.connections[enrollment] {
		if ack := h.retire(conn); ack != nil {
			retirements = append(retirements, ack)
		}
	}
	return retirements
}

// Retire closes this listener and fences only connections accepted through it.
func (l *protectedListener) Retire() []<-chan struct{} {
	_ = l.Close()
	l.host.mu.Lock()
	defer l.host.mu.Unlock()
	var retirements []<-chan struct{}
	for _, connections := range l.host.connections {
		for conn := range connections {
			if conn.listener == l {
				if ack := l.host.retire(conn); ack != nil {
					retirements = append(retirements, ack)
				}
			}
		}
	}
	return retirements
}

func (h *Host) retire(conn *installationConn) <-chan struct{} {
	conn.revoked.Store(true)
	_ = conn.bufferedConn.Close()
	if conn.retired == nil {
		h.untrack(conn)
	}
	return conn.retired
}

func (c *installationConn) ClaimPairingAttachment() bool {
	c.host.mu.Lock()
	defer c.host.mu.Unlock()
	if c.revoked.Load() {
		return false
	}
	c.retired = make(chan struct{})
	return true
}

func (c *installationConn) PairingAttachmentRetired() {
	c.host.mu.Lock()
	defer c.host.mu.Unlock()
	c.host.untrack(c)
	c.finishCoreRelay()
	close(c.retired)
}

// SharedConversation reports the mode selected during protected authentication.
func (c *installationConn) SharedConversation() bool { return c.shared }

func (c *installationConn) PairingEnrollment() EnrollmentIdentity { return c.identity }

// PairingFeedbackEnrollment binds report access to the pinned host and
// installation lifetime. Supervised sockets have no such enrollment.
func (c *installationConn) PairingFeedbackEnrollment() ([32]byte, <-chan struct{}) {
	return c.host.pin, c.identity.Revoked
}

// PairingCapabilityEnrollment exposes only device-aware enrollments to voice.
func (c *installationConn) PairingCapabilityEnrollment() ([16]byte, <-chan struct{}) {
	if !c.identity.HasDeviceID {
		return [16]byte{}, nil
	}
	return c.identity.DeviceID, c.identity.Revoked
}

func (c *installationConn) PairingRosterNames() (app, device string) {
	return c.appName, c.deviceName
}

func (c *installationConn) PairingRevoked() bool {
	return c.revoked.Load()
}

func (c *installationConn) Read(p []byte) (int, error) {
	if c.PairingRevoked() {
		return 0, net.ErrClosed
	}
	n, err := c.bufferedConn.Read(p)
	if c.PairingRevoked() {
		return 0, net.ErrClosed
	}
	return n, err
}

func (c *installationConn) Write(p []byte) (int, error) {
	if c.PairingRevoked() {
		return 0, net.ErrClosed
	}
	return c.bufferedConn.Write(p)
}

func (c *installationConn) Close() error {
	err := c.bufferedConn.Close()
	c.host.mu.Lock()
	defer c.host.mu.Unlock()
	if c.retired == nil {
		c.host.untrack(c)
	}
	return err
}

func (h *Host) untrack(conn *installationConn) {
	delete(h.connections[conn.enrollment], conn)
	if len(h.connections[conn.enrollment]) == 0 {
		delete(h.connections, conn.enrollment)
	}
}
