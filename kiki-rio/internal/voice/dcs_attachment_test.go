package voice

import (
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type fixtureSocketAddrs struct {
	net.Conn
	local, peer *net.TCPAddr
}

func (c fixtureSocketAddrs) LocalAddr() net.Addr  { return c.local }
func (c fixtureSocketAddrs) RemoteAddr() net.Addr { return c.peer }

func TestSupervisedDCSCoreSocketRequiresConfiguredSameHostPeer(t *testing.T) {
	const host = "192.0.2.4:7201"
	if _, err := NewDCSRoute("ws://"+host, "http://192.0.2.4:7202", fixtureToken); err == nil {
		t.Fatal("ordinary DCS accepted a concrete LAN bind")
	}
	route, err := NewSupervisedDCSRoute("ws://"+host, "http://192.0.2.4:7202")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := route.readCredential(context.Background()); err == nil {
		t.Fatal("supervised route fell back without an attachment")
	}
	ctx, stop := context.WithCancel(context.Background())
	defer stop()
	attachment := &integrationDCSConn{token: "integration-dcs:fixture-proof", ctx: ctx}
	request := context.WithValue(ctx, coreAttachmentContextKey{}, attachment)
	if token, err := route.readCredential(request); err != nil || token != attachment.token {
		t.Fatal("scoped credential unavailable for current attachment")
	}
	stop()
	if _, err := route.readCredential(request); err == nil {
		t.Fatal("retired read credential survived")
	}
	address := func(ip string, port int) *net.TCPAddr { return &net.TCPAddr{IP: net.ParseIP(ip), Port: port} }
	peer := address("192.0.2.4", 7201)
	if !sameHostCoreSocket(fixtureSocketAddrs{local: address("192.0.2.4", 52341), peer: peer}, host) ||
		sameHostCoreSocket(fixtureSocketAddrs{local: address("192.0.2.5", 52341), peer: peer}, host) ||
		sameHostCoreSocket(fixtureSocketAddrs{local: address("192.0.2.4", 52341), peer: peer}, "192.0.2.4:7202") {
		t.Fatal("concrete Core ownership transport admitted an inconsistent socket")
	}
}

func TestOwnedDCSCorePeerFailsClosedWithoutSendingCredential(t *testing.T) {
	core, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer core.Close()
	ctx, stop := context.WithCancel(context.Background())
	defer stop()
	host := core.Addr().String()
	route, err := NewDCSRoute("ws://"+host, "http://"+host, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	// No listener is consumed by this test. Installation changes neither an
	// operating profile nor a real socket; the target below is fixture-owned.
	unowned := func(net.Conn) bool { return false }
	IntegrationDCSListener(ctx, nil, route, unowned, unowned)
	requestCtx, cancel := context.WithTimeout(ctx, 100*time.Millisecond)
	defer cancel()
	requestResult := make(chan error, 1)
	go func() {
		_, err := route.readContext(requestCtx)
		requestResult <- err
	}()
	if err := core.(*net.TCPListener).SetDeadline(time.Now().Add(2 * time.Second)); err != nil {
		t.Fatal(err)
	}
	conn, err := core.Accept()
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetReadDeadline(time.Now().Add(2 * time.Second)); err != nil {
		t.Fatal(err)
	}
	var data [1]byte
	if n, err := conn.Read(data[:]); n != 0 || !errors.Is(err, io.EOF) {
		t.Fatalf("unverified peer received %d bytes or was left unclosed: %v", n, err)
	}
	if err := <-requestResult; err == nil {
		t.Fatal("unverified Core request succeeded")
	}
}

func TestOwnedDCSBufferedStartRechecksRevokedAttachment(t *testing.T) {
	var setupCalls atomic.Int32
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/" {
			http.NotFound(w, r)
			return
		}
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		if _, err := coreRead(r.Context(), ws); err == nil {
			_ = writeJSONMessage(r.Context(), ws, object{"type": "shutdown"})
		}
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, stop := context.WithTimeout(context.Background(), 2*time.Second)
	defer stop()
	p := &voiceAttachment{conn: &integrationDCSConn{ctx: ctx, client: route.client, token: dcsAttachmentPrefix + strings.Repeat("1", 32)}}
	s := &voiceService{ctx: ctx, events: make(chan any, 16), config: serviceConfig{dcs: route, setup: func(context.Context, object) (streamingProvider, error) {
		setupCalls.Add(1)
		return nil, errors.New("provider setup must stay closed")
	}}}
	op := &voiceOperation{origin: p, ctx: ctx, setupCtx: ctx}
	s.startProviderSetup(op)
	for {
		select {
		case event := <-s.events:
			if result, ok := event.(setupResult); ok {
				if result.err == nil || setupCalls.Load() != 0 {
					t.Fatalf("revoked Start reached setup: %v, calls %d", result.err, setupCalls.Load())
				}
				stop()
				s.workers.Wait()
				return
			}
		case <-ctx.Done():
			t.Fatal("revoked Start did not settle")
		}
	}
}
