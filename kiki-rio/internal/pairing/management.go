package pairing

import (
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
		installations = append(installations, Installation{ID: id, Device: record.DeviceName, App: record.AppName})
	}
	sort.Slice(installations, func(i, j int) bool { return installations[i].ID < installations[j].ID })
	return installations, nil
}

// On success Revoke returns the retirement acknowledgements for voice
// attachments it closed. The caller must wait outside the management locks.
func (h *Host) Revoke(id string) ([]<-chan struct{}, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return nil, ErrUnavailable
	}
	err := h.store.revoke(id)
	var retirements []<-chan struct{}
	// A confirmed rollback preserves the connection. An unknown outcome may
	// already have revoked this installation, so fence its transports too.
	if err == nil || errors.Is(err, errCommitUnknown) {
		retirements = h.disconnect(id)
	}
	if errors.Is(err, errRejected) {
		return nil, ErrInstallationNotFound
	}
	if err != nil {
		return nil, ErrUnavailable
	}
	return retirements, nil
}

type installationConn struct {
	bufferedConn
	host     *Host
	id       string
	listener *protectedListener
	shared   bool
	revoked  atomic.Bool
	retired  chan struct{} // Set and closed under host.mu.
}

func (h *Host) track(id string, conn *installationConn) {
	if h.connections == nil {
		h.connections = make(map[string]map[*installationConn]struct{})
	}
	if h.connections[id] == nil {
		h.connections[id] = make(map[*installationConn]struct{})
	}
	h.connections[id][conn] = struct{}{}
}

func (h *Host) disconnect(id string) []<-chan struct{} {
	var retirements []<-chan struct{}
	for conn := range h.connections[id] {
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
	close(c.retired)
}

// SharedConversation reports the mode selected during protected authentication.
func (c *installationConn) SharedConversation() bool { return c.shared }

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
	delete(h.connections[conn.id], conn)
	if len(h.connections[conn.id]) == 0 {
		delete(h.connections, conn.id)
	}
}
