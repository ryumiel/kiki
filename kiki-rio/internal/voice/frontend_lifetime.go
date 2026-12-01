package voice

import (
	"context"
	"io"
	"net"
	"sync"
)

type frontendLifetimeKey struct{}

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
