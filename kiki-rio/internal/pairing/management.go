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

func (h *Host) Revoke(id string) error {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return ErrUnavailable
	}
	err := h.store.revoke(id)
	// A confirmed rollback preserves the connection. An unknown outcome may
	// already have revoked this installation, so fence its transports too.
	if err == nil || errors.Is(err, errCommitUnknown) {
		h.disconnect(id)
	}
	if errors.Is(err, errRejected) {
		return ErrInstallationNotFound
	}
	if err != nil {
		return ErrUnavailable
	}
	return nil
}

type installationConn struct {
	bufferedConn
	host    *Host
	id      string
	revoked atomic.Bool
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

func (h *Host) disconnect(id string) {
	for conn := range h.connections[id] {
		conn.revoked.Store(true)
		_ = conn.bufferedConn.Close()
	}
	delete(h.connections, id)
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
	delete(c.host.connections[c.id], c)
	if len(c.host.connections[c.id]) == 0 {
		delete(c.host.connections, c.id)
	}
	return err
}
