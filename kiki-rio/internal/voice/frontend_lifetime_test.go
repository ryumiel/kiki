package voice

import (
	"bufio"
	"context"
	"io"
	"net"
	"testing"
	"time"
)

type retiredSetupProvider struct {
	streamingProvider
	ran    chan struct{}
	closed chan struct{}
}

func (p *retiredSetupProvider) run(context.Context, func(providerFact) bool) error {
	close(p.ran)
	return nil
}

func (p *retiredSetupProvider) close() {
	close(p.closed)
}

func testFrontendService(t *testing.T, owns func(net.Conn) bool, cfg serviceConfig) (context.Context, net.Listener, *io.PipeWriter, <-chan error) {
	t.Helper()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	reader, writer := io.Pipe()
	ctx, retire := WithFrontendLifetime(context.Background(), reader, owns)
	t.Cleanup(func() {
		retire()
		writer.Close()
		reader.Close()
		ln.Close()
	})
	result := make(chan error, 1)
	go func() { result <- serveTestVoice(ctx, ln, cfg) }()
	return ctx, ln, writer, result
}

func waitForFrontendSignal(t *testing.T, signal <-chan struct{}, description string) {
	t.Helper()
	select {
	case <-signal:
	case <-time.After(4 * time.Second):
		t.Fatal(description)
	}
}

func waitForFrontendStop(t *testing.T, result <-chan error) {
	t.Helper()
	select {
	case err := <-result:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(4 * time.Second):
		t.Fatal("service did not finish retirement")
	}
}

func expectFrontendClosed(t *testing.T, conn net.Conn) {
	t.Helper()
	if err := conn.SetReadDeadline(time.Now().Add(time.Second)); err != nil {
		t.Fatal(err)
	}
	var b [1]byte
	if n, err := conn.Read(b[:]); n != 0 || err == nil {
		t.Fatalf("unauthorized stream produced data: %d, %v", n, err)
	} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
		t.Fatal("unauthorized stream was left open")
	}
}

func TestFrontendRejectsUnverifiedSocketThenAdmitsVerifiedSocket(t *testing.T) {
	rejected := false
	_, ln, pipe, done := testFrontendService(t, func(net.Conn) bool {
		if rejected {
			return true
		}
		rejected = true
		return false
	}, serviceConfig{immediate: &responderProvider{}})
	denied, err := net.DialTimeout("tcp4", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer denied.Close()
	expectFrontendClosed(t, denied)

	allowed := realPeer(t, ln)
	allowed.status(nil, false, false)
	pipe.Close()
	waitForFrontendStop(t, done)
}

func TestFrontendRetiresWhileVerifiedSocketIsPendingAttachment(t *testing.T) {
	checking := make(chan struct{})
	release := make(chan struct{})
	defer func() {
		select {
		case <-release:
		default:
			close(release)
		}
	}()
	ctx, ln, pipe, done := testFrontendService(t, func(net.Conn) bool {
		close(checking)
		<-release
		return true
	}, serviceConfig{immediate: &responderProvider{}})
	pending, err := net.DialTimeout("tcp4", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer pending.Close()
	waitForFrontendSignal(t, checking, "ownership verification did not start")
	if _, err := io.WriteString(pending, "{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n"); err != nil {
		t.Fatal(err)
	}
	pipe.Close()
	waitForFrontendSignal(t, ctx.Done(), "retirement did not observe EOF")
	close(release)
	expectFrontendClosed(t, pending)
	waitForFrontendStop(t, done)
}

func TestFrontendCancelsAdmittedSetupAndDiscardsLateProvider(t *testing.T) {
	entered := make(chan struct{})
	canceled := make(chan struct{})
	release := make(chan struct{})
	defer func() {
		select {
		case <-release:
		default:
			close(release)
		}
	}()
	provider := &retiredSetupProvider{ran: make(chan struct{}), closed: make(chan struct{})}
	_, ln, pipe, done := testFrontendService(t, func(net.Conn) bool { return true }, serviceConfig{
		setupTimeout: 10 * time.Second,
		setup: func(ctx context.Context, _ object) (streamingProvider, error) {
			close(entered)
			<-ctx.Done()
			close(canceled)
			<-release
			return provider, nil
		},
	})
	p := realPeer(t, ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	waitForFrontendSignal(t, entered, "provider setup did not start")
	pipe.Close()
	waitForFrontendSignal(t, canceled, "retirement did not cancel provider setup")
	close(release)
	waitForFrontendSignal(t, provider.closed, "the late provider was not closed")
	expectFrontendClosed(t, p.c)
	waitForFrontendStop(t, done)
	select {
	case <-provider.ran:
		t.Fatal("late provider was published and began streaming")
	default:
	}
}

func TestFrontendRecoveryAttachesAfterPreviousWriterDrains(t *testing.T) {
	accepted := make(chan struct{}, 2)
	_, ln, pipe, done := testFrontendService(t, func(net.Conn) bool {
		accepted <- struct{}{}
		return true
	}, serviceConfig{immediate: &responderProvider{}})
	first := realPeer(t, ln)
	first.status(nil, false, false)
	waitForFrontendSignal(t, accepted, "initial connection was not verified")

	conn, err := net.DialTimeout("tcp4", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(2 * time.Second)); err != nil {
		t.Fatal(err)
	}
	recovery := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	recovery.send(object{"type": "hello", "request_id": 1, "version": 3})
	waitForFrontendSignal(t, accepted, "recovery connection was not verified")
	first.c.Close()
	recovery.read("hello_reply")
	recovery.status(nil, false, false)
	pipe.Close()
	waitForFrontendStop(t, done)
}

func TestFrontendDisconnectEndsOperationBeforeRecover(t *testing.T) {
	_, ln, pipe, done := testFrontendService(t, func(net.Conn) bool { return true },
		serviceConfig{immediate: &responderProvider{}})
	first := realPeer(t, ln)
	oldOperation := beginOperation(first)
	if oldOperation == nil {
		t.Fatal("first Start did not begin an operation")
	}
	first.c.Close()
	recovered := realPeer(t, ln)
	newOperation := beginOperation(recovered)
	if newOperation == nil || newOperation == oldOperation {
		t.Fatalf("explicit Start after Recover should begin a fresh operation: %v", newOperation)
	}
	pipe.Close()
	waitForFrontendStop(t, done)
}

func TestFrontendDisconnectCancelsPendingStartBeforeRecover(t *testing.T) {
	entered := make(chan struct{})
	canceled := make(chan struct{})
	release := make(chan struct{}, 1)
	defer close(release)
	provider := &retiredSetupProvider{ran: make(chan struct{}), closed: make(chan struct{})}
	_, ln, pipe, done := testFrontendService(t, func(net.Conn) bool { return true }, serviceConfig{
		setupTimeout: 15 * time.Second,
		setup: func(ctx context.Context, _ object) (streamingProvider, error) {
			close(entered)
			<-ctx.Done()
			close(canceled)
			<-release
			return provider, nil
		},
	})
	first := realPeer(t, ln)
	readyPeer(first, nil)
	first.send(object{"type": "start", "request_id": 3})
	waitForFrontendSignal(t, entered, "provider setup did not start")
	first.c.Close()
	recovered := realPeer(t, ln)
	readyPeer(recovered, nil)
	waitForFrontendSignal(t, canceled, "Disconnect did not cancel provider setup")
	release <- struct{}{}
	waitForFrontendSignal(t, provider.closed, "late provider result was not discarded")
	select {
	case <-provider.ran:
		t.Fatal("late provider began streaming")
	default:
	}
	recovered.send(object{"type": "media_ready", "request_id": 3, "ready": true})
	recovered.reply(3)
	recovered.status(nil, false, false)
	pipe.Close()
	waitForFrontendStop(t, done)
}
