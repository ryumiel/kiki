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
