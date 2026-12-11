package voice

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"io"
	"net"
	"sync"
)

type frontendLifetimeKey struct{}
type supervisedRelayKey struct{}
type supervisedFrontendKey struct{}

// WithSupervisedFrontend allows only the verified launcher to author a
// shared General definition, without granting authority to relay Core calls.
func WithSupervisedFrontend(ctx context.Context) context.Context {
	return context.WithValue(ctx, supervisedFrontendKey{}, true)
}

// WithSupervisedRelay enables shared framing only for the native launcher
// socket admitted by WithFrontendLifetime.
func WithSupervisedRelay(ctx context.Context) context.Context {
	return context.WithValue(ctx, supervisedRelayKey{}, true)
}

// supervisedFrontendConn carries one connection-local enrollment. The listener
// creates it only after verifying that the launcher owns the native socket.
type supervisedFrontendConn struct {
	*integrationDCSConn
	device [16]byte
}

func newSupervisedFrontendConn(ctx context.Context, conn net.Conn) *supervisedFrontendConn {
	lifetime, cancel := context.WithCancel(ctx)
	peer := &supervisedFrontendConn{
		integrationDCSConn: &integrationDCSConn{Conn: conn, ctx: lifetime, cancel: cancel},
	}
	rand.Read(peer.device[:])
	return peer
}

func (c *supervisedFrontendConn) SharedConversation() bool { return true }
func (c *supervisedFrontendConn) PairingRevoked() bool     { return c.ctx.Err() != nil }
func (c *supervisedFrontendConn) ClaimPairingAttachment() bool {
	return c.ctx.Err() == nil
}
func (c *supervisedFrontendConn) PairingAttachmentRetired() {}

func (c *supervisedFrontendConn) PairingCapabilityEnrollment() ([16]byte, <-chan struct{}) {
	return c.device, c.ctx.Done()
}

// Only an Integration launcher receives a Core relay grant.
type supervisedRelayConn struct {
	*supervisedFrontendConn
}

func newSupervisedRelayConn(ctx context.Context, conn net.Conn) *supervisedRelayConn {
	return &supervisedRelayConn{newSupervisedFrontendConn(ctx, conn)}
}

func (c *supervisedRelayConn) ClaimCoreRelay() (string, string, <-chan struct{}, func(func() bool) bool, func()) {
	return hex.EncodeToString(c.device[:]), "Local Core", c.ctx.Done(), func(begin func() bool) bool {
		c.mu.Lock()
		defer c.mu.Unlock()
		return c.ctx.Err() == nil && begin()
	}, nil
}

// Both supervised launch modes have the same provider transport fence.
func supervisedVoiceOwner(conn net.Conn) *integrationDCSConn {
	switch peer := conn.(type) {
	case *integrationDCSConn:
		return peer
	case *supervisedFrontendConn:
		return peer.integrationDCSConn
	case *supervisedRelayConn:
		return peer.integrationDCSConn
	default:
		return nil
	}
}

type frontendLifetime struct {
	mu         sync.Mutex
	retired    bool
	connection net.Conn
	cancel     context.CancelFunc
	owns       func(net.Conn) bool
}

// WithFrontendLifetime scopes admission to an opt-in child of the verified launcher.
// An EOF, read error or unexpected byte on the inherited pipe retires the launch.
func WithFrontendLifetime(ctx context.Context, pipe io.Reader, owns func(net.Conn) bool) (context.Context, func()) {
	ctx, cancel := context.WithCancel(ctx)
	lifetime := &frontendLifetime{cancel: cancel, owns: owns}
	go func() {
		var signal [1]byte
		_, _ = io.ReadFull(pipe, signal[:])
		lifetime.retire()
	}()
	return context.WithValue(ctx, frontendLifetimeKey{}, lifetime), lifetime.retire
}

func (f *frontendLifetime) retire() {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.retired {
		return
	}
	// Closing the stream before releasing the admission lock fences output
	// already queued by the service, independently of event selection.
	if f.connection != nil {
		_ = f.connection.Close()
		f.connection = nil
	}
	f.retired = true
	f.cancel()
}

func (f *frontendLifetime) whileActive(effect func()) bool {
	if f == nil {
		effect()
		return true
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.retired {
		return false
	}
	effect()
	return true
}
