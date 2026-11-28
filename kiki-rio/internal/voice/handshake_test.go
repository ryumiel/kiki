package voice

import (
	"bufio"
	"context"
	"errors"
	"io"
	"net"
	"os"
	"testing"
	"testing/synctest"
	"time"
)

func TestIncompleteHelloTimesOut(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		server, client := net.Pipe()
		defer client.Close()
		done := make(chan error, 1)
		go func() { done <- serveConn(context.Background(), server, &conversation{}, DeterministicReply) }()

		if _, err := io.WriteString(client, "{"); err != nil {
			t.Fatal(err)
		}
		select {
		case err := <-done:
			if !errors.Is(err, os.ErrDeadlineExceeded) {
				t.Fatalf("incomplete hello: %v", err)
			}
		case <-time.After(helloTimeout + time.Second):
			t.Fatal("incomplete hello kept the attachment open")
		}
	})
}

func TestHelloClearsReadDeadline(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		server, client := net.Pipe()
		defer client.Close()
		go serveConn(context.Background(), server, &conversation{}, DeterministicReply)
		p := peer{t, client, bufio.NewReaderSize(client, maxLine)}
		p.send(object{"type": "hello", "request_id": 1, "version": 3})
		p.read("hello_reply")
		p.status(nil, false, false)

		time.Sleep(helloTimeout + time.Second) // Advance the virtual clock past the initial deadline.
		p.send(object{"type": "heartbeat"})
		p.read("heartbeat")
	})
}

func TestVoiceAttachmentCannotStopRio(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		session := conversation{}
		attach := func() (peer, <-chan error) {
			t.Helper()
			server, client := net.Pipe()
			done := make(chan error, 1)
			go func() { done <- serveConn(ctx, server, &session, DeterministicReply) }()
			p := peer{t, client, bufio.NewReaderSize(client, maxLine)}
			p.send(object{"type": "hello", "request_id": 1, "version": 3})
			p.read("hello_reply")
			return p, done
		}

		p, done := attach()
		defer p.c.Close()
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
		select {
		case err := <-done:
			if !errors.Is(err, errWire) {
				t.Fatalf("voice Stop returned %v, want wire rejection", err)
			}
		case <-time.After(helloTimeout):
			t.Fatal("voice attachment remained active after Stop request")
		}

		reopened, reopenedDone := attach()
		defer reopened.c.Close()
		reopened.status(operationID, false, false)
		reopened.send(object{"type": "heartbeat"})
		reopened.read("heartbeat")
		reopened.c.Close()
		if err := <-reopenedDone; !errors.Is(err, io.EOF) {
			t.Fatalf("reopened attachment returned %v after close", err)
		}
	})
}
