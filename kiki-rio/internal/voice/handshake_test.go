package voice

import (
	"bufio"
	"context"
	"errors"
	"io"
	"net"
	"os"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
)

type pipeListener struct {
	conn      chan net.Conn
	closed    chan struct{}
	closeOnce sync.Once
}

func (p *pipeListener) Accept() (net.Conn, error) {
	select {
	case c := <-p.conn:
		return c, nil
	case <-p.closed:
		return nil, net.ErrClosed
	}
}
func (p *pipeListener) Close() error   { p.closeOnce.Do(func() { close(p.closed) }); return nil }
func (p *pipeListener) Addr() net.Addr { return &net.TCPAddr{} }

type readErrorConn struct {
	net.Conn
	readError chan<- error
}

func (c readErrorConn) Read(b []byte) (int, error) {
	n, err := c.Conn.Read(b)
	if err != nil {
		c.readError <- err
	}
	return n, err
}

func startPipe(t *testing.T, server net.Conn) func() {
	t.Helper()
	p := &pipeListener{conn: make(chan net.Conn, 1), closed: make(chan struct{})}
	p.conn <- server
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- Serve(ctx, p, DeterministicReply) }()
	return func() {
		cancel()
		if err := <-done; err != nil {
			t.Error(err)
		}
	}
}

func TestIncompleteHelloTimesOut(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		server, client := net.Pipe()
		defer client.Close()
		readError := make(chan error, 1)
		defer startPipe(t, readErrorConn{server, readError})()
		if _, err := io.WriteString(client, "{"); err != nil {
			t.Fatal(err)
		}
		select {
		case err := <-readError:
			if !errors.Is(err, os.ErrDeadlineExceeded) {
				t.Fatalf("incomplete hello: %v", err)
			}
		case <-time.After(helloTimeout + time.Second):
			t.Fatal("incomplete hello kept the attachment open")
		}
		if _, err := client.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
			t.Fatalf("attachment did not close: %v", err)
		}
	})
}

func TestHelloClearsReadDeadline(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		server, client := net.Pipe()
		defer client.Close()
		defer startPipe(t, server)()
		p := peer{t, client, bufio.NewReaderSize(client, maxLine)}
		p.send(object{"type": "hello", "request_id": 1, "version": 3})
		p.read("hello_reply")
		p.status(nil, false, false)
		time.Sleep(helloTimeout + time.Second)
		p.send(object{"type": "heartbeat"})
		p.read("heartbeat")
	})
}

func TestVoiceAttachmentCannotStopRio(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		listener := &pipeListener{conn: make(chan net.Conn, 1), closed: make(chan struct{})}
		done := make(chan error, 1)
		go func() { done <- Serve(ctx, listener, DeterministicReply) }()
		defer func() {
			cancel()
			if err := <-done; err != nil {
				t.Error(err)
			}
		}()
		attach := func() peer {
			t.Helper()
			server, client := net.Pipe()
			t.Cleanup(func() { client.Close() })
			client.SetDeadline(time.Now().Add(helloTimeout))
			listener.conn <- server
			p := peer{t, client, bufio.NewReaderSize(client, maxLine)}
			p.send(object{"type": "hello", "request_id": 1, "version": 3})
			p.read("hello_reply")
			return p
		}

		p := attach()
		p.status(nil, false, false)
		p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
		p.reply(2)
		p.status(nil, false, false)
		p.send(object{"type": "start", "request_id": 3})
		operationID := p.reply(3)["operation_id"]
		if !operation(operationID) {
			t.Fatalf("expected an active operation, got %v", operationID)
		}
		p.status(operationID, false, false)

		p.send(object{"type": "stop", "request_id": 4})
		if _, err := p.r.ReadByte(); !errors.Is(err, io.EOF) {
			t.Fatalf("voice Stop did not cause attachment rejection: %v", err)
		}
		synctest.Wait()

		reopened := attach()
		reopened.status(operationID, false, false)
		reopened.send(object{"type": "heartbeat"})
		reopened.read("heartbeat")
	})
}

func TestManagedHelloRegistersOnlyAdmittedWriter(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		listener := &pipeListener{conn: make(chan net.Conn, 1), closed: make(chan struct{})}
		ctx, cancel := context.WithCancel(context.Background())
		done := make(chan error, 1)
		var admissions, departures atomic.Int32
		go func() {
			done <- ServeManaged(ctx, listener, DeterministicReply, Lifecycle{
				Admit: func(_ net.Conn, reply func() error) (func(), error) {
					if admissions.Add(1) != 1 {
						return nil, errors.New("managed admission closed")
					}
					return func() { departures.Add(1) }, reply()
				},
			})
		}()
		defer func() {
			cancel()
			if err := <-done; err != nil {
				t.Error(err)
			}
		}()
		attach := func() peer {
			server, client := net.Pipe()
			t.Cleanup(func() { client.Close() })
			listener.conn <- server
			return peer{t, client, bufio.NewReaderSize(client, maxLine)}
		}
		first := attach()
		synctest.Wait()
		if admissions.Load() != 0 {
			t.Fatal("pending hello was admitted")
		}
		first.send(object{"type": "hello", "request_id": 1, "version": 3})
		first.read("hello_reply")
		first.status(nil, false, false)
		first.c.Close()
		synctest.Wait()
		if departures.Load() != 1 {
			t.Fatalf("admitted writer retired %d times", departures.Load())
		}

		second := attach()
		second.send(object{"type": "hello", "request_id": 1, "version": 3})
		if _, err := second.r.ReadByte(); !errors.Is(err, io.EOF) {
			t.Fatalf("fenced writer produced a reply: %v", err)
		}
		synctest.Wait()
		if admissions.Load() != 2 || departures.Load() != 1 {
			t.Fatalf("fenced writer changed membership: admissions=%d departures=%d", admissions.Load(), departures.Load())
		}
	})
}

func TestFailedManagedHelloDiscardsPipelinedCommands(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		listener := &pipeListener{conn: make(chan net.Conn, 1), closed: make(chan struct{})}
		ctx, cancel := context.WithCancel(context.Background())
		done := make(chan error, 1)
		admitting := make(chan struct{})
		reject := make(chan struct{})
		var attempts atomic.Int32
		go func() {
			done <- ServeManaged(ctx, listener, DeterministicReply, Lifecycle{
				Admit: func(_ net.Conn, reply func() error) (func(), error) {
					if attempts.Add(1) != 1 {
						return nil, reply()
					}
					close(admitting)
					select {
					case <-reject:
						return nil, errors.New("injected hello failure")
					case <-ctx.Done():
						return nil, ctx.Err()
					}
				},
			})
		}()
		defer func() {
			cancel()
			if err := <-done; err != nil {
				t.Error(err)
			}
		}()
		server, client := net.Pipe()
		defer client.Close()
		listener.conn <- server
		// One write makes the entire sequence available while hello is pending.
		pipeline := `{"type":"hello","request_id":1,"version":3}` + "\n" +
			`{"type":"media_ready","request_id":2,"ready":true}` + "\n" +
			`{"type":"start","request_id":3}` + "\n"
		if _, err := io.WriteString(client, pipeline); err != nil {
			t.Fatal(err)
		}
		<-admitting
		synctest.Wait()
		close(reject)
		if _, err := client.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
			t.Fatalf("failed hello left the attachment open: %v", err)
		}
		synctest.Wait()

		server, reopened := net.Pipe()
		defer reopened.Close()
		listener.conn <- server
		p := peer{t, reopened, bufio.NewReaderSize(reopened, maxLine)}
		p.send(object{"type": "hello", "request_id": 1, "version": 3})
		p.read("hello_reply")
		p.status(nil, false, false)
	})
}
