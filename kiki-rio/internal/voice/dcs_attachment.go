package voice

import (
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"strings"
	"time"
)

const dcsAttachmentPrefix = "integration-dcs:"
const dcsAttachmentSize = len(dcsAttachmentPrefix) + 32

// Both the incoming voice socket and outgoing Core socket are checked against
// the retained launcher. The Core independently confirms its attachment grant.
func IntegrationDCSListener(ctx context.Context, ln net.Listener, route *DCSRoute, owns func(net.Conn) bool) net.Listener {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	transport.DisableKeepAlives = true
	dial := transport.DialContext
	transport.DialContext = func(ctx context.Context, network, addr string) (net.Conn, error) {
		conn, err := dial(ctx, network, addr)
		if err != nil {
			return nil, err
		}
		// Darwin lists the server descriptor only once the Core accepts it.
		for !owns(conn) {
			select {
			case <-ctx.Done():
				conn.Close()
				return nil, errors.New("Core connection is outside the supervised launch")
			case <-time.After(5 * time.Millisecond):
			}
		}
		return conn, nil
	}
	client := *route.client
	client.Transport = transport
	return &integrationDCSListener{Listener: ln, ctx: ctx, route: route, client: &client, owns: owns}
}

type integrationDCSListener struct {
	net.Listener
	ctx    context.Context
	route  *DCSRoute
	client *http.Client
	owns   func(net.Conn) bool
}

type integrationDCSConn struct {
	net.Conn
	token  string
	client *http.Client
	ctx    context.Context
	cancel context.CancelFunc
}

func (c *integrationDCSConn) Close() error {
	c.cancel()
	return c.Conn.Close()
}

func (l *integrationDCSListener) Accept() (net.Conn, error) {
	for {
		conn, err := l.Listener.Accept()
		if err != nil {
			return nil, err
		}
		if l.owns(conn) {
			if attachment := l.authorize(conn); attachment != nil {
				return attachment, nil
			}
		}
		conn.Close()
	}
}

func (l *integrationDCSListener) authorize(conn net.Conn) *integrationDCSConn {
	ctx, cancel := context.WithTimeout(l.ctx, time.Second)
	defer cancel()
	deadline, _ := ctx.Deadline()
	if conn.SetReadDeadline(deadline) != nil {
		return nil
	}
	var preface [dcsAttachmentSize + 1]byte
	if _, err := io.ReadFull(conn, preface[:]); err != nil || preface[dcsAttachmentSize] != '\n' {
		return nil
	}
	token := string(preface[:dcsAttachmentSize])
	if !strings.HasPrefix(token, dcsAttachmentPrefix) {
		return nil
	}
	probe, err := l.route.connectAuthorized(ctx, token, l.client)
	if err != nil {
		return nil
	}
	probe.CloseNow()
	if ctx.Err() != nil || conn.SetReadDeadline(time.Time{}) != nil {
		return nil
	}
	lifetime, retire := context.WithCancel(l.ctx)
	return &integrationDCSConn{Conn: conn, token: token, client: l.client, ctx: lifetime, cancel: retire}
}
