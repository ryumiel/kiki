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
	IntegrationDCSListener(ctx, nil, route, func(net.Conn) bool { return false })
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
