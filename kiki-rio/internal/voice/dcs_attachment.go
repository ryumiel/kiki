package voice

import (
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"sync"
	"time"
)

const dcsCorePeerTimeout = time.Second

type integrationDCSConn struct {
	net.Conn
	token    string
	client   *http.Client
	ctx      context.Context
	cancel   context.CancelFunc
	mu       sync.Mutex
	provider *ownedDCSProviderStream
}

func (c *integrationDCSConn) Close() error {
	provider, err := c.revokeAndCloseVoice()
	if provider != nil {
		_ = provider.Close()
	}
	return err
}

func (c *integrationDCSConn) Write(data []byte) (int, error) {
	c.mu.Lock()
	admitted := c.ctx.Err() == nil
	c.mu.Unlock()
	if !admitted {
		return 0, net.ErrClosed
	}
	return c.Conn.Write(data)
}

func (c *integrationDCSConn) revokeAndCloseVoice() (*ownedDCSProviderStream, error) {
	c.mu.Lock()
	c.cancel()
	provider := c.provider
	c.provider = nil
	c.mu.Unlock()
	return provider, c.Conn.Close()
}

// The provider codecs can encode or buffer a reply before writing it. Fence
// the upgraded transport itself so a canceled WebSocket write cannot flush
// buffered data on the retired attachment.
type ownedDCSProviderStream struct {
	io.ReadWriteCloser
	owner    *integrationDCSConn
	closed   sync.Once
	closeErr error
}

func (s *ownedDCSProviderStream) Write(data []byte) (int, error) {
	s.owner.mu.Lock()
	admitted := s.owner.provider == s && s.owner.ctx.Err() == nil
	s.owner.mu.Unlock()
	if !admitted {
		return 0, net.ErrClosed
	}
	// Close concurrently interrupts an admitted write. Never hold the
	// attachment lock across provider I/O.
	return s.ReadWriteCloser.Write(data)
}

func (s *ownedDCSProviderStream) Close() error {
	s.closed.Do(func() {
		s.owner.mu.Lock()
		if s.owner.provider == s {
			s.owner.provider = nil
		}
		s.owner.mu.Unlock()
		s.closeErr = s.ReadWriteCloser.Close()
	})
	return s.closeErr
}

type ownedDCSProviderTransport struct {
	http.RoundTripper
	owner *integrationDCSConn
}

func (t ownedDCSProviderTransport) RoundTrip(request *http.Request) (*http.Response, error) {
	if err := t.owner.ctx.Err(); err != nil {
		return nil, err
	}
	response, err := t.RoundTripper.RoundTrip(request)
	if err != nil || response.StatusCode != http.StatusSwitchingProtocols {
		return response, err
	}
	body, ok := response.Body.(io.ReadWriteCloser)
	if !ok {
		if response.Body != nil {
			_ = response.Body.Close()
		}
		return nil, errors.New("provider upgrade transport is unavailable")
	}
	stream := &ownedDCSProviderStream{ReadWriteCloser: body, owner: t.owner}
	t.owner.mu.Lock()
	if t.owner.ctx.Err() != nil || request.Context().Err() != nil {
		t.owner.mu.Unlock()
		_ = stream.Close()
		return nil, net.ErrClosed
	}
	previous := t.owner.provider
	t.owner.provider = stream
	t.owner.mu.Unlock()
	if previous != nil {
		// A new Start can reach its upgrade before the retired operation's
		// asynchronous Close has finished.
		_ = previous.Close()
	}
	response.Body = stream
	return response, nil
}

func providerUpgradeClient(ctx context.Context, client *http.Client) *http.Client {
	owner, _ := ctx.Value(coreAttachmentContextKey{}).(*integrationDCSConn)
	if owner == nil {
		return client
	}
	wrapped := *http.DefaultClient
	if client != nil {
		wrapped = *client
	}
	transport := wrapped.Transport
	if transport == nil {
		transport = http.DefaultTransport
	}
	wrapped.Transport = ownedDCSProviderTransport{RoundTripper: transport, owner: owner}
	return &wrapped
}
