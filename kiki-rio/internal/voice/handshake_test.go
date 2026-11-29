package voice

import (
	"bufio"
	"context"
	"errors"
	"io"
	"net"
	"os"
	"sync"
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
