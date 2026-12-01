package voice

import (
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"net/netip"
	"strings"
	"time"
)

const dcsAttachmentPrefix = "integration-dcs:"
const dcsAttachmentSize = len(dcsAttachmentPrefix) + 32
const dcsCorePeerTimeout = time.Second

// Both the incoming voice socket and outgoing Core socket are checked against
// the retained launcher. The Core independently confirms its attachment grant.
func IntegrationDCSListener(ctxForLaunch context.Context, ln net.Listener, route *DCSRoute, ownsVoice, ownsCore func(net.Conn) bool) net.Listener {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	transport.DisableKeepAlives = true
	transport.ResponseHeaderTimeout = providerIOTimeout
	dial := transport.DialContext
	transport.DialContext = func(request context.Context, network, addr string) (net.Conn, error) {
		if addr != route.controlAddr && addr != route.stateAddr {
			return nil, errors.New("unexpected Core endpoint")
		}
		// net/http detaches the dial from the request deadline. Bound native
		// peer discovery separately and cancel it when this launch retires.
		ctx, cancel := context.WithTimeout(request, dcsCorePeerTimeout)
		defer cancel()
		stop := context.AfterFunc(ctxForLaunch, cancel)
		defer stop()
		if err := ctxForLaunch.Err(); err != nil {
			return nil, err
		}
		conn, err := dial(ctx, network, addr)
		if err != nil {
			return nil, err
		}
		if !sameHostCoreSocket(conn, addr) {
			conn.Close()
			return nil, errors.New("Core connection is outside the configured local endpoint")
		}
		// Darwin lists the server descriptor only once the Core accepts it.
		for !ownsCore(conn) {
			select {
			case <-ctx.Done():
				conn.Close()
				return nil, errors.New("Core connection is outside the supervised launch")
			case <-time.After(5 * time.Millisecond):
			}
		}
		if err := ctx.Err(); err != nil {
			conn.Close()
			return nil, err
		}
		return conn, nil
	}
	// Snapshot, query and context-stream clients carry the general Core IPC
	// credential. They must verify the HTTP listener independently of WS.
	route.client.Transport = transport
	route.streamClient.Transport = transport
	return &integrationDCSListener{Listener: ln, ctx: ctxForLaunch, route: route, owns: ownsVoice}
}

func sameHostCoreSocket(conn net.Conn, expected string) bool {
	address, err := netip.ParseAddrPort(expected)
	local, localOK := conn.LocalAddr().(*net.TCPAddr)
	peer, peerOK := conn.RemoteAddr().(*net.TCPAddr)
	if err != nil || !address.Addr().Is4() || !localOK || !peerOK || address.Port() == 0 {
		return false
	}
	l, p := local.AddrPort(), peer.AddrPort()
	localMatches := l.Addr().Unmap() == address.Addr() || (address.Addr().IsLoopback() && l.Addr().Unmap().IsLoopback())
	return localMatches && p.Addr().Unmap() == address.Addr() &&
		l.Port() != 0 && l.Port() != p.Port() && p.Port() == address.Port()
}

type integrationDCSListener struct {
	net.Listener
	ctx   context.Context
	route *DCSRoute
	owns  func(net.Conn) bool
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
	probe, err := l.route.connectAuthorized(ctx, token, l.route.client)
	if err != nil {
		return nil
	}
	probe.CloseNow()
	if ctx.Err() != nil || conn.SetReadDeadline(time.Time{}) != nil {
		return nil
	}
	lifetime, retire := context.WithCancel(l.ctx)
	return &integrationDCSConn{Conn: conn, token: token, client: l.route.client, ctx: lifetime, cancel: retire}
}
