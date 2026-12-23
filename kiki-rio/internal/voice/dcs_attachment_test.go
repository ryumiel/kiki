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
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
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
	accepted := make(chan struct{})
	IntegrationDCSListener(ctx, nil, route, unowned, func(ctx context.Context, conn net.Conn) bool {
		select {
		case <-accepted:
			return unowned(conn)
		case <-ctx.Done():
			return false
		}
	})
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
	close(accepted)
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

func TestOwnedDCSSetupResultIsRejectedAfterAdmissionCloses(t *testing.T) {
	ctx, stop := context.WithTimeout(context.Background(), 3*time.Second)
	defer stop()
	revoke := make(chan struct{})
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
		if _, err := coreRead(ctx, ws); err != nil {
			return
		}
		if writeJSONMessage(ctx, ws, object{"type": "handshake", "role": "core", "version": coreVersion}) != nil {
			return
		}
		health, err := coreRead(ctx, ws)
		if err != nil || writeJSONMessage(ctx, ws, object{"type": "health_ack", "timestamp": health["timestamp"]}) != nil {
			return
		}
		select {
		case <-revoke:
		case <-ctx.Done():
		}
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	provider := &retiredSetupProvider{ran: make(chan struct{}), closed: make(chan struct{})}
	var reply object
	s := &voiceService{ctx: ctx, events: make(chan any, 16), config: serviceConfig{dcs: route, setup: func(context.Context, object) (streamingProvider, error) {
		return provider, nil
	}}}
	p := &voiceAttachment{
		conn: &integrationDCSConn{ctx: ctx, client: route.client, token: dcsAttachmentPrefix + strings.Repeat("1", 32)},
		attachment: &attachment{hello: true, session: &s.state, send: func(message object) error {
			if message["type"] == "reply" {
				reply = message
			}
			return nil
		}},
	}
	setup, stopSetup := context.WithCancel(ctx)
	defer stopSetup()
	op := &voiceOperation{origin: p, ctx: ctx, setupCtx: setup, stopSetup: stopSetup, cancel: stop,
		start: command{data: object{"request_id": 17}}}
	s.operation, s.current = op, p
	s.startProviderSetup(op)
	for {
		select {
		case event := <-s.events:
			result, ok := event.(setupResult)
			if !ok {
				continue
			}
			if result.err != nil || result.admission == nil || result.admission.Err() != nil {
				t.Fatalf("setup did not return a live success: %v", result.err)
			}
			close(revoke)
			select {
			case <-result.admission.Done():
			case <-ctx.Done():
				t.Fatal("admission closure was not observed")
			}
			s.setupFinished(result)
			waitForFrontendSignal(t, provider.closed, "revoked setup provider was not closed")
			select {
			case <-provider.ran:
				t.Fatal("revoked provider was activated")
			default:
			}
			if reply["result"] != "not_ready" || reply["request_id"] != 17 || s.operation != nil {
				t.Fatalf("revoked setup produced an unexpected reply: %v", reply)
			}
			s.workers.Wait()
			return
		case <-ctx.Done():
			t.Fatal("provider setup did not produce a result")
		}
	}
}

type dcsResultWriterFixture struct {
	streamingProvider
	wrote bool
}

func (p *dcsResultWriterFixture) writeAction(context.Context, providerAction) error {
	p.wrote = true
	return nil
}

func TestOwnedDCSVoiceEOFRevokesPendingProviderResultBeforeActorDetach(t *testing.T) {
	ctx, stop := context.WithTimeout(context.Background(), 3*time.Second)
	defer stop()
	listener, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	remote, err := net.DialTCP("tcp4", nil, listener.Addr().(*net.TCPAddr))
	if err != nil {
		t.Fatal(err)
	}
	defer remote.Close()
	local, err := listener.AcceptTCP()
	if err != nil {
		t.Fatal(err)
	}
	defer local.Close()
	lifetime, retire := context.WithCancel(ctx)
	defer retire()
	owned := &integrationDCSConn{Conn: local, ctx: lifetime, cancel: retire}
	epoch := &deliveryEpoch{}
	var voicePublications int
	peer := &voiceAttachment{conn: owned, epoch: epoch, attachment: &attachment{ready: true, hello: true, send: func(object) error {
		voicePublications++
		return nil
	}}}
	turn := &dcsTurn{attachment: owned, ctx: lifetime}
	op := &voiceOperation{origin: peer, ctx: lifetime, writes: make(chan providerAction, 1)}
	g := &generation{origin: peer, epoch: epoch, dcs: turn, token: 7}
	beforeWrite, continueWrite := make(chan struct{}), make(chan struct{})
	s := &voiceService{ctx: ctx, current: peer, operation: op, generation: g, events: make(chan any, 4),
		config: serviceConfig{beforeProviderWrite: func(context.Context, providerActionID) bool {
			close(beforeWrite)
			<-continueWrite
			return true
		}}}
	call := &calls.Call{Name: "execute_comm", CallID: "fixture-call"}
	g.tools.Admit(call, nil, false)
	result := object{"outcome": "executed", "trace_id": "fixture-trace", "intent": "fixture-intent"}
	op.writes <- providerAction{providerActionID: providerActionID{kind: providerCreate, turn: g.token},
		route: turn, tool: call, toolResult: result, dispatch: &providerDispatch{}}
	writer := &dcsResultWriterFixture{}
	writerDone := make(chan struct{})
	go func() {
		defer close(writerDone)
		s.writeProvider(op, writer)
	}()
	defer func() {
		close(continueWrite)
		waitForFrontendSignal(t, writerDone, "provider writer failed to retire")
		if writer.wrote {
			t.Error("retired tool result reached the provider writer")
		}
	}()
	select {
	case event := <-s.events:
		event.(providerWriteBegin).permit <- true
	case <-ctx.Done():
		t.Fatal("provider result did not reach the write gate")
	}
	waitForFrontendSignal(t, beforeWrite, "provider writer did not reach the pre-write hook")
	peer.socket = &voiceSocket{Conn: owned}
	go s.readAttachment(peer, false)
	if err := remote.CloseWrite(); err != nil {
		t.Fatal(err)
	}
	select {
	case event := <-s.events:
		if _, ok := event.(readEnd); !ok || owned.ctx.Err() == nil {
			t.Fatal("reader queued EOF without revoking attachment")
		}
	case <-ctx.Done():
		t.Fatal("voice reader did not observe EOF")
	}
	if deadline, ok := ctx.Deadline(); ok {
		_ = remote.SetReadDeadline(deadline)
	}
	if count, err := remote.Read(make([]byte, 1)); count != 0 || !errors.Is(err, io.EOF) {
		t.Fatalf("retired voice socket remained writable: count %d, error %v", count, err)
	}
	// The actor still has the old operation. A late result can settle in the
	// ledger but must not schedule a continuation or replay the command.
	s.onDCSToolResult(dcsToolResult{operation: op, generation: g, call: call, result: result})
	if len(s.outcomes) != 1 || len(op.writes) != 0 || voicePublications != 0 {
		t.Fatal("late result did not settle exclusively in the ledger")
	}
}

func TestOwnedDCSRetirementClosesUpgradedProviderTransport(t *testing.T) {
	ctx, stop := context.WithTimeout(context.Background(), 3*time.Second)
	defer stop()
	fromProvider := make(chan string, 4)
	provider := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer conn.CloseNow()
		for {
			_, data, err := conn.Read(ctx)
			if err != nil {
				fromProvider <- ""
				return
			}
			fromProvider <- string(data)
		}
	}))
	defer provider.Close()
	voice, peer := net.Pipe()
	defer peer.Close()
	lifetime, retire := context.WithCancel(ctx)
	owner := &integrationDCSConn{Conn: voice, ctx: lifetime, cancel: retire}
	defer owner.Close()
	setup, stopSetup := context.WithCancel(context.WithValue(lifetime, coreAttachmentContextKey{}, owner))
	defer stopSetup()
	client := providerUpgradeClient(setup, provider.Client())
	conn, _, err := websocket.Dial(setup, "ws"+strings.TrimPrefix(provider.URL, "http"), &websocket.DialOptions{HTTPClient: client})
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	stopSetup()
	if err := conn.Write(ctx, websocket.MessageText, []byte("approved fixture frame")); err != nil {
		t.Fatal(err)
	}
	select {
	case msg := <-fromProvider:
		if msg != "approved fixture frame" {
			t.Fatalf("provider saw %q before retirement", msg)
		}
	case <-ctx.Done():
		t.Fatal("live provider frame was not delivered")
	}
	if err := owner.Close(); err != nil {
		t.Fatal(err)
	}
	// Use the caller's still-live context to test the upgraded transport's
	// lifetime fence independently of the WebSocket library's cancellation.
	if err := conn.Write(ctx, websocket.MessageText, []byte("retired fixture frame")); err == nil {
		t.Fatal("retired owner could still write to the provider")
	}
	select {
	case msg := <-fromProvider:
		if msg != "" {
			t.Fatalf("provider saw %q after retirement", msg)
		}
	case <-ctx.Done():
		t.Fatal("provider transport did not close")
	}
}

type ownedVoiceCloseFixture struct {
	net.Conn
	closing, finish chan struct{}
	writes          atomic.Int32
}

func (c *ownedVoiceCloseFixture) Close() error {
	close(c.closing)
	<-c.finish
	return c.Conn.Close()
}

func (c *ownedVoiceCloseFixture) Write(data []byte) (int, error) {
	c.writes.Add(1)
	return len(data), nil
}

func TestOwnedDCSRetirementRejectsQueuedVoiceOutcomeAtTransport(t *testing.T) {
	local, remote := net.Pipe()
	defer local.Close()
	defer remote.Close()
	lifetime, retire := context.WithCancel(context.Background())
	defer retire()
	raw := &ownedVoiceCloseFixture{Conn: local, closing: make(chan struct{}), finish: make(chan struct{})}
	conn := &integrationDCSConn{Conn: raw, ctx: lifetime, cancel: retire}
	closed := make(chan struct{})
	go func() {
		defer close(closed)
		_ = conn.Close()
	}()
	defer func() {
		close(raw.finish)
		waitForFrontendSignal(t, closed, "voice transport close did not finish")
	}()
	waitForFrontendSignal(t, raw.closing, "voice retirement did not reach the transport")

	// The actor queued this before retirement. The writer reaches the
	// transport while the underlying OS close is still pending.
	service := &voiceService{}
	peer := &voiceAttachment{conn: &savedProgramWriterConn{Conn: conn, write: conn.Write}}
	err := service.writeDeliveryMessage(peer, object{"type": "outcome"})
	if !errors.Is(err, net.ErrClosed) || raw.writes.Load() != 0 {
		t.Fatalf("queued outcome reached retired voice transport: %v, writes %d", err, raw.writes.Load())
	}
}
