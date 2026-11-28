package voice

import (
	"bufio"
	"context"
	"errors"
	"io"
	"log"
	"net"
	"sync"
	"time"
)

const helloTimeout = 5 * time.Second

// Serve takes ownership of the listener. Only one attachment can mutate the
// conversation. Detaching retires its input and output without ending the session.
func Serve(ctx context.Context, ln net.Listener, respond Responder) error {
	return ServeManaged(ctx, ln, respond, Lifecycle{})
}

// Lifecycle coordinates attachment admission with the service owner's stop fence.
type Lifecycle struct {
	Admit  func(reply func() error) error
	Detach func()
	Failed func()
}

func ServeManaged(ctx context.Context, ln net.Listener, respond Responder, lifecycle Lifecycle) error {
	ctx, cancel := context.WithCancel(ctx)
	var workers sync.WaitGroup
	var owner sync.Mutex
	var session conversation
	done := make(chan struct{})
	go func() {
		defer close(done)
		<-ctx.Done()
		ln.Close()
	}()
	defer func() {
		cancel()
		<-done
		workers.Wait()
	}()
	for {
		conn, err := ln.Accept()
		if err != nil {
			if ctx.Err() != nil {
				return nil
			}
			if lifecycle.Failed != nil {
				lifecycle.Failed()
			}
			return err
		}
		if !owner.TryLock() {
			conn.Close()
			continue
		}
		workers.Add(1)
		go func() {
			defer workers.Done()
			defer owner.Unlock()
			if err := serveManagedConn(ctx, conn, &session, respond, lifecycle); err != nil && ctx.Err() == nil && !errors.Is(err, io.EOF) {
				log.Printf("voice attachment closed: %v", err)
			}
		}()
	}
}
func serveConn(ctx context.Context, conn net.Conn, session *conversation, respond Responder) error {
	return serveManagedConn(ctx, conn, session, respond, Lifecycle{})
}

func serveManagedConn(ctx context.Context, conn net.Conn, session *conversation, respond Responder, lifecycle Lifecycle) error {
	admitted := false
	defer func() {
		if admitted && lifecycle.Detach != nil {
			lifecycle.Detach()
		}
	}()
	closed := make(chan struct{})
	stop := context.AfterFunc(ctx, func() { defer close(closed); conn.Close() })
	defer func() {
		conn.Close()
		if !stop() {
			<-closed
		}
	}()
	a := attachment{session: session, respond: respond, send: func(m object) error {
		send := func() error { return writeMessage(conn, m, 5*time.Second) }
		if m["type"] != "hello_reply" || lifecycle.Admit == nil {
			return send()
		}
		if err := lifecycle.Admit(send); err != nil {
			return err
		}
		admitted = true
		return nil
	}}
	if err := conn.SetReadDeadline(time.Now().Add(helloTimeout)); err != nil {
		return err
	}
	r := bufio.NewReaderSize(conn, maxLine)
	for {
		line, err := readLine(r)
		if err != nil {
			return err
		}
		c, err := decode(line)
		if err != nil {
			return err
		}
		if err := a.handle(ctx, c); err != nil {
			return err
		}
		if c.kind == "hello" {
			if err := conn.SetReadDeadline(time.Time{}); err != nil {
				return err
			}
		}
	}
}

// Keep the deadline on the whole frame, including its terminating LF.
func writeMessage(conn net.Conn, message object, timeout time.Duration) error {
	if err := conn.SetWriteDeadline(time.Now().Add(timeout)); err != nil {
		return err
	}
	return encode(conn, message)
}
