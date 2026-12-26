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
	owned := newSupervisedRelayConn(ctx, local)
	defer owned.Close()
	epoch := &deliveryEpoch{}
	var voicePublications int
	peer := &voiceAttachment{conn: owned, epoch: epoch, attachment: &attachment{ready: true, hello: true, send: func(object) error {
		voicePublications++
		return nil
	}}}
	turn := &dcsTurn{ctx: owned.ctx}
	op := &voiceOperation{origin: peer, ctx: owned.ctx, writes: make(chan providerAction, 1)}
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
